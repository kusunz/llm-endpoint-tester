mod live;

use axum::{
    Json, Router,
    extract::Path,
    routing::{get, post},
};
use endpoint_client_rs::port::{
    GeminiCatalogError, available_operations, chat_methods, pinned_http_request_async,
    read_gateway_body, sanitizer, upstream_error, validate_request_header,
};
use serde_json::{Value, json};

async fn provider_capabilities(Path(provider): Path<String>) -> Json<Value> {
    let provider = json!(provider);
    let operations = available_operations(provider.clone()).unwrap_or_default();
    let methods = chat_methods(provider).unwrap_or_default();
    Json(json!({
        "operations": operations["$set"],
        "chat_methods": methods["$tuple"]
    }))
}

fn rate_limit_headers(headers: &reqwest::header::HeaderMap, input: &Value) -> Value {
    let sanitize = sanitizer(input);
    let fields = headers
        .iter()
        .filter_map(|(name, value)| {
            let name = name.as_str();
            if name.starts_with("ratelimit-")
                || name.starts_with("x-ratelimit-")
                || matches!(
                    name,
                    "ratelimit" | "retry-after" | "x-request-id" | "request-id"
                )
            {
                value
                    .to_str()
                    .ok()
                    .map(|value| (name.to_owned(), json!(sanitize(value.to_owned()))))
            } else {
                None
            }
        })
        .collect::<serde_json::Map<_, _>>();
    json!({"headers": fields})
}

fn stream_chat(
    mut upstream: reqwest::Response,
    input: Value,
    native: bool,
) -> axum::response::Response {
    use axum::response::{IntoResponse, Sse, sse::Event};

    let malformed_frame = || {
        Event::default()
            .event("upstream_warning")
            .data(r#"{"warning":"The endpoint sent a malformed JSON event."}"#)
    };
    let events = async_stream::stream! {
        let mut pending = Vec::new();
        let mut event_data = Vec::new();
        let mut size = 0_usize;
        let mut native_finished = false;
        loop {
            let chunk = match upstream.chunk().await {
                Ok(Some(chunk)) => chunk,
                Ok(None) if native_finished => {
                    yield Ok(Event::default().event("done").data("{}"));
                    return;
                }
                _ => break,
            };
            size = size.saturating_add(chunk.len());
            if size > 1024 * 1024 {
                break;
            }
            pending.extend_from_slice(&chunk);
            let mut consumed = 0;
            while let Some(end) = pending[consumed..].iter().position(|byte| *byte == b'\n') {
                let line = &pending[consumed..consumed + end];
                consumed += end + 1;
                let data = if let Some(data) = line.strip_prefix(b"data:") {
                    if data.trim_ascii() == b"[DONE]" {
                        yield Ok::<_, std::convert::Infallible>(Event::default().event("done").data("{}"));
                        return;
                    }
                    if !event_data.is_empty() {
                        event_data.push(b'\n');
                        event_data.extend_from_slice(data);
                        continue;
                    }
                    match serde_json::from_slice::<Value>(data) {
                        Ok(data) => data,
                        Err(error) => {
                            if error.is_eof() {
                                event_data.extend_from_slice(data);
                            } else if matches!(data.trim_ascii_start().first(), Some(b'{' | b'[')) {
                                yield Ok(malformed_frame());
                            }
                            continue;
                        }
                    }
                } else if line.trim_ascii_end().is_empty() && !event_data.is_empty() {
                    let data = serde_json::from_slice::<Value>(&event_data);
                    event_data.clear();
                    let Ok(data) = data else {
                        yield Ok(malformed_frame());
                        continue;
                    };
                    data
                } else {
                    continue;
                };
                if data.get("error").is_some_and(|error| !error.is_null())
                    || data["errors"].as_array().is_some_and(|errors| !errors.is_empty())
                {
                    let bytes = data.to_string();
                    let details = upstream_error(200, upstream.headers(), bytes.as_bytes(), &input);
                    yield Ok(Event::default().event("upstream_error").data(details.to_string()));
                    return;
                }
                if native {
                    let (content, usage) = endpoint_client_rs::port::gemini_output(&data);
                    native_finished |= data["candidates"][0]["finishReason"].as_str()
                        .is_some_and(|reason| !reason.is_empty() && reason != "FINISH_REASON_UNSPECIFIED");
                    if !content.is_empty() || usage.is_object() {
                        yield Ok(Event::default().data(json!({"content": content, "usage": usage}).to_string()));
                    }
                    continue;
                }
                let delta = &data["choices"][0]["delta"];
                let content = delta["content"].as_str().unwrap_or("");
                let reasoning = delta["reasoning_content"].as_str().unwrap_or("");
                let usage = &data["usage"];
                if !content.is_empty() || !reasoning.is_empty() || usage.is_object() {
                    let mut output = json!({
                        "content": content,
                        "usage": usage.as_object().map(|_| json!({
                            "input": usage["prompt_tokens"],
                            "output": usage["completion_tokens"],
                            "total": usage["total_tokens"]
                        }))
                    });
                    if !reasoning.is_empty() {
                        output["reasoning"] = json!(reasoning);
                    }
                    yield Ok(Event::default().data(output.to_string()));
                }
            }
            pending.drain(..consumed);
        }
        yield Ok(Event::default().event("upstream_error").data(
            r#"{"error":"The endpoint stream ended before completion."}"#
        ));
    };
    Sse::new(events).into_response()
}

async fn gateway_request(
    target: &url::Url,
    input: &Value,
) -> Result<reqwest::RequestBuilder, String> {
    gateway_request_with_method(reqwest::Method::POST, target, input).await
}

async fn gateway_request_with_method(
    method: reqwest::Method,
    target: &url::Url,
    input: &Value,
) -> Result<reqwest::RequestBuilder, String> {
    let allowed = std::env::var("ENDPOINT_TESTER_ALLOWED_ORIGINS").unwrap_or_default();
    let mut request = pinned_http_request_async(method, target, allowed).await?;
    if let Some(key) = input["api_key"].as_str().filter(|key| !key.is_empty()) {
        let mut value = reqwest::header::HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| "Enter a valid API key.")?;
        value.set_sensitive(true);
        request = request.header(reqwest::header::AUTHORIZATION, value);
    }
    if let Some(headers) = input["headers"].as_object() {
        for (name, value) in headers {
            validate_request_header(json!(name), value.clone())
                .map_err(|_| "Invalid custom request header.")?;
            let mut value = reqwest::header::HeaderValue::from_str(
                value.as_str().ok_or("Invalid custom request header.")?,
            )
            .map_err(|_| "Invalid custom request header.")?;
            value.set_sensitive(true);
            request = request.header(name, value);
        }
    }
    Ok(request)
}

