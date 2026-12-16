//! Google Gemini (`models/{model}:streamGenerateContent?alt=sse`).

use serde_json::{Map, Value, json};
use shima_core::Role;
use shima_protocol::connections::ModelInfo;

use crate::normalize::alternating;
use crate::{Acc, ChatRequest, Endpoint, Flow, ProviderError, error_message, str_at};

/// Roleplay frontends conventionally turn Gemini's adjustable safety filters
/// off and leave content decisions to the user.
const SAFETY_CATEGORIES: [&str; 4] = [
    "HARM_CATEGORY_HARASSMENT",
    "HARM_CATEGORY_HATE_SPEECH",
    "HARM_CATEGORY_SEXUALLY_EXPLICIT",
    "HARM_CATEGORY_DANGEROUS_CONTENT",
];

pub(crate) fn build(endpoint: &Endpoint, request: &ChatRequest) -> Result<(String, Value), ProviderError> {
    let model = request.model.trim().trim_start_matches("models/");
    if model.is_empty() {
        return Err(ProviderError::Config("no model selected".into()));
    }
    let shaped = alternating(&request.messages);
    let contents: Vec<Value> = shaped
        .turns
        .iter()
        .map(|(role, text)| {
            let role = if *role == Role::Assistant { "model" } else { "user" };
            json!({"role": role, "parts": [{"text": text}]})
        })
        .collect();

    let s = &request.sampling;
    let mut config = Map::new();
    let mut set = |key: &str, value: Option<Value>| {
        if let Some(v) = value {
            config.insert(key.into(), v);
        }
    };
    set("maxOutputTokens", s.max_tokens.map(Value::from));
    set("temperature", s.temperature.map(Value::from));
    set("topP", s.top_p.map(Value::from));
    set("topK", s.top_k.map(Value::from));
    set("presencePenalty", s.presence_penalty.map(Value::from));
    set("frequencyPenalty", s.frequency_penalty.map(Value::from));
    set("stopSequences", (!s.stop.is_empty()).then(|| s.stop.clone().into()));
    let o = request.options;
    set("thinkingConfig", crate::reasoning::gemini(model, o.reasoning, o.show_reasoning, s.max_tokens));

    let mut body = Map::new();
    body.insert("contents".into(), contents.into());
    if let Some(system) = shaped.system {
        body.insert("systemInstruction".into(), json!({"parts": [{"text": system}]}));
    }
    if !config.is_empty() {
        body.insert("generationConfig".into(), Value::Object(config));
    }
    let safety: Vec<Value> =
        SAFETY_CATEGORIES.iter().map(|c| json!({"category": c, "threshold": "BLOCK_NONE"})).collect();
    body.insert("safetySettings".into(), safety.into());
    let method = if request.options.stream { "streamGenerateContent?alt=sse" } else { "generateContent" };
    Ok((endpoint.url(&format!("/models/{model}:{method}"))?, Value::Object(body)))
}

/// One streamed chunk, or a whole (possibly array-wrapped) non-streamed response.
pub(crate) fn chunk(value: &Value, acc: &mut Acc<'_, '_>) -> Result<Flow, ProviderError> {
    if let Some(items) = value.as_array() {
        for item in items {
            chunk(item, acc)?;
        }
        return Ok(Flow::Continue);
    }
    if value.get("error").is_some() {
        return Err(ProviderError::Remote(error_message(&value.to_string())));
    }
    if let Some(reason) = str_at(value, "/promptFeedback/blockReason") {
        return Err(ProviderError::Remote(format!("Gemini blocked the prompt ({reason})")));
    }
    if let Some(candidate) = value.pointer("/candidates/0") {
        for part in candidate.pointer("/content/parts").and_then(Value::as_array).into_iter().flatten() {
            let text = str_at(part, "/text").unwrap_or_default();
            if part.get("thought").and_then(Value::as_bool) == Some(true) {
                acc.reasoning(text);
            } else {
                acc.text(text);
            }
        }
        if let Some(reason) = str_at(candidate, "/finishReason") {
            acc.completion.finish_reason = Some(reason.to_owned());
            acc.finished = true;
        }
    }
    if let Some(usage) = value.get("usageMetadata") {
        acc.completion.usage.input_tokens = usage.get("promptTokenCount").and_then(Value::as_u64);
        acc.completion.usage.output_tokens = usage.get("candidatesTokenCount").and_then(Value::as_u64);
    }
    Ok(Flow::Continue)
}

pub(crate) fn models(value: &Value) -> Vec<ModelInfo> {
    value
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|m| {
            m.get("supportedGenerationMethods")
                .and_then(Value::as_array)
                .is_none_or(|methods| methods.iter().any(|x| x == "generateContent"))
        })
        .filter_map(|m| {
            let id = str_at(m, "/name")?.trim_start_matches("models/").to_owned();
            Some(ModelInfo { id, name: str_at(m, "/displayName").map(str::to_owned) })
        })
        .collect()
}
