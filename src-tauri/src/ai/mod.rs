mod oauth;

use reqwest::{Client, RequestBuilder, Response};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashMap, time::Duration};
use tauri::{AppHandle, Manager, State};
use tokio::sync::Mutex;

type Result<T> = std::result::Result<T, &'static str>;
const LIMIT: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, Deserialize, Eq, Hash, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Chatgpt,
    Openai,
    Gemini,
    Claude,
}

#[derive(Default)]
pub struct AiState {
    session: Mutex<Option<oauth::Session>>,
    keys: Mutex<HashMap<Provider, String>>,
}

#[derive(Serialize)]
pub struct Status {
    chatgpt: bool,
    openai: bool,
    gemini: bool,
    claude: bool,
}

fn client() -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(90))
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "aiNetwork")
}

#[tauri::command]
pub async fn ai_status(ai: State<'_, AiState>) -> Result<Status> {
    let chatgpt = ai.session.try_lock().map_err(|_| "aiBusy")?.is_some();
    let keys = ai.keys.lock().await;
    Ok(Status {
        chatgpt,
        openai: keys.contains_key(&Provider::Openai),
        gemini: keys.contains_key(&Provider::Gemini),
        claude: keys.contains_key(&Provider::Claude),
    })
}

#[tauri::command]
pub async fn ai_sign_in(app: AppHandle, ai: State<'_, AiState>, new_account: bool) -> Result<bool> {
    let mut slot = ai.session.try_lock().map_err(|_| "aiBusy")?;
    if slot.is_some() {
        return Ok(false);
    }
    let path = app
        .path()
        .app_config_dir()
        .map_err(|_| "aiAuth")?
        .join("chatgpt-host-id");
    let (session, first) = oauth::sign_in(&client()?, &path, new_account).await?;
    *slot = Some(session);
    Ok(first)
}

#[tauri::command]
pub fn ai_usage() -> Result<()> {
    open::that_detached("https://chatgpt.com/settings/usage").map_err(|_| "aiNetwork")
}