fn same_origin(headers: &axum::http::HeaderMap) -> bool {
    let Some(host) = headers
        .get("host")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<axum::http::uri::Authority>().ok())
        .filter(|authority| {
            let name = authority.host();
            name.eq_ignore_ascii_case("localhost")
                || name
                    .trim_matches(['[', ']'])
                    .parse::<std::net::IpAddr>()
                    .is_ok()
        })
    else {
        return false;
    };
    headers.get("origin").is_none_or(|origin| {
        origin
            .to_str()
            .ok()
            .and_then(|origin| origin.split_once("://"))
            .is_some_and(|(scheme, authority)| {
                matches!(scheme, "http" | "https") && authority == host.as_str()
            })
    })
}

fn parse_base_url(input: &Value) -> Result<url::Url, &'static str> {
    let base = input["base_url"]
        .as_str()
        .and_then(|value| url::Url::parse(value.trim()).ok())
        .ok_or("Enter a valid base URL.")?;
    if base.query().is_some() || base.fragment().is_some() {
        return Err("The base URL cannot contain a query or fragment.");
    }
    Ok(base)
}

async fn read_provider_response(
    mut response: reqwest::Response,
    limit: usize,
    input: &Value,
    size_error: &str,
) -> Result<Vec<u8>, Json<Value>> {
    let status = response.status();
    let headers = (!status.is_success()).then(|| response.headers().clone());
    let body = read_gateway_body(&mut response, limit)
        .await
        .ok_or_else(|| Json(json!({"error": size_error})))?;
    if let Some(headers) = headers {
        return Err(Json(upstream_error(
            status.as_u16(),
            &headers,
            &body,
            input,
        )));
    }
    Ok(body)
}

async fn model_catalog(
    incoming: axum::http::HeaderMap,
    Json(input): Json<Value>,
) -> axum::response::Response {
    use axum::{http::StatusCode, response::IntoResponse};
    let error = |status, message| (status, Json(json!({"error": message}))).into_response();
    if !same_origin(&incoming) {
        return error(StatusCode::FORBIDDEN, "Cross-origin request rejected.");
    }
    let Ok(mut target) = parse_base_url(&input) else {
        return error(StatusCode::BAD_REQUEST, "Enter a valid base URL.");
    };
    let method = input["method"].as_str().unwrap_or_default();
    if input["provider"] == "Google AI Studio (Gemini)"
        && matches!(method, "Gemini Live" | "Gemini Generate Content")
    {
        if target.as_str().trim_end_matches('/')
            != "https://generativelanguage.googleapis.com/v1beta/openai"
        {
            return error(
                StatusCode::BAD_REQUEST,
                "Use the official Gemini preset URL for its native catalog.",
            );
        }
        let Some(key) = input["api_key"]
            .as_str()
            .filter(|key| !key.trim().is_empty())
        else {
            return error(StatusCode::BAD_REQUEST, "Enter a Gemini API key.");
        };
        let headers = input["headers"].as_object().cloned().unwrap_or_default();
        return match endpoint_client_rs::port::fetch_gemini_models(key, &headers, method).await {
            Ok(models) => Json(json!({"models": models})).into_response(),
            Err(GeminiCatalogError::Local(message)) => {
                (StatusCode::BAD_GATEWAY, Json(json!({"error": message}))).into_response()
            }
            Err(GeminiCatalogError::Upstream(details)) => {
                (StatusCode::BAD_GATEWAY, Json(details)).into_response()
            }
        };
    }
    let cloudflare = input["provider"] == "Cloudflare Workers AI";
    if cloudflare {
        let account = endpoint_client_rs::port::cloudflare_account_base(json!(target.as_str()));
        let Ok(url) = account.and_then(|value| {
            url::Url::parse(&format!(
                "{}/models/search",
                value.as_str().unwrap_or_default()
            ))
            .map_err(|_| "Invalid Workers AI URL.".into())
        }) else {
            return error(
                StatusCode::BAD_REQUEST,
                "Enter the official Workers AI URL with a valid account ID.",
            );
        };
        target = url;
    } else {
        target.set_path(&format!("{}/models", target.path().trim_end_matches('/')));
    }
    let request = match gateway_request_with_method(reqwest::Method::GET, &target, &input).await {
        Ok(request) => request.timeout(std::time::Duration::from_secs(10)),
        Err(message) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": message}))).into_response();
        }
    };
    let Ok(response) = request.send().await else {
        return error(
            StatusCode::BAD_GATEWAY,
            "Could not fetch the endpoint model catalog.",
        );
    };
    let body = match read_provider_response(
        response,
        1024 * 1024,
        &input,
        "Could not read the model catalog within the response size limit.",
    )
    .await
    {
        Ok(body) => body,
        Err(details) => return (StatusCode::BAD_GATEWAY, details).into_response(),
    };
    let Ok(data) = serde_json::from_slice::<Value>(&body) else {
        return error(
            StatusCode::BAD_GATEWAY,
            "Unexpected model catalog response.",
        );
    };
    let (list, field) = if cloudflare {
        ("result", "name")
    } else {
        ("data", "id")
    };
    let models = data[list]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|record| record[field].as_str())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .collect::<std::collections::BTreeSet<_>>();
    Json(json!({"models": models})).into_response()
}

