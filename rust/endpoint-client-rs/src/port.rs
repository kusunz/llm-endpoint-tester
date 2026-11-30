//! The Rust port of `endpoint_client.py`.
//!

#![forbid(unsafe_code)]

/// Port of `validate_endpoint_url` (`endpoint_client.py:22`).
///
/// `allowed_origins` defaults to `""` in the source.
///
/// `resolve` defaults to `False` in the source.
///
/// `resolved_addresses` defaults to `None` in the source.
pub fn validate_endpoint_url(
    url: serde_json::Value,
    allowed_origins: String,
    resolve: bool,
    resolved_addresses: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    use std::net::{IpAddr, ToSocketAddrs};

    let verdict = (|| {
        let raw = url
            .as_str()
            .filter(|raw| {
                !raw.is_empty()
                    && !raw.contains('\\')
                    && !raw.chars().any(|c| c.is_whitespace() || c.is_control())
            })
            .ok_or("Enter a valid base URL.")?;
        let invalid =
            "Enter an HTTP(S) URL with a host and without credentials, query, or fragment.";
        let (scheme, rest) = raw.split_once("://").ok_or(invalid)?;
        let authority = rest.split('/').next().unwrap_or_default();
        if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
            || authority.is_empty()
            || authority.contains('@')
            || raw.contains(['?', '#'])
        {
            return Err(invalid);
        }
        let parsed = url::Url::parse(raw).map_err(|_| "Invalid URL format.")?;
        let host = parsed.host_str().ok_or(invalid)?.trim_end_matches('.');
        let port = parsed
            .port_or_known_default()
            .filter(|port| *port != 0)
            .ok_or(invalid)?;
        let literal = host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .ok()
            .map(|ip| ip.to_canonical());
        let blocked = "Cloud metadata and link-local destinations are blocked.";
        if matches!(host, "metadata.google.internal" | "metadata.tencentyun.com")
            || literal.is_some_and(metadata_address)
        {
            return Err(blocked);
        }
        let local = host == "localhost" || literal.is_some_and(|ip| ip.is_loopback());
        let approved = allowed_origins.split(',').any(|item| {
            let item = item.trim();
            !item.contains(['@', '?', '#', '\\'])
                && url::Url::parse(item).is_ok_and(|origin| {
                    origin.scheme() == parsed.scheme()
                        && origin.host_str() == Some(host)
                        && origin.port_or_known_default() == Some(port)
                        && origin.path() == "/"
                })
        });
        if !(local || approved)
            && (parsed.scheme() != "https" || literal.is_some_and(|ip| !public_address(ip)))
        {
            return Err("Use HTTPS or configure this origin in ENDPOINT_TESTER_ALLOWED_ORIGINS.");
        }
        if let Some(ip) = literal {
            return Ok(vec![ip.to_string()]);
        }
        if !resolve {
            return Ok(Vec::new());
        }
        let failed = "Could not resolve the endpoint hostname.";
        let mut addresses = Vec::new();
        for addr in (host, port).to_socket_addrs().map_err(|_| failed)? {
            let ip = addr.ip().to_canonical();
            if metadata_address(ip) {
                return Err(blocked);
            }
            if (local && !ip.is_loopback()) || (!(local || approved) && !public_address(ip)) {
                return Err(
                    "The endpoint resolves to an address outside its allowed network scope.",
                );
            }
            addresses.push(addr.ip().to_string());
        }
        addresses.sort_unstable();
        addresses.dedup();
        if addresses.is_empty() {
            Err(failed)
        } else {
            Ok(addresses)
        }
    })();
    let (valid, reason, addresses) = match verdict {
        Ok(addresses) => (true, "", addresses),
        Err(reason) => (false, reason, Vec::new()),
    };
    if resolved_addresses.is_some() {
        Ok(serde_json::json!({"$tuple": [valid, reason, addresses]}))
    } else {
        Ok(serde_json::json!({"$tuple": [valid, reason]}))
    }
}

fn metadata_address(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => ip.is_link_local() || ip.octets() == [100, 100, 100, 200],
        std::net::IpAddr::V6(ip) => {
            ip.is_unicast_link_local() || ip.segments() == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x254]
        }
    }
}

