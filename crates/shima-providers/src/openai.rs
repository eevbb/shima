//! OpenAI-style `/chat/completions`, spoken by OpenAI and most other
//! providers, local servers and proxies.

use serde_json::{Map, Value, json};
use shima_core::Role;
use shima_protocol::connections::{ModelInfo, ProviderKind};

use crate::sse::SseEvent;
use crate::{Acc, ChatRequest, Endpoint, Flow, ProviderError, error_message, str_at};

fn role(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
    }
}

pub(crate) fn build(endpoint: &Endpoint, request: &ChatRequest) -> Result<(String, Value), ProviderError> {
    let provider = endpoint.provider;
    let messages: Vec<Value> =
        request.messages.iter().map(|m| json!({"role": role(m.role), "content": m.content})).collect();
    let mut body = Map::new();
    body.insert("model".into(), request.model.clone().into());
    body.insert("messages".into(), messages.into());
    body.insert("stream".into(), request.options.stream.into());
    // Usage in the stream; not every compatible server accepts the option.
    if request.options.stream
        && matches!(
            provider,
            ProviderKind::OpenAi
                | ProviderKind::OpenRouter
                | ProviderKind::DeepSeek
                | ProviderKind::Groq
                | ProviderKind::XAi
        )
    {
        body.insert("stream_options".into(), json!({"include_usage": true}));
    }
    let s = &request.sampling;
    if let Some(max) = s.max_tokens {
        // OpenAI's newer models reject `max_tokens`; everyone else expects it.
        let key = if provider == ProviderKind::OpenAi { "max_completion_tokens" } else { "max_tokens" };
        body.insert(key.into(), max.into());
    }
    let mut float = |key: &str, value: Option<f64>| {
        if let Some(v) = value {
            body.insert(key.into(), v.into());
        }
    };
    float("temperature", s.temperature);
    float("top_p", s.top_p);
    float("frequency_penalty", s.frequency_penalty);
    float("presence_penalty", s.presence_penalty);
    // Already left out for providers that reject it (see `ProviderKind::supports`).
    if let Some(k) = s.top_k {
        body.insert("top_k".into(), k.into());
    }
    if !s.stop.is_empty() {
        body.insert("stop".into(), s.stop.clone().into());
    }
    let o = request.options;
    for (key, value) in crate::reasoning::openai(provider, o.reasoning, o.show_reasoning) {
        body.insert(key.into(), value);
    }
    Ok((endpoint.url("/chat/completions")?, Value::Object(body)))
}

fn check_error(value: &Value) -> Result<(), ProviderError> {
    match value.get("error") {
        Some(err) if !err.is_null() => Err(ProviderError::Remote(error_message(&value.to_string()))),
        _ => Ok(()),
    }
}

fn usage(value: &Value, acc: &mut Acc<'_, '_>) {
    if let Some(usage) = value.get("usage").filter(|u| u.is_object()) {
        acc.completion.usage.input_tokens = usage.get("prompt_tokens").and_then(Value::as_u64);
        acc.completion.usage.output_tokens = usage.get("completion_tokens").and_then(Value::as_u64);
    }
}

/// Reasoning text: DeepSeek uses `reasoning_content`, OpenRouter `reasoning`.
fn reasoning(part: &Value) -> Option<&str> {
    part.get("reasoning_content").or_else(|| part.get("reasoning")).and_then(Value::as_str)
}

pub(crate) fn event(event: &SseEvent, acc: &mut Acc<'_, '_>) -> Result<Flow, ProviderError> {
    if event.data.trim() == "[DONE]" {
        acc.finished = true;
        return Ok(Flow::Done);
    }
    let value: Value = serde_json::from_str(&event.data)
        .map_err(|e| ProviderError::Protocol(format!("bad stream chunk ({e}): {}", event.data)))?;
    check_error(&value)?;
    if let Some(choice) = value.pointer("/choices/0") {
        if let Some(delta) = choice.get("delta") {
            if let Some(r) = reasoning(delta) {
                acc.reasoning(r);
            }
            if let Some(text) = delta.get("content").and_then(Value::as_str) {
                acc.text(text);
            }
        }
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            acc.completion.finish_reason = Some(reason.to_owned());
            // Keep reading: the usage chunk and [DONE] follow.
            acc.finished = true;
        }
    }
    usage(&value, acc);
    Ok(Flow::Continue)
}

pub(crate) fn full(value: &Value, acc: &mut Acc<'_, '_>) -> Result<Flow, ProviderError> {
    check_error(value)?;
    let message = value.pointer("/choices/0/message").ok_or_else(|| {
        ProviderError::Protocol(format!("no reply in response: {}", error_message(&value.to_string())))
    })?;
    if let Some(r) = reasoning(message) {
        acc.reasoning(r);
    }
    if let Some(text) = message.get("content").and_then(Value::as_str) {
        acc.text(text);
    }
    acc.completion.finish_reason = str_at(value, "/choices/0/finish_reason").map(str::to_owned);
    usage(value, acc);
    acc.finished = true;
    Ok(Flow::Done)
}

/// `{"data": [{"id": ..., "name"|"display_name": ...}]}` (also used by Anthropic),
/// or a bare array from some local servers.
pub(crate) fn models(value: &Value) -> Vec<ModelInfo> {
    let list = value.get("data").unwrap_or(value).as_array().cloned().unwrap_or_default();
    list.iter()
        .filter_map(|m| {
            let id = m.get("id").and_then(Value::as_str)?.to_owned();
            let name =
                m.get("display_name").or_else(|| m.get("name")).and_then(Value::as_str).map(str::to_owned);
            Some(ModelInfo { id, name })
        })
        .collect()
}