async fn voice_catalog(
    incoming: axum::http::HeaderMap,
    Json(input): Json<Value>,
) -> axum::response::Response {
    use axum::{http::StatusCode, response::IntoResponse};
    if !same_origin(&incoming) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(base) = parse_base_url(&input) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Enter a valid base URL."})),
        )
            .into_response();
    };
    let Some(model) = input["model"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "Enter a model ID."})),
        )
            .into_response();
    };
    for (path, detail) in [("model", true), ("models", true), ("models", false)] {
        let mut target = base.clone();
        if let Ok(mut segments) = target.path_segments_mut() {
            segments.pop_if_empty().push(path);
            if detail {
                segments.extend(model.split('/'));
            }
        }
        let request = match gateway_request_with_method(reqwest::Method::GET, &target, &input).await
        {
            Ok(request) => request.timeout(std::time::Duration::from_secs(5)),
            Err(message) => {
                return (StatusCode::BAD_REQUEST, Json(json!({"error": message}))).into_response();
            }
        };
        let Ok(response) = request.send().await else {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": "Could not fetch voice metadata."})),
            )
                .into_response();
        };
        let status = response.status();
        if matches!(
            status,
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
        ) {
            continue;
        }
        let body = match read_provider_response(
            response,
            1024 * 1024,
            &input,
            "Could not read voice metadata within the response size limit.",
        )
        .await
        {
            Ok(body) => body,
            Err(details) => return (StatusCode::BAD_GATEWAY, details).into_response(),
        };
        let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
            continue;
        };
        let data = payload.get("data").unwrap_or(&payload);
        let record = data.as_array().map_or(Some(data), |items| {
            items.iter().find(|item| item["id"] == model)
        });
        if let Some(record) = record {
            for field in ["supported_voices", "voices"] {
                let voices = record[field]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                    .collect::<std::collections::BTreeSet<_>>();
                if !voices.is_empty() {
                    return Json(json!({"voices": voices})).into_response();
                }
            }
        }
    }
    if model.to_ascii_lowercase().contains("fish-audio/") {
        let names = [
            ("bf322df2096a46f18c579d0baa36f41d", "Adrian"),
            ("536d3a5e000945adb7038665781a4aca", "Ethan"),
            ("9a9cf47702da476aa4629e2506d4a857", "Hannah"),
            ("79d0bd3e4e5444b18f7b6d89b5927bf1", "Jordan"),
            ("e3cd384158934cc9a01029cd7d278634", "Laura"),
            ("933563129e564b19a115bedd57b7406a", "Sarah"),
            ("b347db033a6549378b48d00acb0d06cd", "Selene"),
        ];
        return Json(json!({
            "voices": names.map(|(id, _)| id),
            "voice_names": names.into_iter().collect::<std::collections::BTreeMap<_, _>>(),
        }))
        .into_response();
    }
    let fallback: &[&str] = match base.host_str() {
        Some("api.openai.com") => &["alloy", "echo", "fable", "onyx", "nova", "shimmer"],
        _ => &[],
    };
    Json(json!({"voices": fallback})).into_response()
}