fn public_address(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            a != 0
                && a < 224
                && !ip.is_private()
                && !ip.is_loopback()
                && !ip.is_link_local()
                && !ip.is_documentation()
                && !matches!(
                    (a, b, c),
                    (100, 64..=127, _) | (192, 0, 0 | 2) | (198, 18 | 19, _)
                )
        }
        std::net::IpAddr::V6(ip) => {
            let [a, b, _, _, _, _, _, _] = ip.segments();
            (0x2000..=0x3fff).contains(&a)
                && !(a == 0x2001 && (b <= 0x01ff || b == 0x0db8))
                && a != 0x2002
                && a != 0x3fff
        }
    }
}

pub async fn pinned_http_request_async(
    method: reqwest::Method,
    target: &url::Url,
    allowed_origins: String,
) -> Result<reqwest::RequestBuilder, String> {
    if !matches!(target.host(), Some(url::Host::Domain(_))) {
        return pinned_http_request(method, target, &allowed_origins);
    }
    let target = target.clone();
    let mut lookup =
        tokio::task::spawn_blocking(move || pinned_http_request(method, &target, &allowed_origins));
    match tokio::time::timeout(std::time::Duration::from_secs(5), &mut lookup).await {
        Ok(Ok(request)) => request,
        Ok(Err(_)) => Err("Could not initialize the HTTP client.".to_owned()),
        Err(_) => {
            lookup.abort();
            Err("Endpoint hostname resolution timed out.".to_owned())
        }
    }
}

pub fn pinned_http_request(
    method: reqwest::Method,
    target: &url::Url,
    allowed_origins: &str,
) -> Result<reqwest::RequestBuilder, String> {
    let mut base = target.clone();
    base.set_query(None);
    base.set_fragment(None);
    let verdict = validate_endpoint_url(
        serde_json::json!(base.as_str()),
        allowed_origins.to_owned(),
        true,
        Some(serde_json::Value::Null),
    )?;
    let fields = &verdict["$tuple"];
    if fields[0].as_bool() != Some(true) {
        return Err(fields[1].as_str().unwrap_or("Invalid endpoint.").to_owned());
    }
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .pool_max_idle_per_host(0)
        .timeout(std::time::Duration::from_secs(30));
    if let Some(url::Host::Domain(host)) = target.host() {
        let ip = fields[2][0]
            .as_str()
            .and_then(|ip| ip.parse().ok())
            .ok_or("Could not resolve the endpoint hostname.")?;
        let port = target
            .port_or_known_default()
            .ok_or("Invalid endpoint port.")?;
        builder = builder.resolve(host, std::net::SocketAddr::new(ip, port));
    }
    builder
        .build()
        .map(|client| client.request(method, target.clone()))
        .map_err(|_| "Could not initialize the HTTP client.".to_owned())
}

/// Port of `media_format` (`endpoint_client.py:109`).
pub fn media_format(data: serde_json::Value) -> Result<serde_json::Value, String> {
    let bytes = data
        .get("$bytes")
        .and_then(serde_json::Value::as_array)
        .ok_or("AttributeError: Expected bytes.")?;
    let prefix: Vec<u8> = bytes
        .iter()
        .take(12)
        .map(|byte| byte.as_u64().and_then(|value| u8::try_from(value).ok()))
        .collect::<Option<_>>()
        .ok_or("ValueError: Invalid byte.")?;
    let format = match prefix.as_slice() {
        [137, b'P', b'N', b'G', 13, 10, 26, 10, ..] => Some("png"),
        [255, 216, 255, ..] => Some("jpeg"),
        [b'R', b'I', b'F', b'F', ..] => match prefix.get(8..12) {
            Some(b"WAVE") => Some("wav"),
            Some(b"WEBP") => Some("webp"),
            _ => None,
        },
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => Some("m4a"),
        [b'O', b'g', b'g', b'S', ..] => Some("ogg"),
        [b'f', b'L', b'a', b'C', ..] => Some("flac"),
        [b'I', b'D', b'3', ..] => Some("mp3"),
        [255, flags, ..] if flags & 224 == 224 => Some("mp3"),
        _ => None,
    };
    Ok(serde_json::json!(format))
}

