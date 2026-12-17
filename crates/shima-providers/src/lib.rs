//! Streaming chat clients for AI providers.
//!
//! One provider-neutral request ([`ChatRequest`]) and event stream
//! ([`StreamEvent`]), with thin adapters for the three wire formats:
//! OpenAI-compatible chat completions, Anthropic Messages and Google Gemini.
//! Cancel a generation by dropping the [`stream_chat`] future.

#![cfg_attr(test, allow(clippy::unwrap_used))]

mod anthropic;
mod gemini;
mod normalize;
mod openai;
mod reasoning;
mod sse;

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use shima_core::Role;
use shima_protocol::connections::{AuthHeader, ModelInfo, ProviderKind, Usage, WireApi};
pub use shima_protocol::presets::Reasoning;

pub use anthropic::DEFAULT_API_VERSION as ANTHROPIC_DEFAULT_VERSION;
pub use reqwest;
use sse::{SseEvent, SseParser};

#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

/// Generation settings. `None` means "don't send; use the provider's default".
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sampling {
    pub max_tokens: Option<u32>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u32>,
    pub frequency_penalty: Option<f64>,
    pub presence_penalty: Option<f64>,
    pub stop: Vec<String>,
}

impl Sampling {
    /// Only the settings `provider` takes (see `ProviderKind::supports`).
    #[must_use]
    pub fn for_provider(&self, provider: ProviderKind) -> Sampling {
        use shima_protocol::connections::SamplingParam as P;
        let keep = |p: P| provider.supports(p);
        // Within the range the provider accepts.
        let float = |p: P, v: Option<f64>| {
            v.filter(|_| keep(p)).map(|v| match p.range(provider) {
                Some((lo, hi)) => v.clamp(lo, hi),
                None => v,
            })
        };
        Sampling {
            max_tokens: self.max_tokens,
            temperature: float(P::Temperature, self.temperature),
            top_p: float(P::TopP, self.top_p),
            top_k: self.top_k.filter(|_| keep(P::TopK)),
            frequency_penalty: float(P::FrequencyPenalty, self.frequency_penalty),
            presence_penalty: float(P::PresencePenalty, self.presence_penalty),
            stop: if keep(P::Stop) { self.stop.clone() } else { Vec::new() },
        }
    }
}

/// How the reply is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplyOptions {
    /// Ask for the reply in pieces as it's written.
    pub stream: bool,
    pub reasoning: Reasoning,
    /// Ask for the model's thoughts, where the provider hides them otherwise.
    pub show_reasoning: bool,
}

impl Default for ReplyOptions {
    fn default() -> Self {
        Self { stream: true, reasoning: Reasoning::Default, show_reasoning: true }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    pub sampling: Sampling,
    pub options: ReplyOptions,
}

/// Pieces of the reply as they arrive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEvent {
    Text(String),
    /// Reasoning/"thinking" text, for models and providers that expose it.
    Reasoning(String),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Completion {
    pub text: String,
    pub reasoning: String,
    /// The provider's own stop reason (`stop`, `end_turn`, `length`, `refusal`, ...).
    pub finish_reason: Option<String>,
    pub usage: Usage,
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("invalid connection settings: {0}")]
    Config(String),
    #[error("couldn't reach {url}: {message}")]
    Connect { url: String, message: String },
    #[error("the provider rejected the request (HTTP {status}): {message}")]
    Http { status: u16, message: String },
    #[error("the provider reported an error: {0}")]
    Remote(String),
    #[error("the connection dropped before the reply finished")]
    Interrupted,
    #[error("unexpected response from the provider: {0}")]
    Protocol(String),
}

/// Everything needed to talk to one provider account.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Endpoint {
    pub provider: ProviderKind,
    /// Overrides the provider's default URL (reverse proxies, custom servers).
    pub base_url: Option<String>,
    /// API key, or reverse-proxy password.
    pub credential: Option<String>,
    pub auth_header: AuthHeader,
    pub extra_headers: Vec<(String, String)>,
    /// Anthropic only: `anthropic-version`.
    pub api_version: Option<String>,
}

impl Endpoint {
    pub fn new(provider: ProviderKind) -> Self {
        Self {
            provider,
            base_url: None,
            credential: None,
            auth_header: AuthHeader::ProviderDefault,
            extra_headers: Vec::new(),
            api_version: None,
        }
    }

    fn base(&self) -> Result<&str, ProviderError> {
        self.base_url
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .or(self.provider.default_base_url())
            .map(|u| u.trim_end_matches('/'))
            .ok_or_else(|| ProviderError::Config("a base URL is required for custom providers".into()))
    }