async fn video_operation(
    incoming: axum::http::HeaderMap,
    Path(operation): Path<String>,
    Json(input): Json<Value>,
) -> axum::response::Response {
    use axum::{http::StatusCode, response::IntoResponse};
    use endpoint_client_rs::port::{read_video_status, read_video_submission};
    let error = |status, message| (status, Json(json!({"error": message}))).into_response();
    if !same_origin(&incoming) {
        return error(StatusCode::FORBIDDEN, "Cross-origin request rejected.");
    }
    let Ok(mut target) = parse_base_url(&input) else {
        return error(StatusCode::BAD_REQUEST, "Enter a valid base URL.");
    };
    if input["api_key"]
        .as_str()
        .is_none_or(|value| value.trim().is_empty())
    {
        return error(StatusCode::BAD_REQUEST, "Enter an API key.");
    }
    let (method, payload, timeout) = match operation.as_str() {
        "generations" => {
            let model = input["model"].as_str().unwrap_or_default().trim();
            let prompt = input["prompt"].as_str().unwrap_or_default().trim();
            if model.is_empty() || prompt.is_empty() {
                return error(StatusCode::BAD_REQUEST, "Enter a model ID and prompt.");
            }
            let mut payload = json!({"model": model, "prompt": prompt});
            for name in ["aspect_ratio", "resolution", "motion", "negative_prompt"] {
                if let Some(value) = input[name]
                    .as_str()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    payload[name] = json!(value);
                }
            }
            if let Some(duration) = input["duration"].as_u64().filter(|value| *value > 0) {
                payload["duration"] = json!(duration);
            }
            if let Some(frame) = input.get("image").filter(|value| !value.is_null()) {
                use base64::Engine;
                const LIMIT: usize = 10 * 1024 * 1024;
                let Some(encoded) = frame["data"]
                    .as_str()
                    .filter(|data| !data.is_empty() && data.len() <= 4 * LIMIT.div_ceil(3))
                else {
                    return error(
                        StatusCode::BAD_REQUEST,
                        "Select a nonempty initial frame up to 10 MiB.",
                    );
                };
                let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
                    return error(StatusCode::BAD_REQUEST, "Invalid base64 image data.");
                };
                let prefix = &bytes[..bytes.len().min(12)];
                let format = endpoint_client_rs::port::media_format(json!({"$bytes": prefix}))
                    .unwrap_or_default();
                let extension = frame["filename"]
                    .as_str()
                    .and_then(|name| name.rsplit_once('.'))
                    .map(|(_, extension)| extension.to_ascii_lowercase())
                    .unwrap_or_default();
                let expected = match extension.as_str() {
                    "jpg" | "jpeg" => "jpeg",
                    "png" => "png",
                    "webp" => "webp",
                    _ => {
                        return error(
                            StatusCode::BAD_REQUEST,
                            "Choose a PNG, JPEG, or WebP initial frame.",
                        );
                    }
                };
                if bytes.len() > LIMIT || format.as_str() != Some(expected) {
                    return error(
                        StatusCode::BAD_REQUEST,
                        "The initial frame is oversized or does not match its file type.",
                    );
                }
                payload["image"] = json!(format!("data:image/{expected};base64,{encoded}"));
            }
            target.set_path(&format!(
                "{}/videos/generations",
                target.path().trim_end_matches('/')
            ));
            (reqwest::Method::POST, Some(payload), 120)
        }
        "status" => {
            let Some(task_id) = input["task_id"]
                .as_str()
                .filter(|id| !matches!(*id, "" | "." | ".."))
            else {
                return error(StatusCode::BAD_REQUEST, "Enter a valid video task ID.");
            };
            let Ok(mut segments) = target.path_segments_mut() else {
                return error(StatusCode::BAD_REQUEST, "Enter a valid base URL.");
            };
            segments.pop_if_empty().extend(["videos", "tasks", task_id]);
            drop(segments);
            (reqwest::Method::GET, None, 30)
        }
        _ => return error(StatusCode::NOT_FOUND, "Unknown video operation."),
    };
    let request = match gateway_request_with_method(method, &target, &input).await {
        Ok(request) => request.timeout(std::time::Duration::from_secs(timeout)),
        Err(reason) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": reason}))).into_response();
        }
    };
    let request = if let Some(payload) = &payload {
        request.json(payload)
    } else {
        request
    };
    let Ok(mut response) = request.send().await else {
        return error(
            StatusCode::BAD_GATEWAY,
            "Could not complete the endpoint request.",
        );
    };
    let status = response.status();
    let headers = response.headers().clone();
    let Some(body) = read_gateway_body(&mut response, 1024 * 1024).await else {
        return error(
            StatusCode::BAD_GATEWAY,
            "Could not read the video response within the size limit.",
        );
    };
    let accepted = if payload.is_some() {
        matches!(status.as_u16(), 200..=202)
    } else {
        status == StatusCode::OK
    };
    if !accepted {
        return (
            StatusCode::BAD_GATEWAY,
            Json(upstream_error(status.as_u16(), &headers, &body, &input)),
        )
            .into_response();
    }
    let data: Value = serde_json::from_slice(&body).unwrap_or_default();
    let result = if payload.is_some() {
        read_video_submission(data)
    } else {
        read_video_status(data)
    };
    let fields = match result {
        Ok(fields) => fields,
        Err(message) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error": message.trim_start_matches("ResponseFormatError: ")})),
            )
                .into_response();
        }
    };
    let fields = &fields["$tuple"];
    let result = if payload.is_some() {
        json!({"status": if fields[0].is_null() {"Submitted"} else {"Completed"}, "url": fields[0], "task_id": fields[1]})
    } else {
        json!({"status": fields[0], "url": fields[1], "task_id": input["task_id"]})
    };
    Json(result).into_response()
}

