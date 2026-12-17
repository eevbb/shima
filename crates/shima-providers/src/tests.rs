use std::fmt::Write as _;

use serde_json::{Value, json};
use shima_core::Role;
use shima_protocol::connections::{AuthHeader, ProviderKind};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;

fn msg(role: Role, content: &str) -> ChatMessage {
    ChatMessage { role, content: content.into() }
}

fn request(model: &str) -> ChatRequest {
    ChatRequest {
        model: model.into(),
        messages: vec![
            msg(Role::System, "You are Sera."),
            msg(Role::Assistant, "Hello!"),
            msg(Role::User, "Hi"),
        ],
        sampling: Sampling {
            max_tokens: Some(300),
            temperature: Some(0.8),
            top_k: Some(40),
            ..Sampling::default()
        },
        options: ReplyOptions::default(),
    }
}

fn sse(events: &[&str]) -> String {
    events.iter().fold(String::new(), |mut out, e| {
        let _ = write!(out, "data: {e}\n\n");
        out
    })
}

fn sse_response(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body, "text/event-stream")
}

struct Run {
    result: Result<Completion, ProviderError>,
    events: Vec<StreamEvent>,
    /// What the tap was given, each as text.
    wire: Vec<String>,
    requests: Vec<Request>,
}

impl Run {
    fn body(&self) -> Value {
        serde_json::from_slice(&self.requests[0].body).unwrap()
    }
    fn header(&self, name: &str) -> Option<String> {
        self.requests[0].headers.get(name).map(|v| v.to_str().unwrap().to_owned())
    }
}

async fn run_mock(
    endpoint: Endpoint,
    api_path: &str,
    response: ResponseTemplate,
    request: &ChatRequest,
    server: &MockServer,
) -> Run {
    Mock::given(method("POST")).and(path(api_path)).respond_with(response).mount(server).await;
    let mut events = Vec::new();
    let mut wire = Vec::new();
    let mut tap = |w: Wire<'_>| {
        wire.push(match w {
            Wire::Request { url, body } => format!("request {url} {}", body["model"]),
            Wire::Response { status, stream } => format!("response {status} stream={stream}"),
            Wire::Body(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        });
    };
    let result = stream_chat(&http_client(), &endpoint, request, &mut |e| events.push(e), &mut tap).await;
    Run { result, events, wire, requests: server.received_requests().await.unwrap() }
}

fn endpoint(provider: ProviderKind, server: &MockServer, base_path: &str) -> Endpoint {
    Endpoint {
        base_url: Some(format!("{}{base_path}", server.uri())),
        credential: Some("sk-test".into()),
        ..Endpoint::new(provider)
    }
}

#[tokio::test]
async fn openai_stream_text_usage_and_request_shape() {
    let server = MockServer::start().await;
    let body = sse(&[
        r#"{"choices":[{"delta":{"role":"assistant","content":""}}]}"#,
        r#"{"choices":[{"delta":{"content":"Hel"}}]}"#,
        r#"{"choices":[{"delta":{"content":"lo"},"finish_reason":null}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        r#"{"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":2}}"#,
        "[DONE]",
    ]);
    let run = run_mock(
        endpoint(ProviderKind::OpenAi, &server, "/v1"),
        "/v1/chat/completions",
        sse_response(body),
        &request("gpt-test"),
        &server,
    )
    .await;
    let done = run.result.as_ref().unwrap();
    assert_eq!(done.text, "Hello");
    assert_eq!(done.finish_reason.as_deref(), Some("stop"));
    assert_eq!(done.usage.input_tokens, Some(12));
    assert_eq!(run.events, [StreamEvent::Text("Hel".into()), StreamEvent::Text("lo".into())]);

    assert_eq!(run.header("authorization").as_deref(), Some("Bearer sk-test"));
    let body = run.body();
    assert_eq!(body["model"], "gpt-test");
    assert_eq!(body["messages"][0], json!({"role": "system", "content": "You are Sera."}));
    assert_eq!(body["max_completion_tokens"], 300);
    assert!(body.get("max_tokens").is_none());
    assert!(body.get("top_k").is_none(), "OpenAI rejects top_k");
    assert_eq!(body["stream_options"]["include_usage"], true);

    // The tap: the request, then the stream as it came.
    assert_eq!(run.wire[0], format!("request {}/v1/chat/completions \"gpt-test\"", server.uri()));
    assert_eq!(run.wire[1], "response 200 stream=true");
    assert_eq!(
        run.wire[2..].concat(),
        sse(&[
            r#"{"choices":[{"delta":{"role":"assistant","content":""}}]}"#,
            r#"{"choices":[{"delta":{"content":"Hel"}}]}"#,
            r#"{"choices":[{"delta":{"content":"lo"},"finish_reason":null}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":2}}"#,
            "[DONE]",
        ])
    );
}