/// Port of `validate_upload` (`endpoint_client.py:127`).
pub fn validate_upload(upload: serde_json::Value, limit: f64) -> Result<serde_json::Value, String> {
    let size = upload["size"].as_f64().unwrap_or_default();
    let verdict = if size <= 0.0 {
        (false, "Select a nonempty file.".to_owned())
    } else if size > limit {
        (
            false,
            format!("The file exceeds {} MiB.", (limit / 1048576.0).floor()),
        )
    } else {
        let extension = upload["extension"].as_str().unwrap_or_default();
        let expected = if extension == "jpg" {
            "jpeg"
        } else {
            extension
        };
        if media_format(upload["prefix"].clone())?.as_str() == Some(expected) {
            (true, String::new())
        } else {
            (
                false,
                "The file contents do not match the selected file type.".to_owned(),
            )
        }
    };
    Ok(serde_json::json!({"$tuple": [verdict.0, verdict.1]}))
}

/// Port of `read_limited` (`endpoint_client.py:139`).
///
/// `limit` defaults to `MEDIA_LIMIT` in the source.
///
/// `allow_empty` defaults to `False` in the source.
pub fn read_limited(
    chunks: serde_json::Value,
    limit: Option<serde_json::Value>,
    allow_empty: bool,
) -> Result<serde_json::Value, String> {
    let chunks = chunks
        .as_array()
        .or_else(|| chunks.get("$tuple")?.as_array())
        .ok_or("TypeError: Expected byte chunks.")?;
    let limit = match limit {
        Some(limit) => limit
            .as_i64()
            .ok_or("TypeError: Expected an integer limit.")?,
        None => 25 * 1024 * 1024,
    };
    let mut result = Vec::new();
    for chunk in chunks {
        let bytes = chunk
            .get("$bytes")
            .and_then(serde_json::Value::as_array)
            .ok_or("TypeError: Expected bytes.")?;
        if limit < 0 || (result.len() as u64).saturating_add(bytes.len() as u64) > limit as u64 {
            return Err("ResponseFormatError: The response exceeds the size limit.".into());
        }
        for byte in bytes {
            result.push(
                byte.as_u64()
                    .and_then(|value| u8::try_from(value).ok())
                    .ok_or("ValueError: Invalid byte.")?,
            );
        }
    }
    if result.is_empty() && !allow_empty {
        return Err("ResponseFormatError: The endpoint returned an empty response.".into());
    }
    Ok(serde_json::json!({"$bytes": result}))
}

/// Port of `decode_image` (`endpoint_client.py:150`).
pub fn decode_image(encoded: serde_json::Value) -> Result<serde_json::Value, String> {
    use base64::Engine;

    const MAX_ENCODED: usize = 4 * (25_usize * 1024 * 1024).div_ceil(3);
    let encoded = encoded
        .as_str()
        .filter(|value| value.len() <= MAX_ENCODED)
        .ok_or("ResponseFormatError: The image is missing or exceeds the size limit.")?;
    let decoder = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
    );
    let data = decoder
        .decode(encoded)
        .map_err(|_| "ResponseFormatError: The endpoint returned invalid base64 image data.")?;
    image_bytes(serde_json::json!({"$bytes": data}))
}

/// Port of `image_bytes` (`endpoint_client.py:161`).
pub fn image_bytes(data: serde_json::Value) -> Result<serde_json::Value, String> {
    let format = media_format(data.clone())?;
    if data["$bytes"].as_array().map_or(0, Vec::len) > 25 * 1024 * 1024
        || !matches!(format.as_str(), Some("png" | "jpeg" | "webp"))
    {
        return Err(
            "ResponseFormatError: The endpoint returned an unsupported or oversized image.".into(),
        );
    }
    Ok(serde_json::json!({"$tuple": [data, format]}))
}