async fn generate_image(
    incoming: axum::http::HeaderMap,
    Json(input): Json<Value>,
) -> axum::response::Response {
    use axum::{http::StatusCode, response::IntoResponse};
    use base64::Engine;
    let error = |status, message| (status, Json(json!({"error": message}))).into_response();
    if !same_origin(&incoming) {
        return error(StatusCode::FORBIDDEN, "Cross-origin request rejected.");
    }
    let Ok(mut target) = parse_base_url(&input) else {
        return error(StatusCode::BAD_REQUEST, "Enter a valid base URL.");
    };
    let model = input["model"].as_str().unwrap_or_default().trim();
    let prompt = input["prompt"].as_str().unwrap_or_default().trim();
    if model.is_empty() || prompt.is_empty() {
        return error(StatusCode::BAD_REQUEST, "Enter a model ID and prompt.");
    }
    let workers = input["provider"] == "Cloudflare Workers AI";
    let payload = if workers {
        let account = endpoint_client_rs::port::cloudflare_account_base(json!(target.as_str()));
        let Ok(mut account) = account.and_then(|value| {
            url::Url::parse(value.as_str().unwrap_or_default()).map_err(|error| error.to_string())
        }) else {
            return error(
                StatusCode::BAD_REQUEST,
                "Enter the official Workers AI URL with a valid Cloudflare account ID.",
            );
        };
        if model
            .split('/')
            .any(|segment| matches!(segment, "" | "." | ".."))
        {
            return error(
                StatusCode::BAD_REQUEST,
                "Enter a valid Workers AI model path.",
            );
        }
        if model.to_ascii_lowercase().contains("flux-2") {
            return error(
                StatusCode::BAD_REQUEST,
                "This Workers AI model requires a request format that has not been configured.",
            );
        }
        if let Ok(mut segments) = account.path_segments_mut() {
            segments.push("run").extend(model.split('/'));
        }
        target = account;
        if model.to_ascii_lowercase().contains("flux-1-schnell") {
            json!({"prompt": prompt, "steps": 4})
        } else {
            let (width, height) = input["size"]
                .as_str()
                .filter(|size| !size.is_empty())
                .unwrap_or("1024x1024")
                .split_once('x')
                .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
                .filter(|(w, h)| *w > 0 && *h > 0)
                .unwrap_or((0, 0));
            if width == 0 {
                return error(
                    StatusCode::BAD_REQUEST,
                    "Enter an image size such as 1024x1024.",
                );
            }
            let mut payload = json!({"prompt": prompt, "width": width, "height": height});
            if let Some(negative) = input["negative_prompt"]
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                payload["negative_prompt"] = json!(negative);
            }
            payload
        }
    } else {
        target.set_path(&format!(
            "{}/images/generations",
            target.path().trim_end_matches('/')
        ));
        let dalle3 = model.eq_ignore_ascii_case("dall-e-3");
        let count = if dalle3 {
            1
        } else {
            input["n"].as_u64().unwrap_or(1)
        };
        if !(1..=10).contains(&count) {
            return error(StatusCode::BAD_REQUEST, "Choose between 1 and 10 images.");
        }
        let mut payload = json!({"model": model, "prompt": prompt, "n": count});
        for field in if dalle3 {
            &["size", "quality", "style"][..]
        } else {
            &["size"][..]
        } {
            if let Some(value) = input[*field].as_str().filter(|s| !s.is_empty()) {
                payload[*field] = json!(value);
            }
        }
        payload
    };
    let request = match gateway_request(&target, &input).await {
        Ok(request) => request,
        Err(reason) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": reason}))).into_response();
        }
    };
    let Ok(response) = request
        .timeout(std::time::Duration::from_secs(if workers {
            180
        } else {
            60
        }))
        .json(&payload)
        .send()
        .await
    else {
        return error(
            StatusCode::BAD_GATEWAY,
            "Could not complete the endpoint request.",
        );
    };
    let status = response.status();
    let limit = if status.is_success() {
        36 * 1024 * 1024
    } else {
        1024 * 1024
    };
    let body = match read_provider_response(
        response,
        limit,
        &input,
        "Could not read images within the response size limit.",
    )
    .await
    {
        Ok(body) => body,
        Err(details) => return (StatusCode::BAD_GATEWAY, details).into_response(),
    };
    let data: Value = if workers {
        let binary = body.starts_with(b"\x89PNG")
            || body.starts_with(b"\xff\xd8")
            || body.starts_with(b"RIFF");
        if binary {
            if body.len() > 25 * 1024 * 1024 {
                return error(
                    StatusCode::BAD_GATEWAY,
                    "The endpoint returned an oversized image.",
                );
            }
            json!({"data": [{"b64_json": base64::engine::general_purpose::STANDARD.encode(&body)}]})
        } else {
            let response: Value = serde_json::from_slice(&body).unwrap_or_default();
            let fields = [
                &response["result"]["images"],
                &response["result"]["image"],
                &response["image"],
            ];
            let entries = fields.into_iter().find(|value| {
                value.as_str().is_some_and(|s| !s.is_empty())
                    || value.as_array().is_some_and(|items| !items.is_empty())
            });
            let values: Vec<_> = match entries {
                Some(Value::Array(items)) => items.iter().take(4).collect(),
                Some(item) => vec![item],
                None => Vec::new(),
            };
            json!({"data": values.into_iter().map(|value| json!({"b64_json": value})).collect::<Vec<_>>()})
        }
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    let mut images = Vec::new();
    let decoder = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
    );
    for item in data["data"].as_array().into_iter().flatten() {
        if let Some(encoded) = item["b64_json"].as_str().filter(|value| !value.is_empty()) {
            let Ok(bytes) = decoder.decode(encoded) else {
                return error(
                    StatusCode::BAD_GATEWAY,
                    "The endpoint returned invalid base64 image data.",
                );
            };
            let prefix = &bytes[..bytes.len().min(12)];
            let format = endpoint_client_rs::port::media_format(json!({"$bytes": prefix}))
                .unwrap_or_default();
            if bytes.len() > 25 * 1024 * 1024
                || !matches!(format.as_str(), Some("png" | "jpeg" | "webp"))
            {
                return error(
                    StatusCode::BAD_GATEWAY,
                    "The endpoint returned an unsupported or oversized image.",
                );
            }
            images.push(json!({"b64_json": encoded, "format": format}));
        } else if let Ok(url) = endpoint_client_rs::port::read_media_url(item["url"].clone())
            && !url.is_null()
        {
            images.push(json!({"url": url}));
        }
    }
    if images.is_empty() {
        return error(
            StatusCode::BAD_GATEWAY,
            "The endpoint returned no supported image data.",
        );
    }
    Json(json!({"images": images})).into_response()
}