#[tokio::test]
async fn custom_server_without_key_gets_compatible_shape() {
    let server = MockServer::start().await;
    let body = sse(&[r#"{"choices":[{"delta":{"content":"ok"},"finish_reason":"stop"}]}"#]);
    let mut ep = endpoint(ProviderKind::Custom, &server, "/v1/");
    ep.credential = None;
    let run = run_mock(ep, "/v1/chat/completions", sse_response(body), &request("local"), &server).await;
    assert_eq!(run.result.as_ref().unwrap().text, "ok", "finish_reason without [DONE] is a complete reply");
    assert_eq!(run.header("authorization"), None);
    let body = run.body();
    assert_eq!(body["max_tokens"], 300);
    assert_eq!(body["top_k"], 40);
    assert!(body.get("stream_options").is_none());
}

#[tokio::test]
async fn custom_requires_base_url() {
    let err = stream_chat(
        &http_client(),
        &Endpoint::new(ProviderKind::Custom),
        &request("x"),
        &mut |_| {},
        &mut |_| {},
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProviderError::Config(_)), "{err}");
}

#[tokio::test]
async fn deepseek_reasoning_is_separate() {
    let server = MockServer::start().await;
    let body = sse(&[
        r#"{"choices":[{"delta":{"reasoning_content":"thinking..."}}]}"#,
        r#"{"choices":[{"delta":{"content":"answer"},"finish_reason":"stop"}]}"#,
        "[DONE]",
    ]);
    let run = run_mock(
        endpoint(ProviderKind::DeepSeek, &server, ""),
        "/chat/completions",
        sse_response(body),
        &request("r1"),
        &server,
    )
    .await;
    let done = run.result.as_ref().unwrap();
    assert_eq!((done.reasoning.as_str(), done.text.as_str()), ("thinking...", "answer"));
    assert_eq!(run.events[0], StreamEvent::Reasoning("thinking...".into()));
}

#[tokio::test]
async fn http_errors_carry_the_provider_message() {
    let server = MockServer::start().await;
    let response = ResponseTemplate::new(401).set_body_string(
        r#"{"error":{"message":"Incorrect API key provided","type":"invalid_request_error"}}"#,
    );
    let run = run_mock(
        endpoint(ProviderKind::OpenAi, &server, "/v1"),
        "/v1/chat/completions",
        response,
        &request("m"),
        &server,
    )
    .await;
    match run.result.unwrap_err() {
        ProviderError::Http { status, message } => {
            assert_eq!(status, 401);
            assert_eq!(message, "Incorrect API key provided");
        }
        other => panic!("{other}"),
    }
    assert_eq!(run.wire[1], "response 401 stream=false");
    assert!(run.wire[2].contains("Incorrect API key provided"), "the error's body is tapped: {:?}", run.wire);
}

#[tokio::test]
async fn cut_off_stream_is_interrupted_but_partial_text_was_streamed() {
    let server = MockServer::start().await;
    let body = sse(&[r#"{"choices":[{"delta":{"content":"partial"}}]}"#]);
    let run = run_mock(
        endpoint(ProviderKind::OpenAi, &server, "/v1"),
        "/v1/chat/completions",
        sse_response(body),
        &request("m"),
        &server,
    )
    .await;
    assert!(matches!(run.result, Err(ProviderError::Interrupted)));
    assert_eq!(run.events, [StreamEvent::Text("partial".into())]);
}

#[tokio::test]
async fn mid_stream_error_chunk() {
    let server = MockServer::start().await;
    let body = sse(&[
        r#"{"choices":[{"delta":{"content":"a"}}]}"#,
        r#"{"error":{"message":"upstream overloaded"}}"#,
    ]);
    let run = run_mock(
        endpoint(ProviderKind::OpenRouter, &server, "/api/v1"),
        "/api/v1/chat/completions",
        sse_response(body),
        &request("m"),
        &server,
    )
    .await;
    match run.result.as_ref().unwrap_err() {
        ProviderError::Remote(message) => assert_eq!(message, "upstream overloaded"),
        other => panic!("{other}"),
    }
    assert_eq!(run.header("x-title").as_deref(), Some("shima"));
}

#[tokio::test]
async fn sse_with_wrong_content_type_still_streams() {
    let server = MockServer::start().await;
    let body = sse(&[r#"{"choices":[{"delta":{"content":"plain"},"finish_reason":"stop"}]}"#]);
    let response = ResponseTemplate::new(200).set_body_string(body);
    let run = run_mock(
        endpoint(ProviderKind::Custom, &server, ""),
        "/chat/completions",
        response,
        &request("m"),
        &server,
    )
    .await;
    assert_eq!(run.result.as_ref().unwrap().text, "plain");
}

#[tokio::test]
async fn non_streaming_json_answer_is_accepted() {
    let server = MockServer::start().await;
    let response = ResponseTemplate::new(200).set_body_json(json!({
        "choices": [{"message": {"role": "assistant", "content": "whole reply"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 2}
    }));
    let run = run_mock(
        endpoint(ProviderKind::Custom, &server, ""),
        "/chat/completions",
        response,
        &request("m"),
        &server,
    )
    .await;
    let done = run.result.as_ref().unwrap();
    assert_eq!(done.text, "whole reply");
    assert_eq!(done.usage.output_tokens, Some(2));
    assert_eq!(run.wire[1], "response 200 stream=false");
    assert!(run.wire[2].contains("whole reply") && run.wire.len() == 3, "{:?}", run.wire);
}

#[tokio::test]
async fn reverse_proxy_with_custom_auth_header_and_extra_headers() {
    let server = MockServer::start().await;
    let body = sse(&[r#"{"choices":[{"delta":{"content":"via proxy"},"finish_reason":"stop"}]}"#]);
    let ep = Endpoint {
        base_url: Some(format!("{}/proxy/openai/", server.uri())),
        credential: Some("proxy-pass".into()),
        auth_header: AuthHeader::Header { name: "X-Proxy-Password".into() },
        extra_headers: vec![("X-Extra".into(), "1".into())],
        ..Endpoint::new(ProviderKind::OpenAi)
    };
    let run =
        run_mock(ep, "/proxy/openai/chat/completions", sse_response(body), &request("m"), &server).await;
    assert_eq!(run.result.as_ref().unwrap().text, "via proxy");
    assert_eq!(run.header("x-proxy-password").as_deref(), Some("proxy-pass"));
    assert_eq!(run.header("authorization"), None);
    assert_eq!(run.header("x-extra").as_deref(), Some("1"));
}

#[tokio::test]
async fn anthropic_stream_and_request_shape() {
    let server = MockServer::start().await;
    let body = [
        ("message_start", r#"{"type":"message_start","message":{"id":"msg_1","usage":{"input_tokens":20,"output_tokens":1}}}"#),
        ("content_block_start", r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#),
        ("content_block_delta", r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hmm"}}"#),
        ("ping", r#"{"type":"ping"}"#),
        ("content_block_delta", r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"*waves*"}}"#),
        ("message_delta", r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":9}}"#),
        ("message_stop", r#"{"type":"message_stop"}"#),
    ]
    .iter()
    .fold(String::new(), |mut out, (event, data)| {
        let _ = write!(out, "event: {event}\ndata: {data}\n\n");
        out
    });
    let run = run_mock(
        endpoint(ProviderKind::Anthropic, &server, "/v1"),
        "/v1/messages",
        sse_response(body),
        &request("claude-opus-5-5"),
        &server,
    )
    .await;
    let done = run.result.as_ref().unwrap();
    assert_eq!(done.text, "*waves*");
    assert_eq!(done.reasoning, "hmm");
    assert_eq!(done.finish_reason.as_deref(), Some("end_turn"));
    assert_eq!((done.usage.input_tokens, done.usage.output_tokens), (Some(20), Some(9)));

    assert_eq!(run.header("x-api-key").as_deref(), Some("sk-test"));
    assert_eq!(run.header("anthropic-version").as_deref(), Some(ANTHROPIC_DEFAULT_VERSION));
    let body = run.body();
    assert_eq!(body["system"], "You are Sera.");
    assert_eq!(body["max_tokens"], 300);
    assert_eq!(
        body["messages"],
        json!([
            {"role": "user", "content": "[Start]"},
            {"role": "assistant", "content": "Hello!"},
            {"role": "user", "content": "Hi"}
        ])
    );
    for field in ["temperature", "top_p", "top_k"] {
        assert!(body.get(field).is_none(), "{field} is rejected by the current API version");
    }
}

#[tokio::test]
async fn anthropic_older_api_version_sends_sampling() {
    let server = MockServer::start().await;
    let body = sse(&[r#"{"type":"message_stop"}"#]);
    let mut ep = endpoint(ProviderKind::Anthropic, &server, "/v1");
    ep.api_version = Some("2023-06-01".into());
    let mut req = request("claude-sonnet-4-6");
    req.sampling.max_tokens = None;
    let run = run_mock(ep, "/v1/messages", sse_response(body), &req, &server).await;
    run.result.as_ref().unwrap();
    assert_eq!(run.header("anthropic-version").as_deref(), Some("2023-06-01"));
    let body = run.body();
    assert_eq!(body["temperature"], 0.8);
    assert_eq!(body["top_k"], 40);
    assert_eq!(body["max_tokens"], 16_000, "required, so a default is sent");
}

#[tokio::test]
async fn anthropic_error_event_and_refusal() {
    let server = MockServer::start().await;
    let body = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n";
    let run = run_mock(
        endpoint(ProviderKind::Anthropic, &server, "/v1"),
        "/v1/messages",
        sse_response(body.into()),
        &request("m"),
        &server,
    )
    .await;
    assert!(matches!(run.result, Err(ProviderError::Remote(ref m)) if m == "Overloaded"));

    let server = MockServer::start().await;
    let body = sse(&[
        r#"{"type":"message_delta","delta":{"stop_reason":"refusal"},"usage":{"output_tokens":0}}"#,
        r#"{"type":"message_stop"}"#,
    ]);
    let run = run_mock(
        endpoint(ProviderKind::Anthropic, &server, "/v1"),
        "/v1/messages",
        sse_response(body),
        &request("m"),
        &server,
    )
    .await;
    assert_eq!(run.result.as_ref().unwrap().finish_reason.as_deref(), Some("refusal"));
}

#[tokio::test]
async fn gemini_stream_and_request_shape() {
    let server = MockServer::start().await;
    let body = sse(&[
        r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"plan","thought":true}]}}]}"#,
        r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"Hi "}]}}]}"#,
        r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"there"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":7,"candidatesTokenCount":3}}"#,
    ]);
    let run = run_mock(
        endpoint(ProviderKind::Gemini, &server, "/v1beta"),
        "/v1beta/models/gemini-test:streamGenerateContent",
        sse_response(body),
        &request("models/gemini-test"),
        &server,
    )
    .await;
    let done = run.result.as_ref().unwrap();
    assert_eq!((done.text.as_str(), done.reasoning.as_str()), ("Hi there", "plan"));
    assert_eq!(done.finish_reason.as_deref(), Some("STOP"));
    assert_eq!(done.usage.input_tokens, Some(7));

    assert_eq!(run.requests[0].url.query(), Some("alt=sse"));
    assert_eq!(run.header("x-goog-api-key").as_deref(), Some("sk-test"));
    let body = run.body();
    assert_eq!(body["systemInstruction"]["parts"][0]["text"], "You are Sera.");
    assert_eq!(body["contents"][1], json!({"role": "model", "parts": [{"text": "Hello!"}]}));
    assert_eq!(body["generationConfig"]["maxOutputTokens"], 300);
    assert_eq!(body["generationConfig"]["topK"], 40);
    assert_eq!(body["safetySettings"].as_array().unwrap().len(), 4);
}

#[tokio::test]
async fn without_streaming_each_api_is_asked_for_one_piece() {
    let server = MockServer::start().await;
    let quiet = |model: &str| ChatRequest {
        options: ReplyOptions { stream: false, reasoning: Reasoning::High, show_reasoning: true },
        ..request(model)
    };
    let response = ResponseTemplate::new(200).set_body_json(json!({
        "candidates": [{"content": {"parts": [{"text": "hm", "thought": true}, {"text": "Hi"}]}, "finishReason": "STOP"}]
    }));
    let run = run_mock(
        endpoint(ProviderKind::Gemini, &server, "/v1beta"),
        "/v1beta/models/gemini-2.5-flash:generateContent",
        response,
        &quiet("gemini-2.5-flash"),
        &server,
    )
    .await;
    let done = run.result.as_ref().unwrap();
    assert_eq!((done.text.as_str(), done.reasoning.as_str()), ("Hi", "hm"));
    assert_eq!(
        run.body()["generationConfig"]["thinkingConfig"],
        json!({"thinkingBudget": 150, "includeThoughts": true})
    );

    let server = MockServer::start().await;
    let response = ResponseTemplate::new(200).set_body_json(json!({
        "choices": [{"message": {"content": "Hi"}, "finish_reason": "stop"}]
    }));
    let run = run_mock(
        endpoint(ProviderKind::OpenAi, &server, ""),
        "/chat/completions",
        response,
        &quiet("gpt-5"),
        &server,
    )
    .await;
    let body = run.body();
    assert_eq!((body["stream"].clone(), body.get("stream_options")), (json!(false), None));
    assert_eq!(body["reasoning_effort"], "high");
}

#[tokio::test]
async fn gemini_blocked_prompt() {
    let server = MockServer::start().await;
    let body = sse(&[r#"{"promptFeedback":{"blockReason":"PROHIBITED_CONTENT"}}"#]);
    let run = run_mock(
        endpoint(ProviderKind::Gemini, &server, "/v1beta"),
        "/v1beta/models/g:streamGenerateContent",
        sse_response(body),
        &request("g"),
        &server,
    )
    .await;
    assert!(matches!(run.result, Err(ProviderError::Remote(ref m)) if m.contains("PROHIBITED_CONTENT")));
}

async fn models_for(provider: ProviderKind, base_path: &str, api_path: &str, body: Value) -> Vec<ModelInfo> {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(api_path))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    list_models(&http_client(), &endpoint(provider, &server, base_path)).await.unwrap()
}

#[tokio::test]
async fn model_lists() {
    let openai =
        models_for(ProviderKind::OpenAi, "/v1", "/v1/models", json!({"data": [{"id": "b"}, {"id": "a"}]}))
            .await;
    assert_eq!(openai.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["a", "b"]);

    let anthropic = models_for(
        ProviderKind::Anthropic,
        "/v1",
        "/v1/models",
        json!({"data": [{"id": "claude-opus-5-5", "display_name": "Claude Opus 5.5"}], "has_more": false}),
    )
    .await;
    assert_eq!(anthropic[0].name.as_deref(), Some("Claude Opus 5.5"));

    let gemini = models_for(
        ProviderKind::Gemini,
        "/v1beta",
        "/v1beta/models",
        json!({"models": [
            {"name": "models/gemini-x", "displayName": "Gemini X", "supportedGenerationMethods": ["generateContent"]},
            {"name": "models/embed", "supportedGenerationMethods": ["embedContent"]}
        ]}),
    )
    .await;
    assert_eq!(gemini, [ModelInfo { id: "gemini-x".into(), name: Some("Gemini X".into()) }]);
}

#[test]
fn error_message_extraction() {
    assert_eq!(error_message(r#"{"error":{"message":"bad key"}}"#), "bad key");
    assert_eq!(error_message(r#"[{"error":{"code":400,"message":"gemini says no"}}]"#), "gemini says no");
    assert_eq!(error_message(r#"{"error":"plain"}"#), "plain");
    assert_eq!(error_message(r#"{"detail":"Not Found"}"#), "Not Found");
    assert_eq!(error_message("<html>502 Bad Gateway</html>"), "<html>502 Bad Gateway</html>");
    assert_eq!(error_message(""), "(no details)");
    assert!(error_message(&"x".repeat(1000)).ends_with('…'));
}

#[test]
fn invalid_header_names_are_config_errors() {
    let ep = Endpoint {
        extra_headers: vec![("bad header".into(), "v".into())],
        ..Endpoint::new(ProviderKind::OpenAi)
    };
    assert!(matches!(ep.headers(), Err(ProviderError::Config(_))));
}