/// Port of `format_stream_error` (`endpoint_client.py:245`).
pub fn format_stream_error(
    response: serde_json::Value,
    redact: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let status = response["status"].as_u64().filter(|status| *status != 0);
    let mut lines = vec![match status {
        Some(_) if response["stream_event"] == true => {
            "The endpoint reported a streaming error.".to_owned()
        }
        Some(status) => format!("Endpoint returned HTTP {status}."),
        None => "Could not complete the request.".to_owned(),
    }];
    for (key, label) in [
        ("code", "Provider code"),
        ("type", "Provider type"),
        ("request_id", "Request ID"),
        ("retry_after", "Retry-After"),
        ("message", "Detail"),
    ] {
        if let Some(value) = redact[key].as_str() {
            lines.push(format!("{label}: {value}"));
        }
    }
    match status {
        Some(401 | 403) => lines
            .push("Check the API key and access permissions for this model or operation.".into()),
        Some(415) => {
            lines.push("Check which API method and body format the endpoint expects.".into())
        }
        _ if status == Some(404) || response["model_not_found"] == true => {
            lines.push("Check the endpoint route, model ID, and model availability.".into())
        }
        _ => {}
    }
    if let Some(header) = redact["header"].as_str() {
        lines.push(format!("Check {header} in Request headers."));
    }
    Ok(serde_json::json!(lines.join("\n")))
}

/// Port of `chat_methods` (`endpoint_client.py:253`).
pub fn chat_methods(provider: serde_json::Value) -> Result<serde_json::Value, String> {
    const CHAT: &str = "OpenAI Chat Completions";
    let methods: &[&str] = match provider.as_str() {
        Some("Google AI Studio (Gemini)") => &[CHAT, "Gemini Generate Content", "Gemini Live"],
        Some("Cloudflare Workers AI") => &[],
        _ => &[CHAT],
    };
    Ok(serde_json::json!({"$tuple": methods}))
}

/// Port of `available_operations` (`endpoint_client.py:261`).
pub fn available_operations(provider: serde_json::Value) -> Result<serde_json::Value, String> {
    let operations: &[&str] = match provider.as_str() {
        Some("Cloudflare Workers AI") => &["image"],
        Some("Google AI Studio (Gemini)" | "Nvidia NIM") => &["chat"],
        Some("OpenRouter") => &["chat", "image", "tts"],
        Some("OpenAI (Official)") => &["chat", "image", "stt", "tts"],
        _ => &["chat", "image", "stt", "tts", "video"],
    };
    Ok(serde_json::json!({"$set": operations}))
}

/// Port of `cloudflare_account_base` (`endpoint_client.py:271`).
pub fn cloudflare_account_base(base_url: serde_json::Value) -> Result<serde_json::Value, String> {
    let invalid = "ResponseFormatError: Enter the official Workers AI URL with a valid Cloudflare account ID.";
    let raw = base_url.as_str().ok_or(invalid)?;
    let (scheme, rest) = raw.split_once("://").ok_or(invalid)?;
    let (host, path) = rest.split_once('/').ok_or(invalid)?;
    if !scheme.eq_ignore_ascii_case("https") || !host.eq_ignore_ascii_case("api.cloudflare.com") {
        return Err(invalid.into());
    }
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let path = path.strip_suffix('/').unwrap_or(path);
    let account = path
        .strip_prefix("client/v4/accounts/")
        .and_then(|path| path.strip_suffix("/ai/run"))
        .filter(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .ok_or(invalid)?;
    Ok(serde_json::json!(format!(
        "https://api.cloudflare.com/client/v4/accounts/{account}/ai"
    )))
}

/// Port of `gemini_usage` (`endpoint_client.py:279`).
pub fn gemini_usage(metadata: serde_json::Value) -> Result<serde_json::Value, String> {
    let candidates = &metadata["candidates_token_count"];
    let output = if candidates.is_null() {
        &metadata["response_token_count"]
    } else {
        candidates
    };
    Ok(
        serde_json::json!({"$tuple": [&metadata["prompt_token_count"], output, &metadata["total_token_count"]]}),
    )
}

/// Port of `list_gemini_models` (`endpoint_client.py:298`).
pub fn list_gemini_models(
    api_key: serde_json::Value,
    headers: serde_json::Value,
    method: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let api_key = api_key
        .as_str()
        .ok_or("ValueError: Enter a Gemini API key.")?;
    let headers = headers
        .as_object()
        .ok_or("ValueError: Invalid Gemini headers.")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "RuntimeError: Could not start the HTTP runtime.")?;
    let models = runtime
        .block_on(fetch_gemini_models(
            api_key,
            headers,
            method.as_str().unwrap_or_default(),
        ))
        .map_err(|error| match error {
            GeminiCatalogError::Local(message) => message,
            GeminiCatalogError::Upstream(details) => details["error"]
                .as_str()
                .unwrap_or("Could not fetch the Gemini model catalog.")
                .to_owned(),
        })?;
    Ok(serde_json::json!(models))
}