async fn speech_to_text(
    incoming: axum::http::HeaderMap,
    Json(input): Json<Value>,
) -> axum::response::Response {
    use axum::{http::StatusCode, response::IntoResponse};
    use base64::Engine;
    let error = |status, message| (status, Json(json!({"error": message}))).into_response();
    if !same_origin(&incoming) {
        return error(StatusCode::FORBIDDEN, "Cross-origin request rejected.");
    }
    let Ok(mut target) = parse_base_url(&input) else {
        return error(StatusCode::BAD_REQUEST, "Enter a valid base URL.");
    };
    target.set_path(&format!(
        "{}/audio/transcriptions",
        target.path().trim_end_matches('/')
    ));
    let model = input["model"].as_str().unwrap_or_default().trim();
    if model.is_empty()
        || input["api_key"]
            .as_str()
            .is_none_or(|key| key.trim().is_empty())
    {
        return error(StatusCode::BAD_REQUEST, "Enter a model ID and API key.");
    }
    let Some(name) = input["filename"].as_str().filter(|name| {
        !name.is_empty()
            && name.len() <= 255
            && !name.contains(['/', '\\'])
            && !name.chars().any(char::is_control)
    }) else {
        return error(StatusCode::BAD_REQUEST, "Enter a valid audio filename.");
    };
    const LIMIT: usize = 25 * 1024 * 1024;
    let Some(encoded) = input["file"]
        .as_str()
        .filter(|value| value.len() <= 4 * LIMIT.div_ceil(3))
    else {
        return error(
            StatusCode::BAD_REQUEST,
            "Select an audio file up to 25 MiB.",
        );
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return error(StatusCode::BAD_REQUEST, "Invalid base64 audio data.");
    };
    if bytes.is_empty() || bytes.len() > LIMIT {
        return error(
            StatusCode::BAD_REQUEST,
            "Select a nonempty audio file up to 25 MiB.",
        );
    }
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    let mime = match extension.as_str() {
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        _ => {
            return error(
                StatusCode::BAD_REQUEST,
                "Choose a supported audio file type.",
            );
        }
    };
    let prefix = &bytes[..bytes.len().min(12)];
    let format =
        endpoint_client_rs::port::media_format(json!({"$bytes": prefix})).unwrap_or_default();
    if format.as_str() != Some(extension.as_str()) {
        return error(
            StatusCode::BAD_REQUEST,
            "The file contents do not match the selected file type.",
        );
    }
    let Ok(part) = reqwest::multipart::Part::bytes(bytes)
        .file_name(name.to_owned())
        .mime_str(mime)
    else {
        return error(StatusCode::BAD_REQUEST, "Invalid audio content type.");
    };
    let mut form = reqwest::multipart::Form::new()
        .text("model", model.to_owned())
        .part("file", part);
    if let Some(language) = input["language"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        form = form.text("language", language.to_owned());
    }
    let request = match gateway_request(&target, &input).await {
        Ok(request) => request,
        Err(reason) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": reason}))).into_response();
        }
    };
    let Ok(response) = request.multipart(form).send().await else {
        return error(
            StatusCode::BAD_GATEWAY,
            "Could not complete the endpoint request.",
        );
    };
    let body = match read_provider_response(
        response,
        1024 * 1024,
        &input,
        "Could not read the transcription within the size limit.",
    )
    .await
    {
        Ok(body) => body,
        Err(details) => return (StatusCode::BAD_GATEWAY, details).into_response(),
    };
    let data: Value = serde_json::from_slice(&body).unwrap_or_default();
    let Some(text) = data["text"].as_str().filter(|text| !text.trim().is_empty()) else {
        return error(
            StatusCode::BAD_GATEWAY,
            "The endpoint returned no transcription text.",
        );
    };
    Json(json!({"text": text})).into_response()
}

async fn text_to_speech(
    incoming: axum::http::HeaderMap,
    Json(input): Json<Value>,
) -> axum::response::Response {
    use axum::{http::StatusCode, response::IntoResponse};
    let error = |status, message| (status, Json(json!({"error": message}))).into_response();
    if !same_origin(&incoming) {
        return error(StatusCode::FORBIDDEN, "Cross-origin request rejected.");
    }
    let Ok(mut base) = parse_base_url(&input) else {
        return error(StatusCode::BAD_REQUEST, "Enter a valid base URL.");
    };
    base.set_path(&format!(
        "{}/audio/speech",
        base.path().trim_end_matches('/')
    ));
    let model = input["model"].as_str().unwrap_or_default().trim();
    let text = input["prompt"].as_str().unwrap_or_default().trim();
    if model.is_empty() || text.is_empty() {
        return error(StatusCode::BAD_REQUEST, "Enter a model ID and text.");
    }
    let format = input["response_format"].as_str().unwrap_or("wav");
    let mime = match format {
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "opus" => "audio/ogg",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "pcm" => "application/octet-stream",
        _ => return error(StatusCode::BAD_REQUEST, "Choose a supported audio format."),
    };
    let mut payload = json!({"model": model, "input": text, "response_format": format, "speed": input["speed"].as_f64().unwrap_or(1.0)});
    if let Some(voice) = input["voice"]
        .as_str()
        .map(str::trim)
        .filter(|voice| !voice.is_empty())
    {
        payload["voice"] = json!(voice);
    }
    let request = match gateway_request(&base, &input).await {
        Ok(request) => request,
        Err(reason) => {
            return (StatusCode::BAD_REQUEST, Json(json!({"error": reason}))).into_response();
        }
    };
    let Ok(response) = request
        .timeout(std::time::Duration::from_secs(60))
        .json(&payload)
        .send()
        .await
    else {
        return error(
            StatusCode::BAD_GATEWAY,
            "Could not complete the endpoint request.",
        );
    };
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if status.is_success()
        && !content_type.starts_with("audio/")
        && !matches!(
            content_type.as_str(),
            "" | "application/octet-stream" | "application/ogg"
        )
    {
        return error(
            StatusCode::BAD_GATEWAY,
            "The endpoint returned an unexpected content type. Expected audio.",
        );
    }
    let limit = if status.is_success() {
        25 * 1024 * 1024
    } else {
        1024 * 1024
    };
    let body = match read_provider_response(
        response,
        limit,
        &input,
        "Could not read the audio response within the size limit.",
    )
    .await
    {
        Ok(body) => body,
        Err(details) => return (StatusCode::BAD_GATEWAY, details).into_response(),
    };
    if body.is_empty() {
        return error(
            StatusCode::BAD_GATEWAY,
            "The endpoint returned an empty response.",
        );
    }
    ([(axum::http::header::CONTENT_TYPE, mime)], body).into_response()
}