    pub(crate) fn url(&self, path: &str) -> Result<String, ProviderError> {
        Ok(format!("{}{path}", self.base()?))
    }

    pub(crate) fn headers(&self) -> Result<HeaderMap, ProviderError> {
        let mut headers = HeaderMap::new();
        let mut insert = |name: &str, value: &str| -> Result<(), ProviderError> {
            let name = HeaderName::from_bytes(name.trim().as_bytes())
                .map_err(|_| ProviderError::Config(format!("invalid header name {name:?}")))?;
            let mut value = HeaderValue::from_str(value.trim())
                .map_err(|_| ProviderError::Config(format!("invalid value for header {name}")))?;
            value.set_sensitive(true);
            headers.insert(name, value);
            Ok(())
        };
        if let Some(credential) = self.credential.as_deref().filter(|c| !c.trim().is_empty()) {
            let auth = match &self.auth_header {
                AuthHeader::ProviderDefault => self.provider.default_auth_header(),
                other => other.clone(),
            };
            match auth {
                AuthHeader::Bearer | AuthHeader::ProviderDefault => {
                    insert("authorization", &format!("Bearer {}", credential.trim()))?;
                }
                AuthHeader::Header { name } => insert(&name, credential)?,
                AuthHeader::None => {}
            }
        }
        match self.provider {
            ProviderKind::Anthropic => insert(
                "anthropic-version",
                self.api_version.as_deref().unwrap_or(anthropic::DEFAULT_API_VERSION),
            )?,
            ProviderKind::OpenRouter => insert("x-title", "shima")?,
            _ => {}
        }
        for (name, value) in &self.extra_headers {
            insert(name, value)?;
        }
        Ok(headers)
    }
}

/// A client suited to long streaming generations.
pub fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        // Per-read timeout: thinking models can be quiet for a while before the first token.
        .read_timeout(Duration::from_secs(300))
        .user_agent(concat!("shima/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("HTTP client builds")
}

/// Callback for streamed pieces of the reply.
pub type Sink<'a> = dyn FnMut(StreamEvent) + Send + 'a;

/// What goes over the wire, as it goes: the request as sent, then the
/// response as it comes. Headers aren't included: they hold the key.
#[derive(Debug, Clone, Copy)]
pub enum Wire<'a> {
    Request {
        url: &'a str,
        body: &'a Value,
    },
    /// Its status, and whether its body is a stream of events (else one
    /// piece, or an error).
    Response {
        status: u16,
        stream: bool,
    },
    /// The body, as it arrives: in one piece, or one chunk at a time.
    Body(&'a [u8]),
}

/// Callback for what goes over the wire ([`Wire`]).
pub type Tap<'a> = dyn FnMut(Wire<'_>) + Send + 'a;

/// Accumulates the reply while forwarding pieces to the sink.
pub(crate) struct Acc<'s, 'a> {
    sink: &'s mut Sink<'a>,
    completion: Completion,
    /// The provider signaled a proper end of the reply.
    finished: bool,
}

impl Acc<'_, '_> {
    fn text(&mut self, text: &str) {
        if !text.is_empty() {
            self.completion.text.push_str(text);
            (self.sink)(StreamEvent::Text(text.to_owned()));
        }
    }

