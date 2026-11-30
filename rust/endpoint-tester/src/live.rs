use base64::Engine;
use endpoint_client_rs::port::{sanitizer, upstream_error};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{
    Message, client::IntoClientRequest, protocol::WebSocketConfig,
};

const DESTINATION: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1alpha.GenerativeService.BidiGenerateContent";

pub async fn run(
    input: &Value,
    model: &str,
    prompt: &str,
    progress: impl FnMut(&'static str),
) -> Result<Value, String> {
    session(DESTINATION, input, model, prompt, progress).await
}

pub(crate) async fn session(
    destination: &str,
    input: &Value,
    model: &str,
    prompt: &str,
    progress: impl FnMut(&'static str),
) -> Result<Value, String> {
    let mut result = LiveResult::default();
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        receive_turn(destination, input, model, prompt, &mut result, progress),
    )
    .await
    .unwrap_or_else(|_| Err("The Gemini Live session timed out.".to_owned()));
    match outcome {
        Ok(()) => Ok(result.into_json()),
        Err(error) if result.has_output() => {
            let mut partial = result.into_json();
            partial["error"] = json!(error);
            Ok(partial)
        }
        Err(error) => Err(error),
    }
}

#[derive(Default)]
struct LiveResult {
    content: String,
    transcript: String,
    usage: Value,
    audio: Vec<u8>,
}

impl LiveResult {
    fn has_output(&self) -> bool {
        !self.content.is_empty()
            || !self.transcript.is_empty()
            || !self.usage.is_null()
            || !self.audio.is_empty()
    }

    fn into_json(self) -> Value {
        let wav = if self.audio.is_empty() {
            Value::Null
        } else {
            let size = self.audio.len() as u32;
            let mut wav = Vec::with_capacity(self.audio.len() + 44);
            wav.extend(b"RIFF");
            wav.extend((size + 36).to_le_bytes());
            wav.extend(b"WAVEfmt ");
            wav.extend([16, 0, 0, 0, 1, 0, 1, 0]);
            wav.extend(24_000_u32.to_le_bytes());
            wav.extend(48_000_u32.to_le_bytes());
            wav.extend([2, 0, 16, 0]);
            wav.extend(b"data");
            wav.extend(size.to_le_bytes());
            wav.extend(self.audio);
            json!(base64::engine::general_purpose::STANDARD.encode(wav))
        };
        json!({"content": self.content, "transcript": self.transcript, "usage": self.usage, "audio_wav": wav})
    }
}

async fn receive_turn(
    destination: &str,
    input: &Value,
    model: &str,
    prompt: &str,
    result: &mut LiveResult,
    mut progress: impl FnMut(&'static str),
) -> Result<(), String> {
    let key = input["api_key"]
        .as_str()
        .filter(|key| !key.trim().is_empty())
        .ok_or("Enter a Gemini API key.")?;
    let mut request = destination
        .into_client_request()
        .map_err(|_| "Invalid Gemini Live endpoint.")?;
    let mut key = key
        .parse::<reqwest::header::HeaderValue>()
        .map_err(|_| "Invalid Gemini API key.")?;
    key.set_sensitive(true);
    request.headers_mut().insert("x-goog-api-key", key);
    for (name, value) in input["headers"].as_object().into_iter().flatten() {
        endpoint_client_rs::port::validate_request_header(json!(name), value.clone())
            .map_err(|_| "Invalid custom request header.")?;
        let name = reqwest::header::HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| "Invalid custom request header.")?;
        let mut value = value
            .as_str()
            .unwrap_or_default()
            .parse::<reqwest::header::HeaderValue>()
            .map_err(|_| "Invalid custom request header.")?;
        value.set_sensitive(true);
        request.headers_mut().insert(name, value);
    }
    let model = model.strip_prefix("models/").unwrap_or(model);
    if model.is_empty()
        || matches!(model, "." | "..")
        || !model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err("Enter a valid Gemini model ID.".into());
    }
    let modality = input["modality"].as_str().unwrap_or("AUDIO");
    if !matches!(modality, "AUDIO" | "TEXT") {
        return Err("Choose AUDIO or TEXT modality.".into());
    }
    let mut setup = json!({"model": format!("models/{model}"), "generationConfig": {"responseModalities": [modality]}});
    if let Some(level) = input["thinking_level"]
        .as_str()
        .filter(|level| !level.is_empty())
    {
        if !matches!(level, "MINIMAL" | "LOW" | "MEDIUM" | "HIGH") {
            return Err("Invalid thinking level.".into());
        }
        setup["generationConfig"]["thinkingConfig"] = json!({"thinkingLevel": level});
    }
    if modality == "AUDIO" {
        setup["outputAudioTranscription"] = json!({});
        if let Some(voice) = input["voice"]
            .as_str()
            .filter(|voice| !voice.trim().is_empty())
        {
            setup["generationConfig"]["speechConfig"] =
                json!({"voiceConfig": {"prebuiltVoiceConfig": {"voiceName": voice}}});
        }
    }
    if let Some(system) = input["system_prompt"]
        .as_str()
        .filter(|text| !text.trim().is_empty())
    {
        setup["systemInstruction"] = json!({"parts": [{"text": system}]});
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(1024 * 1024))
        .max_frame_size(Some(1024 * 1024));
    progress("Connecting to Gemini Live…");
    let (mut socket, _) =
        tokio_tungstenite::connect_async_with_config(request, Some(config), false)
            .await
            .map_err(|error| match error {
                tokio_tungstenite::tungstenite::Error::Http(response) => {
                    let status = response.status().as_u16();
                    let body = response.body().as_deref().unwrap_or_default();
                    let body = if body.len() <= 1024 * 1024 { body } else { &[] };
                    upstream_error(status, response.headers(), body, input)["error"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("Endpoint returned HTTP {status}."))
                }
                _ => "Could not connect to Gemini Live.".to_owned(),
            })?;
    socket
        .send(Message::Text(json!({"setup": setup}).to_string().into()))
        .await
        .map_err(|_| "Could not send Gemini Live setup.")?;
    let mut started = false;
    let mut receiving = false;
    let decoder = base64::engine::general_purpose::STANDARD;
    while let Some(message) = socket.next().await {
        let message = message.map_err(|_| "Could not read Gemini Live response.")?;
        let bytes = match message {
            Message::Text(text) => text.as_bytes().to_vec(),
            Message::Binary(bytes) => bytes.to_vec(),
            Message::Close(frame) => {
                let Some(frame) = frame else {
                    return Err("Gemini Live closed the WebSocket without a close code.".to_owned());
                };
                let code = u16::from(frame.code);
                let detail = sanitizer(input)(frame.reason.to_string());
                let message = format!("Gemini Live closed the WebSocket with code {code}.");
                return Err(if detail.is_empty() {
                    message
                } else {
                    format!("{message}\nDetail: {detail}")
                });
            }
            _ => continue,
        };
        let data: Value =
            serde_json::from_slice(&bytes).map_err(|_| "Invalid Gemini Live response.")?;
        if let Some(error) = data.get("error").filter(|error| !error.is_null()) {
            let sanitize = sanitizer(input);
            let mut message = "Gemini Live reported an error.".to_owned();
            for (field, label) in [
                ("code", "Provider code"),
                ("status", "Provider status"),
                ("message", "Detail"),
            ] {
                if let Some(value) = error[field]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| error[field].as_i64().map(|value| value.to_string()))
                {
                    message.push_str(&format!("\n{label}: {}", sanitize(value)));
                }
            }
            return Err(message);
        }
        if !started && data.get("setupComplete").is_some() {
            progress("Gemini Live setup confirmed. Sending prompt…");
            let turn = json!({"clientContent": {"turns": [{"role":"user", "parts":[{"text":prompt}]}], "turnComplete": true}});
            socket
                .send(Message::Text(turn.to_string().into()))
                .await
                .map_err(|_| "Could not send Gemini Live prompt.")?;
            started = true;
        }
        if !started {
            continue;
        }
        let server = &data["serverContent"];
        if !receiving && server.is_object() {
            progress("Receiving Gemini Live response…");
            receiving = true;
        }
        for part in server["modelTurn"]["parts"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Some(text) = part["text"].as_str().filter(|_| part["thought"] != true) {
                if result.content.len() + result.transcript.len() + text.len() > 1024 * 1024 {
                    return Err("The Gemini Live text exceeds the size limit.".into());
                }
                result.content.push_str(text);
            }
            if let Some(encoded) = part["inlineData"]["data"].as_str() {
                let bytes = decoder
                    .decode(encoded)
                    .map_err(|_| "Invalid Gemini Live audio.")?;
                if result.audio.len().saturating_add(bytes.len()) > 25 * 1024 * 1024 {
                    return Err("The audio response exceeds 25 MiB.".into());
                }
                result.audio.extend(bytes);
            }
        }
        if let Some(text) = server["outputTranscription"]["text"].as_str() {
            if result.content.len() + result.transcript.len() + text.len() > 1024 * 1024 {
                return Err("The Gemini Live text exceeds the size limit.".into());
            }
            result.transcript.push_str(text);
        }
        if let Some(meta) = data.get("usageMetadata") {
            result.usage = json!({"input": meta["promptTokenCount"], "output": meta.get("responseTokenCount").unwrap_or(&meta["candidatesTokenCount"]), "total": meta["totalTokenCount"]});
        }
        if server["turnComplete"] == true {
            return Ok(());
        }
    }
    Err("The Live session ended before the turn completed.".into())
}