pub enum GeminiCatalogError {
    Local(String),
    Upstream(serde_json::Value),
}

impl<T: Into<String>> From<T> for GeminiCatalogError {
    fn from(message: T) -> Self {
        Self::Local(message.into())
    }
}

pub async fn fetch_gemini_models(
    api_key: &str,
    headers: &serde_json::Map<String, serde_json::Value>,
    method: &str,
) -> Result<Vec<String>, GeminiCatalogError> {
    let (version, action) = if method == "Gemini Live" {
        ("v1alpha", "bidiGenerateContent")
    } else {
        ("v1beta", "generateContent")
    };
    let mut target = url::Url::parse(&format!(
        "https://generativelanguage.googleapis.com/{version}/models"
    ))
    .map_err(|_| "RuntimeError: Invalid Gemini catalog URL.")?;
    let mut names = std::collections::BTreeSet::new();
    let mut tokens = std::collections::HashSet::new();
    for _ in 0..100 {
        let mut key = reqwest::header::HeaderValue::from_str(api_key)
            .map_err(|_| "ValueError: Invalid Gemini API key.")?;
        key.set_sensitive(true);
        let mut request = pinned_http_request_async(reqwest::Method::GET, &target, String::new())
            .await?
            .header("x-goog-api-key", key);
        for (name, value) in headers {
            let value = value
                .as_str()
                .ok_or("ValueError: Invalid Gemini header value.")?;
            validate_request_header(serde_json::json!(name), serde_json::json!(value))?;
            request = request.header(name, value);
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| "RuntimeError: Could not reach the Gemini model catalog.")?;
        let status = response.status();
        let response_headers = response.headers().clone();
        let body = read_gateway_body(&mut response, 1024 * 1024).await.ok_or(
            "ResponseFormatError: Could not read the Gemini catalog within the size limit.",
        )?;
        if !status.is_success() {
            let input = serde_json::json!({"api_key":api_key, "headers":headers});
            return Err(GeminiCatalogError::Upstream(upstream_error(
                status.as_u16(),
                &response_headers,
                &body,
                &input,
            )));
        }
        let page: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|_| "ResponseFormatError: Invalid Gemini catalog response.")?;
        collect_gemini_models(&page, action, &mut names);
        let Some(token) = page["nextPageToken"]
            .as_str()
            .filter(|token| !token.is_empty())
        else {
            return Ok(names.into_iter().collect());
        };
        if !tokens.insert(token.to_owned()) {
            break;
        }
        target.set_query(None);
        target.query_pairs_mut().append_pair("pageToken", token);
    }
    Err("ResponseFormatError: The Gemini catalog did not finish pagination.".into())
}

pub fn collect_gemini_models(
    page: &serde_json::Value,
    action: &str,
    names: &mut std::collections::BTreeSet<String>,
) {
    for model in page["models"].as_array().into_iter().flatten() {
        if let Some(name) = model["name"].as_str().filter(|name| !name.is_empty())
            && model["supportedGenerationMethods"]
                .as_array()
                .is_some_and(|methods| methods.iter().any(|method| method.as_str() == Some(action)))
        {
            names.insert(name.to_owned());
        }
    }
}