async fn chat_completion(
    incoming: axum::http::HeaderMap,
    Json(input): Json<Value>,
) -> axum::response::Response {
    run_chat(incoming, input, false).await
}

async fn check_rate_limits(
    incoming: axum::http::HeaderMap,
    Json(mut input): Json<Value>,
) -> axum::response::Response {
    let mut check = json!({"prompt": "Hello", "max_tokens": 1});
    for name in ["base_url", "model", "headers", "api_key"] {
        check[name] = input[name].take();
    }
    run_chat(incoming, check, true).await
}

fn stream_live(input: Value, model: String, prompt: String) -> axum::response::Response {
    use axum::response::{IntoResponse, Sse, sse::Event};
    use std::{
        collections::VecDeque,
        future::{Future, poll_fn},
        sync::Mutex,
        task::Poll,
    };

    let events = async_stream::stream! {
        let stages = Mutex::new(VecDeque::new());
        let mut session = std::pin::pin!(live::run(&input, &model, &prompt, |stage| {
            stages.lock().unwrap().push_back(stage);
        }));
        let mut result = None;
        loop {
            let stage = poll_fn(|cx| {
                if let Some(stage) = stages.lock().unwrap().pop_front() {
                    return Poll::Ready(Some(stage));
                }
                if result.is_some() {
                    return Poll::Ready(None);
                }
                if let Poll::Ready(outcome) = session.as_mut().poll(cx) {
                    result = Some(outcome);
                }
                match stages.lock().unwrap().pop_front() {
                    Some(stage) => Poll::Ready(Some(stage)),
                    None if result.is_some() => Poll::Ready(None),
                    None => Poll::Pending,
                }
            }).await;
            let Some(stage) = stage else { break };
            yield Ok::<_, std::convert::Infallible>(
                Event::default().data(json!({"stage": stage}).to_string())
            );
        }
        let result = result.unwrap().unwrap_or_else(|error| json!({"error": error}));
        yield Ok(Event::default().data(result.to_string()));
        yield Ok(Event::default().event("done").data("{}"));
    };
    Sse::new(events).into_response()
}

