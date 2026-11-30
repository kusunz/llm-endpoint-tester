use endpoint_client_rs::port::{pinned_http_request, pinned_http_request_async};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

#[test]
fn gemini_catalog_error_keeps_status_and_hides_credentials() -> Result<(), String> {
    use endpoint_client_rs::port::upstream_error;
    use reqwest::header::{HeaderMap, HeaderValue};
    use serde_json::json;

    let mut headers = HeaderMap::new();
    headers.insert("retry-after", HeaderValue::from_static("5"));
    let error = upstream_error(
        429,
        &headers,
        br#"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","message":"Rejected fixture-secret"}}"#,
        &json!({"api_key": "fixture-secret"}),
    );
    assert_eq!(error["upstream_status"], 429);
    let message = error["error"].as_str().ok_or("Expected an error message")?;
    assert!(message.contains("Provider type: RESOURCE_EXHAUSTED"));
    assert!(message.contains("Retry-After: 5"));
    assert!(message.contains("[redacted]"));
    assert!(!message.contains("fixture-secret"));
    Ok(())
}

#[test]
fn streaming_provider_error_preserves_details_and_recovery_hint() -> Result<(), String> {
    use endpoint_client_rs::port::format_stream_error;
    use serde_json::json;

    let error = format_stream_error(
        json!({"status": 200, "stream_event": true, "model_not_found": true}),
        json!({"code": "model_not_found", "header": "x-model"}),
    )?;
    let text = error.as_str().ok_or("Expected an error message")?;
    assert!(text.starts_with("The endpoint reported a streaming error."));
    assert!(text.contains("Provider code: model_not_found"));
    assert!(text.contains("Check x-model in Request headers."));
    assert!(text.contains("Check the endpoint route, model ID, and model availability."));
    Ok(())
}

#[test]
fn pinned_request_preserves_host_and_returns_redirect() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let server = std::thread::spawn(move || -> std::io::Result<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => return Err(error),
            }
        };
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        let mut request = String::new();
        let mut reader = BufReader::new(&socket);
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 || line == "\r\n" {
                break;
            }
            request.push_str(&line);
        }
        socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: /next\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        Ok(request)
    });

    let url = url::Url::parse(&format!("http://localhost:{port}/start?test=1"))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let response = runtime.block_on(async {
        pinned_http_request_async(reqwest::Method::GET, &url, String::new())
            .await?
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|error| error.to_string())
    });
    let request = server
        .join()
        .map_err(|_| "Fixture HTTP thread panicked")??;
    assert_eq!(response?.status(), reqwest::StatusCode::FOUND);
    assert!(request.starts_with("GET /start?test=1 HTTP/1.1\r\n"));
    assert!(
        request
            .lines()
            .any(|line| line.eq_ignore_ascii_case(&format!("host: localhost:{port}")))
    );
    Ok(())
}

#[test]
fn pinned_request_blocks_metadata_even_with_an_allowed_origin()
-> Result<(), Box<dyn std::error::Error>> {
    let origin = "https://169.254.169.254";
    let url = url::Url::parse(origin)?;
    let error = pinned_http_request(reqwest::Method::GET, &url, origin)
        .err()
        .ok_or("Unexpected request to metadata address")?;
    assert_eq!(
        error,
        "Cloud metadata and link-local destinations are blocked."
    );
    Ok(())
}

#[test]
fn gemini_catalog_filters_and_deduplicates_model_names_across_pages() {
    use endpoint_client_rs::port::collect_gemini_models;
    use serde_json::json;
    let mut names = std::collections::BTreeSet::new();
    let first = json!({"models": [
        {"name": "models/z", "supportedGenerationMethods": ["bidiGenerateContent"]},
        {"name": "models/text", "supportedGenerationMethods": ["generateContent"]},
        {"name": "", "supportedGenerationMethods": ["bidiGenerateContent"]}
    ]});
    let next = json!({"models": [
        {"name": "models/z", "supportedGenerationMethods": ["bidiGenerateContent"]},
        {"name": "models/a", "supportedGenerationMethods": ["bidiGenerateContent"]},
        {"name": "models/disabled"}
    ]});
    collect_gemini_models(&first, "bidiGenerateContent", &mut names);
    collect_gemini_models(&next, "bidiGenerateContent", &mut names);
    assert_eq!(
        names.into_iter().collect::<Vec<_>>(),
        ["models/a", "models/z"]
    );
}