/// Port of `pcm_wave` (`endpoint_client.py:352`).
pub fn pcm_wave(
    data: serde_json::Value,
    rate: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let bytes = data
        .get("$bytes")
        .and_then(serde_json::Value::as_array)
        .ok_or("TypeError: Expected bytes.")?;
    let rate = rate
        .as_u64()
        .and_then(|rate| u32::try_from(rate).ok())
        .filter(|rate| *rate > 0 && *rate <= u32::MAX / 2)
        .ok_or("Error: Invalid sample rate.")?;
    let length = u32::try_from(bytes.len())
        .ok()
        .and_then(|length| length.checked_add(36))
        .ok_or("Error: Audio exceeds WAV size limit.")?;
    let mut wav = Vec::with_capacity(bytes.len() + 44);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&length.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16_u32.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&1_u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(&2_u16.to_le_bytes());
    wav.extend_from_slice(&16_u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(length - 36).to_le_bytes());
    for byte in bytes {
        wav.push(
            byte.as_u64()
                .and_then(|value| u8::try_from(value).ok())
                .ok_or("ValueError: Invalid byte.")?,
        );
    }
    Ok(serde_json::json!({"$bytes": wav}))
}

/// Port of `validate_request_header` (`endpoint_client.py:362`).
pub fn validate_request_header(
    name: serde_json::Value,
    value: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let name = name
        .as_str()
        .ok_or("TypeError: Header name must be a string.")?;
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
    {
        return Err("ValueError: Enter a valid HTTP header name.".into());
    }
    let name = name.to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "authorization"
            | "host"
            | "content-type"
            | "content-length"
            | "transfer-encoding"
            | "connection"
            | "proxy-authorization"
            | "proxy-connection"
            | "upgrade"
            | "keep-alive"
            | "te"
            | "trailer"
            | "x-goog-api-key"
    ) || name.starts_with("sec-websocket-")
    {
        return Err("ValueError: This header is managed by the selected API method.".into());
    }
    let value = value
        .as_str()
        .ok_or("TypeError: Header value must be a string.")?;
    if !value.bytes().all(|byte| (32..=126).contains(&byte)) {
        return Err(
            "ValueError: Header values must contain printable ASCII characters only.".into(),
        );
    }
    Ok(serde_json::Value::Null)
}

fn truthy(value: &&serde_json::Value) -> bool {
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(value) => *value,
        serde_json::Value::Number(value) => value.as_f64() != Some(0.0),
        serde_json::Value::String(value) => !value.is_empty(),
        serde_json::Value::Array(value) => !value.is_empty(),
        serde_json::Value::Object(value) => !value.is_empty(),
    }
}

pub fn read_media_url(value: serde_json::Value) -> Result<serde_json::Value, String> {
    let Some(raw) = value.as_str() else {
        return Ok(serde_json::Value::Null);
    };
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) || raw.contains('\\') {
        return Ok(serde_json::Value::Null);
    }
    let valid = raw.split_once("://").is_some_and(|(scheme, rest)| {
        scheme.eq_ignore_ascii_case("https")
            && !rest.starts_with('/')
            && url::Url::parse(raw).is_ok_and(|url| {
                url.has_host() && url.username().is_empty() && url.password().is_none()
            })
    });
    Ok(if valid {
        value
    } else {
        serde_json::Value::Null
    })
}

pub fn read_video_submission(payload: serde_json::Value) -> Result<serde_json::Value, String> {
    if !payload.is_object() {
        return Err("ResponseFormatError: The endpoint returned an invalid video response.".into());
    }
    let raw = [
        &payload["data"][0]["url"],
        &payload["video_url"],
        &payload["url"],
    ]
    .into_iter()
    .find(truthy)
    .cloned()
    .unwrap_or_default();
    let video_url = read_media_url(raw)?;
    let task_id = [&payload["task_id"], &payload["id"]]
        .into_iter()
        .find(truthy)
        .and_then(serde_json::Value::as_str)
        .filter(|id| !matches!(*id, "" | "." | ".."));
    if video_url.is_null() && task_id.is_none() {
        return Err(
            "ResponseFormatError: The endpoint returned neither a valid video URL nor a task ID."
                .into(),
        );
    }
    Ok(serde_json::json!({"$tuple": [video_url, task_id]}))
}