#[tauri::command]
pub async fn ai_sign_out(ai: State<'_, AiState>) -> Result<()> {
    let mut slot = ai.session.try_lock().map_err(|_| "aiBusy")?;
    if let Some(session) = slot.take() {
        session.revoke(&client().map_err(|_| "aiRevoke")?).await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn ai_save_key(
    ai: State<'_, AiState>,
    provider: Provider,
    key: Option<String>,
) -> Result<()> {
    if provider == Provider::Chatgpt {
        return Err("aiInput");
    }
    let mut keys = ai.keys.lock().await;
    if let Some(key) = key {
        let key = key.trim();
        if key.is_empty() || key.len() > 4096 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("aiInput");
        }
        keys.insert(provider, key.into());
    } else {
        keys.remove(&provider);
    }
    Ok(())
}

#[tauri::command]
pub async fn ai_ask(
    ai: State<'_, AiState>,
    provider: Provider,
    model: String,
    prompt: String,
) -> Result<String> {
    let model = model.trim();
    let prompt = prompt.trim();
    if !valid_model(model) || prompt.is_empty() || prompt.chars().count() > 16_000 {
        return Err("aiInput");
    }
    let client = client()?;
    if provider == Provider::Chatgpt {
        let mut slot = ai.session.try_lock().map_err(|_| "aiBusy")?;
        let session = slot.as_mut().ok_or("aiCredential")?;
        let result = match session.access(&client).await {
            Ok(token) => send(&client, provider, model, prompt, token).await,
            Err(error) => Err(error),
        };
        if matches!(result, Err("aiAuth" | "aiDenied")) {
            *slot = None;
        }
        return result;
    }
    let key = ai
        .keys
        .lock()
        .await
        .get(&provider)
        .cloned()
        .ok_or("aiCredential")?;
    send(&client, provider, model, prompt, &key).await
}

fn valid_model(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._:".contains(&b))
}

fn request(
    client: &Client,
    provider: Provider,
    model: &str,
    prompt: &str,
    key: &str,
) -> RequestBuilder {
    match provider {
        Provider::Chatgpt | Provider::Openai => {
            let mut body = json!({"model": model, "input": [{"role": "user", "content": prompt}],
                "store": false, "stream": provider == Provider::Chatgpt});
            if provider == Provider::Openai { body["max_output_tokens"] = json!(2048); }
            client.post(format!("{}/responses", oauth::RESOURCE)).bearer_auth(key).json(&body)
        }
        Provider::Gemini => client.post(format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"))
            .header("x-goog-api-key", key)
            .json(&json!({"contents": [{"role":"user", "parts": [{"text": prompt}]}], "generationConfig": {"maxOutputTokens": 2048}})),
        Provider::Claude => client.post("https://api.anthropic.com/v1/messages").bearer_auth(key)
            .header("anthropic-version", "2026-10-21")
            .json(&json!({"model": model, "max_tokens": 2048, "messages": [{"role": "user", "content": prompt}]})),
    }
}

async fn send(
    client: &Client,
    provider: Provider,
    model: &str,
    prompt: &str,
    key: &str,
) -> Result<String> {
    let response = request(client, provider, model, prompt, key)
        .send()
        .await
        .map_err(|_| "aiNetwork")?;
    match response.status().as_u16() {
        200..=299 => (),
        401 => return Err("aiAuth"),
        403 => {
            return Err(if provider == Provider::Chatgpt {
                "aiDenied"
            } else {
                "aiAccess"
            })
        }
        429 => return Err("aiQuota"),
        400 | 404 => return Err("aiModel"),
        _ => return Err("aiNetwork"),
    }
    if provider == Provider::Chatgpt {
        return stream(response).await;
    }
    let mut response = response;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "aiNetwork")? {
        if bytes.len() + chunk.len() > LIMIT {
            return Err("aiResponse");
        }
        bytes.extend_from_slice(&chunk);
    }
    let body: Value = serde_json::from_slice(&bytes).map_err(|_| "aiResponse")?;
    answer(provider, &body)
}

fn answer(provider: Provider, body: &Value) -> Result<String> {
    let get = |value: &Value, kind: &str| {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["type"] == kind)
            .filter_map(|part| part["text"].as_str().map(str::to_owned))
            .collect::<Vec<_>>()
    };
    let text = match provider {
        Provider::Chatgpt | Provider::Openai => body["output"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["type"] == "message")
            .flat_map(|item| get(&item["content"], "output_text"))
            .collect::<Vec<_>>(),
        Provider::Gemini => body["candidates"][0]["content"]["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|part| part["thought"] != true)
            .filter_map(|part| part["text"].as_str().map(str::to_owned))
            .collect(),
        Provider::Claude => get(&body["content"], "text"),
    }
    .join("\n");
    if text.trim().is_empty() {
        Err("aiResponse")
    } else {
        Ok(text)
    }
}

async fn stream(mut response: Response) -> Result<String> {
    let mut pending = Vec::new();
    let mut total = 0;
    while let Some(chunk) = response.chunk().await.map_err(|_| "aiNetwork")? {
        total += chunk.len();
        if total > LIMIT {
            return Err("aiResponse");
        }
        pending.extend_from_slice(&chunk);
        let mut consumed = 0;
        while let Some(offset) = pending[consumed..].iter().position(|byte| *byte == b'\n') {
            let end = consumed + offset;
            if let Some(text) = stream_line(&pending[consumed..end])? {
                return Ok(text);
            }
            consumed = end + 1;
        }
        pending.drain(..consumed);
    }
    stream_line(&pending)?.ok_or("aiResponse")
}

fn stream_line(line: &[u8]) -> Result<Option<String>> {
    let Some(data) = line.strip_prefix(b"data:") else {
        return Ok(None);
    };
    let data = std::str::from_utf8(data).map_err(|_| "aiResponse")?.trim();
    if data.is_empty() || data == "[DONE]" {
        return Ok(None);
    }
    let event: Value = serde_json::from_str(data).map_err(|_| "aiResponse")?;
    match event["type"].as_str() {
        Some("response.completed") => answer(Provider::Chatgpt, &event["response"]).map(Some),
        Some("response.failed" | "response.incomplete" | "error") => Err("aiResponse"),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_responses_extract_only_text() {
        assert_eq!(
            answer(
                Provider::Openai,
                &json!({"output":[{"type":"message","content":[{"type":"output_text","text":"東京"}]}]})
            ),
            Ok("東京".into())
        );
        assert_eq!(
            answer(
                Provider::Gemini,
                &json!({"candidates":[{"content":{"parts":[{"thought":true,"text":"private"},{"text":"回答"}]}}]})
            ),
            Ok("回答".into())
        );
        assert_eq!(
            answer(
                Provider::Claude,
                &json!({"content":[{"type":"text","text":"Hi"}]})
            ),
            Ok("Hi".into())
        );
        assert!(answer(Provider::Claude, &json!({"content":[]})).is_err());
    }

    #[test]
    fn chatgpt_requires_a_completed_response() {
        assert_eq!(
            stream_line(br#"data: {"type":"response.output_text.delta","delta":"partial"}"#),
            Ok(None)
        );
        assert_eq!(
            stream_line(br#"data: {"type":"response.failed"}"#),
            Err("aiResponse")
        );
        assert_eq!(stream_line(br#"data: {"type":"response.completed","response":{"output":[{"type":"message","content":[{"type":"output_text","text":"Hi"}]}]}}"#), Ok(Some("Hi".into())));
    }

    #[test]
    fn model_cannot_change_endpoint() {
        assert!(valid_model("gemini-2.5-flash"));
        assert!(!valid_model("../other?key=x"));
    }
}