#[test]
fn gemini_native_output_keeps_text_and_provider_usage() {
    use endpoint_client_rs::port::gemini_output;
    use serde_json::json;
    let response = json!({
        "candidates": [{"content": {"parts": [{"text": "internal", "thought": true}, {"text": "Hello "}, {"text": "world"}]}}],
        "usageMetadata": {"promptTokenCount": 2, "candidatesTokenCount": 3, "totalTokenCount": 5}
    });
    assert_eq!(
        gemini_output(&response),
        (
            "Hello world".to_owned(),
            json!({"input": 2, "output": 3, "total": 5})
        )
    );
}

#[path = "../rust/endpoint-tester/src/live.rs"]
#[allow(dead_code)]
mod live;

#[test]
fn gemini_live_handshake_preserves_http_details() -> Result<(), Box<dyn std::error::Error>> {
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let destination = format!("ws://{}/fixture", listener.local_addr()?);
            let server = tokio::spawn(async move {
                let (mut connection, _) = listener.accept().await?;
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(connection.read_u8().await?);
                }
                let body = r#"{"error":{"status":"RESOURCE_EXHAUSTED","message":"Invalid fixture-secret"}}"#;
                let response = format!(
                    "HTTP/1.1 429 Too Many Requests\r\nContent-Length: {}\r\nRetry-After: 8\r\n\r\n{body}",
                    body.len()
                );
                connection.write_all(response.as_bytes()).await
            });
            let error = tokio::time::timeout(
                Duration::from_secs(5),
                live::session(
                    &destination,
                    &json!({"api_key":"fixture-secret"}),
                    "fixture-model",
                    "Hello",
                    |_| {},
                ),
            )
            .await?
            .err()
            .ok_or("Expected a handshake error")?;
            server.await??;
            for expected in ["429", "RESOURCE_EXHAUSTED", "Retry-After: 8", "[redacted]"] {
                assert!(error.contains(expected), "{error}");
            }
            assert!(!error.contains("fixture-secret"));
            Ok(())
        })
}

#[test]
fn gemini_live_keeps_partial_output_after_close() -> Result<(), Box<dyn std::error::Error>> {
    use futures_util::{SinkExt, StreamExt};
    use serde_json::json;
    use tokio_tungstenite::tungstenite::Message;

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let destination = format!("ws://{}/fixture", listener.local_addr()?);
            let server = tokio::spawn(async move {
                let (connection, _) = listener.accept().await?;
                let mut socket = tokio_tungstenite::accept_async(connection).await?;
                socket.next().await.ok_or("Missing setup")??;
                socket.send(Message::Text(r#"{"setupComplete":{}}"#.into())).await?;
                socket.next().await.ok_or("Missing prompt")??;
                socket.send(Message::Text(json!({
                    "serverContent": {
                        "modelTurn": {"parts": [{"text":"partial text"},{"inlineData":{"data":"AAA="}}]},
                        "outputTranscription": {"text":"partial transcript"}
                    },
                    "usageMetadata": {"totalTokenCount":7}
                }).to_string().into())).await?;
                socket.send(Message::Close(None)).await?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
            });
            let result = tokio::time::timeout(Duration::from_secs(5), live::session(
                &destination, &json!({"api_key":"fixture-key"}), "fixture-model", "Hello",
                |_| {},
            )).await??;
            server.await?.map_err(|error| error.to_string())?;
            assert_eq!(result["content"], "partial text");
            assert_eq!(result["transcript"], "partial transcript");
            assert_eq!(result["usage"]["total"], 7);
            assert!(result["audio_wav"].as_str().is_some_and(|wav| wav.starts_with("UklG")));
            assert_eq!(result["error"], "Gemini Live closed the WebSocket without a close code.");
            Ok(())
        })
}