pub fn read_video_status(payload: serde_json::Value) -> Result<serde_json::Value, String> {
    let status = payload["status"]
        .as_str()
        .ok_or("ResponseFormatError: The endpoint returned no video task status.")?
        .to_ascii_lowercase();
    let (state, url) = match status.as_str() {
        "completed" | "succeeded" => {
            let raw = [&payload["video_url"], &payload["output"]["url"]]
                .into_iter()
                .find(truthy)
                .cloned()
                .unwrap_or_default();
            let url = read_media_url(raw)?;
            if url.is_null() {
                return Err(
                    "ResponseFormatError: The completed task returned no valid video URL.".into(),
                );
            }
            ("Completed", url)
        }
        "failed" => ("Failed", serde_json::Value::Null),
        "canceled" | "cancelled" => ("Canceled", serde_json::Value::Null),
        "pending" | "queued" | "submitted" | "processing" | "running" | "in_progress" => {
            ("Pending", serde_json::Value::Null)
        }
        _ => {
            return Err(
                "ResponseFormatError: The endpoint returned an unknown video task status.".into(),
            );
        }
    };
    Ok(serde_json::json!({"$tuple": [state, url]}))
}

pub fn gemini_output(data: &serde_json::Value) -> (String, serde_json::Value) {
    use serde_json::{Value, json};
    let content = data["candidates"][0]["content"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["thought"] != true)
        .filter_map(|part| part["text"].as_str())
        .collect::<String>();
    let usage = &data["usageMetadata"];
    let usage = if usage.is_object() {
        json!({"input": usage["promptTokenCount"], "output": usage["candidatesTokenCount"], "total": usage["totalTokenCount"]})
    } else {
        Value::Null
    };
    (content, usage)
}

pub fn sanitizer(input: &serde_json::Value) -> impl Fn(String) -> String + '_ {
    let mut secrets: Vec<&str> = input["headers"]
        .as_object()
        .into_iter()
        .flat_map(|headers| headers.values())
        .filter_map(serde_json::Value::as_str)
        .collect();
    secrets.extend(input["api_key"].as_str());
    secrets.retain(|secret| !secret.is_empty());
    secrets.sort_unstable_by_key(|secret| std::cmp::Reverse(secret.len()));
    move |mut text: String| {
        for secret in &secrets {
            text = text.replace(secret, "[redacted]");
        }
        text.split_whitespace()
            .map(|word| {
                if word.contains("://") {
                    "[URL omitted]"
                } else {
                    word
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|c| !c.is_control())
            .take(400)
            .collect::<String>()
    }
}

pub fn upstream_error(
    status: u16,
    headers: &reqwest::header::HeaderMap,
    body: &[u8],
    input: &serde_json::Value,
) -> serde_json::Value {
    use serde_json::{Value, json};
    let parsed = serde_json::from_slice::<Value>(body).unwrap_or_default();
    let detail = parsed["errors"]
        .get(0)
        .or_else(|| parsed.get("error"))
        .unwrap_or(&parsed);
    let sanitize = sanitizer(input);
    let field = |value: &Value| {
        value
            .as_str()
            .map(str::to_owned)
            .or_else(|| value.as_i64().map(|n| n.to_string()))
            .filter(|value| !value.is_empty())
            .map(&sanitize)
    };
    let header_value = |name| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(|value| sanitize(value.to_owned()))
    };
    let requested_header = detail["header"]
        .as_str()
        .or_else(|| detail["param"].as_str())
        .filter(|name| name.to_ascii_lowercase().starts_with("x-"))
        .filter(|name| validate_request_header(json!(name), json!("")).is_ok())
        .map(|name| sanitize(name.to_owned()));
    let fields = json!({
        "code": field(&detail["code"]),
        "type": field(&detail["type"]).or_else(|| field(&detail["status"])),
        "request_id": header_value("x-request-id").or_else(|| header_value("request-id")),
        "retry_after": header_value("retry-after"),
        "message": field(&detail["message"]),
        "header": requested_header
    });
    let description = format_stream_error(
        json!({
            "status": status,
            "stream_event": (200..300).contains(&status),
            "model_not_found": detail["code"] == "model_not_found"
        }),
        fields,
    )
    .unwrap_or_else(|_| json!(format!("Endpoint returned HTTP {status}.")));
    json!({"error": description, "upstream_status": status})
}

pub async fn read_gateway_body(response: &mut reqwest::Response, limit: usize) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if chunk.len() <= limit - body.len() => {
                body.extend_from_slice(&chunk);
            }
            Ok(None) => return Some(body),
            _ if !response.status().is_success() => return Some(Vec::new()),
            _ => return None,
        }
    }
}