    fn reasoning(&mut self, text: &str) {
        if !text.is_empty() {
            self.completion.reasoning.push_str(text);
            (self.sink)(StreamEvent::Reasoning(text.to_owned()));
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Flow {
    Continue,
    Done,
}

/// Generate a reply, calling `sink` for each streamed piece and `tap` with
/// what goes over the wire.
///
/// On error, everything already passed to `sink` is the partial reply.
pub async fn stream_chat(
    client: &reqwest::Client,
    endpoint: &Endpoint,
    request: &ChatRequest,
    sink: &mut Sink<'_>,
    tap: &mut Tap<'_>,
) -> Result<Completion, ProviderError> {
    let wire = endpoint.provider.wire();
    let request =
        &ChatRequest { sampling: request.sampling.for_provider(endpoint.provider), ..request.clone() };
    let (url, body) = match wire {
        WireApi::OpenAiChat => openai::build(endpoint, request)?,
        WireApi::Anthropic => anthropic::build(endpoint, request)?,
        WireApi::Gemini => gemini::build(endpoint, request)?,
    };
    let headers = endpoint.headers()?;
    tap(Wire::Request { url: &url, body: &body });
    let response =
        client.post(&url).headers(headers).json(&body).send().await.map_err(|e| connect_error(&url, &e))?;
    // Only an explicit JSON content type means "not a stream": some servers
    // send SSE labeled text/plain or with no content type at all.
    let is_json = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("json"));
    let status = response.status();
    tap(Wire::Response { status: status.as_u16(), stream: status.is_success() && !is_json });
    let response = check_status(response, tap).await?;

    let mut acc = Acc { sink, completion: Completion::default(), finished: false };
    if is_json {
        // Some proxies and servers ignore `stream: true` and answer in one piece.
        let bytes = response.bytes().await.map_err(|_| ProviderError::Interrupted)?;
        tap(Wire::Body(&bytes));
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|e| ProviderError::Protocol(e.to_string()))?;
        match wire {
            WireApi::OpenAiChat => openai::full(&value, &mut acc)?,
            WireApi::Anthropic => anthropic::full(&value, &mut acc)?,
            WireApi::Gemini => gemini::chunk(&value, &mut acc)?,
        };
        return Ok(acc.completion);
    }

    let handle = |event: &SseEvent, acc: &mut Acc<'_, '_>| match wire {
        WireApi::OpenAiChat => openai::event(event, acc),
        WireApi::Anthropic => anthropic::event(event, acc),
        WireApi::Gemini => {
            let value: Value =
                serde_json::from_str(&event.data).map_err(|e| ProviderError::Protocol(e.to_string()))?;
            gemini::chunk(&value, acc)
        }
    };
    let mut parser = SseParser::new();
    let mut bytes = response.bytes_stream();
    'read: while let Some(chunk) = bytes.next().await {
        let chunk = chunk.map_err(|_| ProviderError::Interrupted)?;
        tap(Wire::Body(&chunk));
        for event in parser.push(&chunk) {
            if handle(&event, &mut acc)? == Flow::Done {
                break 'read;
            }
        }
    }
    for event in parser.finish() {
        handle(&event, &mut acc)?;
    }
    if acc.finished { Ok(acc.completion) } else { Err(ProviderError::Interrupted) }
}

/// List the models the endpoint offers.
pub async fn list_models(
    client: &reqwest::Client,
    endpoint: &Endpoint,
) -> Result<Vec<ModelInfo>, ProviderError> {
    let wire = endpoint.provider.wire();
    let url = match wire {
        WireApi::OpenAiChat => endpoint.url("/models")?,
        WireApi::Anthropic => endpoint.url("/models?limit=1000")?,
        WireApi::Gemini => endpoint.url("/models?pageSize=1000")?,
    };
    let response = client
        .get(&url)
        .headers(endpoint.headers()?)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| connect_error(&url, &e))?;
    let value: Value = check_status(response, &mut |_| {})
        .await?
        .json()
        .await
        .map_err(|e| ProviderError::Protocol(e.to_string()))?;
    let mut models = match wire {
        WireApi::OpenAiChat | WireApi::Anthropic => openai::models(&value),
        WireApi::Gemini => gemini::models(&value),
    };
    models.sort_by(|a, b| a.id.cmp(&b.id));
    models.dedup_by(|a, b| a.id == b.id);
    Ok(models)
}

fn connect_error(url: &str, err: &reqwest::Error) -> ProviderError {
    // reqwest's own message repeats the URL; the root cause (refused, DNS
    // failure, certificate problem...) is what the user needs.
    let message = if err.is_timeout() {
        "timed out".to_owned()
    } else {
        let mut root: &dyn std::error::Error = err;
        while let Some(source) = root.source() {
            root = source;
        }
        root.to_string()
    };
    ProviderError::Connect { url: url.to_owned(), message }
}

/// The response if it's a success; else its error, its body passed to `tap`.
async fn check_status(
    response: reqwest::Response,
    tap: &mut Tap<'_>,
) -> Result<reqwest::Response, ProviderError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.text().await.unwrap_or_default();
    tap(Wire::Body(body.as_bytes()));
    Err(ProviderError::Http { status: status.as_u16(), message: error_message(&body) })
}

/// Pull a human-readable message out of an error body (most APIs use
/// `{"error": {"message": ...}}`), falling back to the raw text.
pub(crate) fn error_message(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        let value = value.as_array().and_then(|a| a.first()).unwrap_or(&value);
        let found =
            [value.pointer("/error/message"), value.get("error"), value.get("message"), value.get("detail")]
                .into_iter()
                .flatten()
                .find_map(Value::as_str);
        if let Some(message) = found {
            return message.to_owned();
        }
    }
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return "(no details)".to_owned();
    }
    let mut short: String = trimmed.chars().take(300).collect();
    if short.len() < trimmed.len() {
        short.push('…');
    }
    short
}

/// Shorthand for reading JSON fields in the adapters.
pub(crate) fn str_at<'v>(value: &'v Value, pointer: &str) -> Option<&'v str> {
    value.pointer(pointer).and_then(Value::as_str)
}

#[cfg(test)]
mod tests;