#[test]
fn gemini_live_reports_and_redacts_provider_errors() -> Result<(), Box<dyn std::error::Error>> {
    use futures_util::{SinkExt, StreamExt};
    use serde_json::json;
    use tokio_tungstenite::tungstenite::{
        Message,
        protocol::{CloseFrame, frame::coding::CloseCode},
    };

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let destination = format!("ws://{}/fixture", listener.local_addr()?);
            let server = tokio::spawn(async move {
                for reply in [
                    Message::Text(
                        json!({"error": {"code": 400, "message": "Invalid fixture-secret"}})
                            .to_string()
                            .into(),
                    ),
                    Message::Close(Some(CloseFrame {
                        code: CloseCode::Policy,
                        reason: "Invalid fixture-secret".into(),
                    })),
                ] {
                    let (connection, _) = listener.accept().await?;
                    let mut socket = tokio_tungstenite::accept_async(connection).await?;
                    socket.next().await.ok_or("Missing setup message")??;
                    socket.send(reply).await?;
                }
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
            });
            for expected in ["Provider code: 400", "WebSocket with code 1008"] {
                let outcome = tokio::time::timeout(
                    Duration::from_secs(5),
                    live::session(
                        &destination,
                        &json!({"api_key":"fixture-secret"}),
                        "fixture-model",
                        "Hello",
                        |_| {},
                    ),
                )
                .await?;
                let error = outcome.err().ok_or("Expected a provider error")?;
                assert!(error.contains(expected));
                assert!(error.contains("[redacted]"));
                assert!(!error.contains("fixture-secret"));
            }
            server.await?.map_err(|error| error.to_string())?;
            Ok(())
        })
}

#[test]
#[allow(
    clippy::result_large_err,
    reason = "The tungstenite handshake callback fixes the error type"
)]
fn gemini_live_fixture_confirms_setup_and_returns_audio_transcript_and_usage()
-> Result<(), Box<dyn std::error::Error>> {
    use base64::Engine;
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use tokio_tungstenite::tungstenite::Message;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let destination = format!("ws://{}/fixture", listener.local_addr()?);
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await?;
            let mut socket = tokio_tungstenite::accept_hdr_async(
                stream,
                |request: &tokio_tungstenite::tungstenite::handshake::server::Request, response| {
                    assert_eq!(request.uri().path(), "/fixture");
                    assert_eq!(request.headers()["x-goog-api-key"], "fixture-key");
                    assert_eq!(request.headers()["x-fixture"], "fixture-header");
                    Ok(response)
                }
            ).await?;
            let setup: Value = serde_json::from_str(socket.next().await.ok_or("missing setup")??.into_text()?.as_str())?;
            assert_eq!(setup["setup"]["model"], "models/fixture-model");
            assert_eq!(setup["setup"]["generationConfig"]["responseModalities"], json!(["AUDIO"]));
            assert_eq!(setup["setup"]["generationConfig"]["thinkingConfig"]["thinkingLevel"], "HIGH");
            assert_eq!(setup["setup"]["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"], "Aoede");
            socket.send(Message::Text(r#"{"setupComplete":{}}"#.into())).await?;
            let turn: Value = serde_json::from_str(socket.next().await.ok_or("missing prompt")??.into_text()?.as_str())?;
            assert_eq!(turn, json!({"clientContent":{"turns":[{"role":"user","parts":[{"text":"Hello"}]}],"turnComplete":true}}));
            socket.send(Message::Text(json!({
                "serverContent": {"modelTurn":{"parts":[{"inlineData":{"data":"AQI="}}]},
                    "outputTranscription":{"text":"Fixture transcript"}, "turnComplete":true},
                "usageMetadata":{"promptTokenCount":1,"responseTokenCount":2,"totalTokenCount":3}
            }).to_string().into())).await?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
        });
        let input = json!({"api_key":"fixture-key","headers":{"x-fixture":"fixture-header"},"modality":"AUDIO","thinking_level":"HIGH","voice":"Aoede"});
        let mut stages = Vec::new();
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(5), live::session(
            &destination, &input, "fixture-model", "Hello", |stage| stages.push(stage),
        )).await?;
        server.await?.map_err(|error| error.to_string())?;
        let outcome = outcome?;
        assert_eq!(stages, [
            "Connecting to Gemini Live…",
            "Gemini Live setup confirmed. Sending prompt…",
            "Receiving Gemini Live response…",
        ]);
        assert_eq!(outcome["transcript"], "Fixture transcript");
        assert_eq!(outcome["usage"], json!({"input":1,"output":2,"total":3}));
        let wav = base64::engine::general_purpose::STANDARD.decode(outcome["audio_wav"].as_str().ok_or("missing audio")?)?;
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[24..28], &24_000_u32.to_le_bytes());
        assert_eq!(&wav[44..], &[1, 2]);
        Ok(())
    })
}
