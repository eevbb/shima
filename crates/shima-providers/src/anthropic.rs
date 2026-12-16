//! Anthropic Messages API (`POST /v1/messages`, streamed).

use serde_json::{Map, Value, json};
use shima_core::Role;

use crate::normalize::alternating;
use crate::sse::SseEvent;
use crate::{Acc, ChatRequest, Endpoint, Flow, ProviderError, error_message, str_at};

/// Current API version. It rejects `temperature`, `top_p` and `top_k` on
/// every model, so those are only sent when a connection pins an older
/// version (e.g. `2023-06-01` for models that still honour them).
pub const DEFAULT_API_VERSION: &str = "2026-10-21";

/// `max_tokens` is required by this API. Current models think by default and
/// thinking counts toward the limit, so don't default it too low.
const DEFAULT_MAX_TOKENS: u32 = 16_000;

fn sampling_allowed(version: &str) -> bool {
    // Versions are ISO dates, so string order is date order.
    version < "2026-10-21"
}

pub(crate) fn build(endpoint: &Endpoint, request: &ChatRequest) -> Result<(String, Value), ProviderError> {
    let shaped = alternating(&request.messages);
    let messages: Vec<Value> = shaped
        .turns
        .iter()
        .map(|(role, text)| {
            let role = if *role == Role::Assistant { "assistant" } else { "user" };
            json!({"role": role, "content": text})
        })
        .collect();
    let s = &request.sampling;
    let mut body = Map::new();
    body.insert("model".into(), request.model.clone().into());
    body.insert("max_tokens".into(), s.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS).into());
    body.insert("stream".into(), request.options.stream.into());
    if let Some(system) = shaped.system {
        body.insert("system".into(), system.into());
    }
    body.insert("messages".into(), messages.into());
    if !s.stop.is_empty() {
        body.insert("stop_sequences".into(), s.stop.clone().into());
    }
    let version = endpoint.api_version.as_deref().unwrap_or(DEFAULT_API_VERSION);
    if sampling_allowed(version) {
        if let Some(t) = s.temperature {
            body.insert("temperature".into(), t.into());
        }
        if let Some(p) = s.top_p {
            body.insert("top_p".into(), p.into());
        }
        if let Some(k) = s.top_k {
            body.insert("top_k".into(), k.into());
        }
    }
    let o = request.options;
    crate::reasoning::anthropic(&mut body, &request.model, o.reasoning, o.show_reasoning);
    Ok((endpoint.url("/messages")?, Value::Object(body)))
}

pub(crate) fn event(event: &SseEvent, acc: &mut Acc<'_, '_>) -> Result<Flow, ProviderError> {
    let value: Value = serde_json::from_str(&event.data)
        .map_err(|e| ProviderError::Protocol(format!("bad stream event ({e}): {}", event.data)))?;
    match str_at(&value, "/type").unwrap_or_default() {
        "message_start" => {
            acc.completion.usage.input_tokens =
                value.pointer("/message/usage/input_tokens").and_then(Value::as_u64);
        }
        "content_block_delta" => match str_at(&value, "/delta/type").unwrap_or_default() {
            "text_delta" => acc.text(str_at(&value, "/delta/text").unwrap_or_default()),
            "thinking_delta" => acc.reasoning(str_at(&value, "/delta/thinking").unwrap_or_default()),
            _ => {}
        },
        "message_delta" => {
            if let Some(reason) = str_at(&value, "/delta/stop_reason") {
                acc.completion.finish_reason = Some(reason.to_owned());
            }
            if let Some(out) = value.pointer("/usage/output_tokens").and_then(Value::as_u64) {
                acc.completion.usage.output_tokens = Some(out);
            }
        }
        "message_stop" => {
            acc.finished = true;
            return Ok(Flow::Done);
        }
        "error" => return Err(ProviderError::Remote(error_message(&event.data))),
        _ => {} // ping, content_block_start/stop
    }
    Ok(Flow::Continue)
}

pub(crate) fn full(value: &Value, acc: &mut Acc<'_, '_>) -> Result<Flow, ProviderError> {
    if str_at(value, "/type") == Some("error") {
        return Err(ProviderError::Remote(error_message(&value.to_string())));
    }
    let blocks = value.get("content").and_then(Value::as_array).ok_or_else(|| {
        ProviderError::Protocol(format!("no content in response: {}", error_message(&value.to_string())))
    })?;
    for block in blocks {
        match str_at(block, "/type") {
            Some("text") => acc.text(str_at(block, "/text").unwrap_or_default()),
            Some("thinking") => acc.reasoning(str_at(block, "/thinking").unwrap_or_default()),
            _ => {}
        }
    }
    acc.completion.finish_reason = str_at(value, "/stop_reason").map(str::to_owned);
    acc.completion.usage.input_tokens = value.pointer("/usage/input_tokens").and_then(Value::as_u64);
    acc.completion.usage.output_tokens = value.pointer("/usage/output_tokens").and_then(Value::as_u64);
    acc.finished = true;
    Ok(Flow::Done)
}