async fn run_chat(
    incoming: axum::http::HeaderMap,
    input: Value,
    rate_limit_check: bool,
) -> axum::response::Response {
    use axum::{http::StatusCode, response::IntoResponse};
    let bad = |message| (StatusCode::BAD_REQUEST, Json(json!({"error": message}))).into_response();
    if !same_origin(&incoming) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error": "Cross-origin request rejected."})),
        )
            .into_response();
    }
    let base = match parse_base_url(&input) {
        Ok(url) => url,
        Err(message) => return bad(message),
    };
    let Ok(target) = url::Url::parse(&format!(
        "{}/chat/completions",
        base.as_str().trim_end_matches('/')
    )) else {
        return bad("Enter a valid base URL.");
    };
    let Some(model) = input["model"]
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return bad("Enter a model ID.");
    };
    let Some(prompt) = input["prompt"]
        .as_str()
        .filter(|value| !value.trim().is_empty())
    else {
        return bad("Enter a prompt.");
    };
    if input["provider"] == "Google AI Studio (Gemini)" && input["method"] == "Gemini Live" {
        if base.as_str().trim_end_matches('/')
            != "https://generativelanguage.googleapis.com/v1beta/openai"
        {
            return bad("Use the official Gemini preset URL for Live.");
        }
        if incoming
            .get(axum::http::header::ACCEPT)
            .is_some_and(|value| value == "text/event-stream")
        {
            let (model, prompt) = (model.to_owned(), prompt.to_owned());
            return stream_live(input, model, prompt);
        }
        return match live::run(&input, model, prompt, |_| {}).await {
            Ok(result) if result.get("error").is_some() => {
                (StatusCode::BAD_GATEWAY, Json(result)).into_response()
            }
            Ok(result) => Json(result).into_response(),
            Err(message) => {
                (StatusCode::BAD_GATEWAY, Json(json!({"error": message}))).into_response()
            }
        };
    }
    let streaming = input["stream"].as_bool().unwrap_or(false);
    let native = input["provider"] == "Google AI Studio (Gemini)"
        && input["method"] == "Gemini Generate Content";
    let (request, payload) = if native {
        if base.as_str().trim_end_matches('/')
            != "https://generativelanguage.googleapis.com/v1beta/openai"
        {
            return bad("Use the official Gemini preset URL for Generate Content.");
        }
        let Some(api_key) = input["api_key"]
            .as_str()
            .filter(|key| !key.trim().is_empty())
        else {
            return bad("Enter a Gemini API key.");
        };
        let Ok(mut api_key) = reqwest::header::HeaderValue::from_str(api_key) else {
            return bad("Enter a valid API key.");
        };
        api_key.set_sensitive(true);
        let model = model.strip_prefix("models/").unwrap_or(model);
        if model.is_empty()
            || !model
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
            || matches!(model, "." | "..")
        {
            return bad("Enter a valid Gemini model ID.");
        }
        let method = if streaming {
            "streamGenerateContent?alt=sse"
        } else {
            "generateContent"
        };
        let Ok(target) = url::Url::parse(&format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{model}:{method}"
        )) else {
            return bad("Enter a valid Gemini model ID.");
        };
        let mut options = input.clone();
        options["api_key"] = Value::Null;
        let request = match gateway_request(&target, &options).await {
            Ok(request) => request.header("x-goog-api-key", api_key),
            Err(reason) => {
                return (StatusCode::BAD_REQUEST, Json(json!({"error": reason}))).into_response();
            }
        };
        let mut payload = json!({"contents": [{"role": "user", "parts": [{"text": prompt}]}]});
        let mut config = serde_json::Map::new();
        for (source, dest) in [
            ("temperature", "temperature"),
            ("top_p", "topP"),
            ("max_tokens", "maxOutputTokens"),
        ] {
            if input[source].is_number() {
                config.insert(dest.to_owned(), input[source].clone());
            }
        }
        if !config.is_empty() {
            payload["generationConfig"] = Value::Object(config);
        }
        if let Some(system) = input["system_prompt"]
            .as_str()
            .filter(|system| !system.trim().is_empty())
        {
            payload["systemInstruction"] = json!({"parts": [{"text": system}]});
        }
        (request, payload)
    } else {
        let request = match gateway_request(&target, &input).await {
            Ok(request) => request,
            Err(reason) => {
                return (StatusCode::BAD_REQUEST, Json(json!({"error": reason}))).into_response();
            }
        };
        let mut messages = Vec::new();
        if let Some(system) = input["system_prompt"]
            .as_str()
            .filter(|system| !system.trim().is_empty())
        {
            messages.push(json!({"role": "system", "content": system}));
        }
        messages.push(json!({"role": "user", "content": prompt}));
        let mut payload = json!({"model": model, "messages": messages, "stream": streaming});
        if streaming && base.as_str().trim_end_matches('/') == "https://api.openai.com/v1" {
            payload["stream_options"] = json!({"include_usage": true});
        }
        for field in ["temperature", "top_p", "max_tokens"] {
            if input[field].is_number() {
                payload[field] = input[field].clone();
            }
        }
        if !rate_limit_check && !input["reasoning_budget"].is_null() {
            let Some(budget) = input["reasoning_budget"]
                .as_u64()
                .filter(|budget| *budget <= 32768)
            else {
                return bad("Reasoning budget must be an integer between 0 and 32768.");
            };
            match input["provider"].as_str() {
                Some("Nvidia NIM") => {
                    payload["chat_template_kwargs"] = json!({"enable_thinking": true});
                    payload["reasoning_budget"] = json!(budget);
                }
                Some("Google AI Studio (Gemini)") => {
                    payload["google"] = json!({"thinking_config": {"thinking_budget": budget}});
                }
                _ => return bad("This provider does not support a reasoning budget."),
            }
        }
        (request, payload)
    };
    let gateway_error =
        |message| (StatusCode::BAD_GATEWAY, Json(json!({"error": message}))).into_response();
    let Ok(upstream) = request.json(&payload).send().await else {
        return gateway_error("Could not complete the endpoint request.");
    };
    let status = upstream.status();
    if rate_limit_check && status.is_success() {
        return Json(rate_limit_headers(upstream.headers(), &input)).into_response();
    }
    if streaming && status.is_success() {
        return stream_chat(upstream, input, native);
    }
    let body = match read_provider_response(
        upstream,
        1024 * 1024,
        &input,
        "Could not read the endpoint response within the size limit.",
    )
    .await
    {
        Ok(body) => body,
        Err(details) => return (StatusCode::BAD_GATEWAY, details).into_response(),
    };
    let Ok(data) = serde_json::from_slice::<Value>(&body) else {
        return gateway_error("The endpoint returned invalid JSON.");
    };
    if native {
        let (content, usage) = endpoint_client_rs::port::gemini_output(&data);
        if content.is_empty() {
            return gateway_error("The endpoint returned no content.");
        }
        return Json(json!({"content": content, "usage": usage})).into_response();
    }
    let message = &data["choices"][0]["message"];
    let content = message["content"].as_str().unwrap_or("");
    let reasoning = message["reasoning_content"].as_str().unwrap_or("");
    if content.is_empty() && reasoning.is_empty() {
        return gateway_error("The endpoint returned no content.");
    }
    let usage = &data["usage"];
    let mut output = json!({
            "content": content,
            "usage": {
                "input": usage["prompt_tokens"],
                "output": usage["completion_tokens"],
                "total": usage["total_tokens"]
            }
    });
    if !reasoning.is_empty() {
        output["reasoning"] = json!(reasoning);
    }
    Json(output).into_response()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let bind =
        std::env::var("ENDPOINT_TESTER_LISTEN").unwrap_or_else(|_| "127.0.0.1:8501".to_owned());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(16)
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(bind).await?;
        println!("Endpoint Tester listening at http://{}", listener.local_addr()?);
        let app = Router::new()
            .route("/", get(|| async {
                (
                    [
                        ("content-security-policy", "default-src 'self'; media-src 'self' blob:; img-src 'self' data:; object-src 'none'; frame-ancestors 'none'; base-uri 'none'"),
                        ("referrer-policy", "no-referrer"),
                    ],
                    axum::response::Html(include_str!("../web/index.html")),
                )
            }))
            .route("/app.css", get(|| async {
                ([("content-type", "text/css; charset=utf-8")], include_str!("../web/app.css"))
            }))
            .route("/app.js", get(|| async {
                ([("content-type", "text/javascript; charset=utf-8")], include_str!("../web/app.js"))
            }))
            .route("/_stcore/health", get(|| async { "ok" }))
            .route("/api/providers/{provider}", get(provider_capabilities))
            .route("/api/models", post(model_catalog))
            .route("/api/audio/voices", post(voice_catalog))
            .route("/api/chat/completions", post(chat_completion))
            .route("/api/chat/rate-limits", post(check_rate_limits))
            .route("/api/audio/speech", post(text_to_speech))
            .route("/api/images/generations", post(generate_image))
            .route("/api/videos/{operation}", post(video_operation).layer(axum::extract::DefaultBodyLimit::max(15 * 1024 * 1024)))
            .route("/api/audio/transcriptions", post(speech_to_text).layer(axum::extract::DefaultBodyLimit::max(36 * 1024 * 1024)));
        axum::serve(listener, app).await
    })?;
    Ok(())
}
