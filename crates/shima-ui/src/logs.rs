//! Logs: your requests to providers, as sent, and their responses, as they
//! came (the server's logs.rs keeps the latest, in memory).

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_params_map;
use serde_json::Value;
use shima_protocol::logs::{LogEntry, LogState, LogSummary, LogWhat};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::highlight::highlight;
use crate::list::{ListBar, Listing, Pager, Sort, no_match};
use crate::logos::ProviderLogo;
use crate::panel::links;
use crate::socket::Socket;
use crate::ui::{Actions, PageHeader};
use crate::util::{ago, copy_text, store, stored, when};

/// How requests are shown, kept in this browser: "json", else messages.
const REQUEST_VIEW_KEY: &str = "shima.log-request-view";

/// "512 B", "3.4 KB", "1.2 MB".
fn bytes(n: usize) -> String {
    #[allow(clippy::cast_precision_loss)] // shown to one decimal
    let n = n as f64;
    match n {
        n if n < 1024.0 => format!("{n} B"),
        n if n < 1024.0 * 1024.0 => format!("{:.1} KB", n / 1024.0),
        n => format!("{:.1} MB", n / 1024.0 / 1024.0),
    }
}

fn seconds(ms: u64) -> String {
    #[allow(clippy::cast_precision_loss)] // shown to one decimal
    let s = ms as f64 / 1000.0;
    format!("{s:.1}s")
}

fn what(w: LogWhat) -> &'static str {
    match w {
        LogWhat::Reply { .. } => "Reply",
        LogWhat::ConnectionTest => "Connection test",
        LogWhat::Summary { .. } => "Summary",
    }
}

/// How it went: a tag.
fn state_tag(s: &LogSummary) -> impl IntoView + use<> {
    let (class, text) = match &s.state {
        LogState::Running => ("tag accent", "Running".to_owned()),
        LogState::Stopped => ("tag", "Stopped".to_owned()),
        LogState::Failed { .. } => {
            ("tag error", s.status.map_or_else(|| "Failed".to_owned(), |c| c.to_string()))
        }
        LogState::Done => ("tag ok", s.status.map_or_else(|| "Done".to_owned(), |c| c.to_string())),
    };
    view! { <span class=class>{text}</span> }
}

/// Its size each way, and how long it took.
fn facts(s: &LogSummary) -> String {
    let sizes = format!("↑ {} · ↓ {}", bytes(s.sent_bytes), bytes(s.received_bytes));
    match s.elapsed_ms {
        Some(ms) => format!("{sizes} · {}", seconds(ms)),
        None => sizes,
    }
}

const LOG_SORTS: &[Sort] = &[("new", "Newest"), ("old", "Oldest")];

#[component]
pub fn LogsPage() -> impl IntoView {
    let socket = expect_context::<Socket>();
    let logs = LocalResource::new(move || {
        socket.version(Resource::Logs);
        api::list_logs()
    });
    let error = RwSignal::new(None::<String>);
    let links = links();
    let listing = Listing::new("logs", LOG_SORTS, 100);
    let empty = move || logs.get().and_then(Result::ok).is_none_or(|l| l.is_empty());
    let clear = move |_| {
        spawn_local(async move {
            if let Err(e) = api::clear_logs().await {
                error.set(Some(e));
            }
        });
    };
    view! {
        <div class="stack narrow">
            <PageHeader>
                <h1>"Logs"</h1>
                <Actions slot>
                    <button class="secondary" disabled=empty on:click=clear>"Clear"</button>
                </Actions>
            </PageHeader>
            <p class="muted small">"The latest requests to providers, as sent, and their responses, as received. Kept until shima restarts."</p>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            {move || (!empty()).then(|| view! { <ListBar listing what="logs" /> })}
            <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {move || logs.get().map(|r| match r {
                    Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    Ok(list) if list.is_empty() => view! { <p class="muted center">"No requests yet."</p> }.into_any(),
                    Ok(mut list) => {
                        // Newest first, as they come.
                        if listing.sort() == "old" {
                            list.reverse();
                        }
                        listing.search(&mut list, |s| vec![s.connection.clone(), s.model.clone(), what(s.what).to_owned()]);
                        if list.is_empty() {
                            return no_match(listing).into_any();
                        }
                        let (list, total) = listing.page(list);
                        view! {
                        <ul class="list card flush logs">
                            {list.into_iter().map(|s| {
                                let started = s.started_at;
                                view! {
                                    <li>
                                        <a class="list-item" href=links.to(&format!("/logs/{}", s.id))>
                                            <ProviderLogo kind=s.provider />
                                            <span class="grow">
                                                <strong class="clamp">{format!("{} · {}", s.connection, s.model)}</strong>
                                                <span class="muted small" title=when(started)>
                                                    {what(s.what)}" · "{move || ago(started)}
                                                </span>
                                            </span>
                                            <span class="log-facts small muted">
                                                {state_tag(&s)}
                                                <span class="nowrap">{facts(&s)}</span>
                                            </span>
                                        </a>
                                    </li>
                                }
                            }).collect_view()}
                        </ul>
                        <Pager listing total />
                    }.into_any() }
                })}
            </Transition>
        </div>
    }
}

#[component]
pub fn LogPage() -> impl IntoView {
    let params = use_params_map();
    let id = Memo::new(move |_| params.read().get("id").and_then(|s| Uuid::parse_str(&s).ok()));
    move || match id.get() {
        Some(id) => {
            let entry = LocalResource::new(move || api::log(id));
            view! {
                <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                    {move || entry.get().map(|r| match r {
                        Ok(e) => view! { <LogView entry=e /> }.into_any(),
                        Err(e) => view! {
                            <div class="stack narrow">
                                <PageHeader back=Signal::derive(|| "/logs".to_owned())><h1>"Log"</h1></PageHeader>
                                <p class="error">{e}</p>
                            </div>
                        }.into_any(),
                    })}
                </Transition>
            }
            .into_any()
        }
        None => view! { <p class="muted center">"No such log."</p> }.into_any(),
    }
}

#[component]
fn LogView(entry: LogEntry) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let links = links();
    let id = entry.summary.id;
    let summary = RwSignal::new(entry.summary);
    let response = RwSignal::new(entry.response);
    // While it's answered, its response as it comes.
    let running = Memo::new(move |_| summary.with(|s| s.state == LogState::Running));
    Effect::new(move |first: Option<()>| {
        if !running.get() {
            return;
        }
        socket.version(Resource::Logs);
        if first.is_none() {
            return;
        }
        spawn_local(async move {
            if let Ok(r) = api::log_response(id).await {
                response.set(r.response);
                summary.set(r.summary);
            }
        });
    });

    let s = summary.get_untracked();
    let title = format!("{} · {}", s.connection, s.model);
    let started = s.started_at;
    let chat = match s.what {
        LogWhat::Reply { chat_id } | LogWhat::Summary { chat_id } => {
            Some(view! { <a href=move || links.chat(chat_id)>"the chat"</a>" · " })
        }
        LogWhat::ConnectionTest => None,
    };
    view! {
        <div class="stack narrow log">
            <PageHeader back=Signal::derive(|| "/logs".to_owned())>
                <h1 class="clamp">{title}</h1>
            </PageHeader>
            <p class="muted small log-where">
                {what(s.what)}" · "{chat}<span title=when(started)>{move || ago(started)}</span>" · "
                <span class="mono">{entry.url}</span>
            </p>
            <div class="row small log-facts">
                {move || summary.with(state_tag)}
                {move || summary.with(|s| s.streamed.map(|on| view! {
                    <span class="tag">{if on { "Streamed" } else { "In one piece" }}</span>
                }))}
                <span class="muted">{move || summary.with(facts)}</span>
            </div>
            {move || summary.with(|s| match &s.state {
                LogState::Failed { error } => Some(view! { <p class="error">{error.clone()}</p> }),
                _ => None,
            })}
            <Request json=entry.request />
            <Response response streamed=Signal::derive(move || summary.with(|s| s.streamed)) running />
        </div>
    }
}

/// The request: its messages, or as it was sent.
#[component]
fn Request(json: String) -> impl IntoView {
    let parsed: Option<Value> = serde_json::from_str(&json).ok();
    let parts = parsed.as_ref().and_then(messages);
    let as_json = RwSignal::new(parts.is_none() || stored(REQUEST_VIEW_KEY).as_deref() == Some("json"));
    let copy = StoredValue::new(json.clone());
    let highlighted = highlight(&json, "json");
    let settings = parsed.as_ref().map(settings).unwrap_or_default();
    let has_parts = parts.is_some();
    view! {
        <section class="card stack">
            <div class="row">
                <h2 class="grow">"Request"</h2>
                {has_parts.then(|| view! {
                    <div class="segmented" role="group" aria-label="Request shown as">
                        {[(false, "Messages"), (true, "JSON")].map(|(on, text)| view! {
                            <button type="button" class="small" aria-pressed=move || (as_json.get() == on).to_string()
                                on:click=move |_| {
                                    as_json.set(on);
                                    store(REQUEST_VIEW_KEY, if on { "json" } else { "messages" });
                                }>{text}</button>
                        })}
                    </div>
                })}
                <button class="secondary small" on:click=move |_| { copy.with_value(|t| copy_text(t)); }>"Copy"</button>
            </div>
            <pre class="log-text" style:display=move || if as_json.get() { "" } else { "none" }>
                <code inner_html=highlighted />
            </pre>
            {parts.map(|parts| view! {
                <div class="stack tight" style:display=move || if as_json.get() { "none" } else { "" }>
                    {(!settings.is_empty()).then(|| view! {
                        <dl class="log-settings small">
                            {settings.into_iter().map(|(k, v)| view! { <dt class="muted">{k}</dt><dd class="mono">{v}</dd> }).collect_view()}
                        </dl>
                    })}
                    <div class="parts">
                        {parts.into_iter().map(|(role, text)| {
                            let tag = match role.as_str() {
                                "system" | "developer" => "role-system",
                                "user" => "role-user",
                                _ => "role-assistant",
                            };
                            view! {
                                <div class="part">
                                    <div class="row small"><span class=format!("tag {tag}")>{role}</span></div>
                                    <pre class="part-text">{text}</pre>
                                </div>
                            }
                        }).collect_view()}
                    </div>
                </div>
            })}
        </section>
    }
}

/// The response as it came: a stream's events, or its one piece (JSON
/// shown laid out).
#[component]
fn Response(
    response: RwSignal<String>,
    streamed: Signal<Option<bool>>,
    running: Memo<bool>,
) -> impl IntoView {
    let pre = NodeRef::<html::Pre>::new();
    // Kept at the bottom as it grows, unless scrolled up.
    let follow = StoredValue::new(true);
    Effect::new(move |_| {
        response.track();
        let Some(el) = pre.get() else { return };
        if follow.get_value() {
            el.set_scroll_top(el.scroll_height());
        }
    });
    let on_scroll = move |_| {
        if let Some(el) = pre.get() {
            follow.set_value(el.scroll_height() - el.scroll_top() - el.client_height() < 40);
        }
    };
    let events = move || {
        response.with(|r| r.split("\n\n").filter(|e| e.lines().any(|l| l.starts_with("data:"))).count())
    };
    let is_stream = Memo::new(move |_| streamed.get() == Some(true));
    let empty = Memo::new(move |_| response.with(String::is_empty));
    let shown = move || {
        if is_stream.get() {
            // The same box throughout, its text growing.
            return view! { <pre class="log-text" node_ref=pre on:scroll=on_scroll>{move || response.get()}</pre> }
                .into_any();
        }
        // One piece, or an error's body: JSON laid out.
        response.with(|r| {
            match serde_json::from_str::<Value>(r).ok().and_then(|v| serde_json::to_string_pretty(&v).ok()) {
                Some(json) => {
                    view! { <pre class="log-text"><code inner_html=highlight(&json, "json") /></pre> }
                        .into_any()
                }
                None => view! { <pre class="log-text">{r.clone()}</pre> }.into_any(),
            }
        })
    };
    view! {
        <section class="card stack">
            <div class="row">
                <h2 class="grow">"Response"</h2>
                {move || is_stream.get().then(|| view! {
                    <span class="muted small">{move || format!("{} events", events())}</span>
                })}
                <button class="secondary small" disabled=empty
                    on:click=move |_| { response.with_untracked(|r| copy_text(r)); }>"Copy"</button>
            </div>
            {move || if empty.get() {
                view! { <p class="muted">{if running.get() { "Waiting for it…" } else { "Nothing came back." }}</p> }.into_any()
            } else {
                shown()
            }}
        </section>
    }
}

/// A part's text: a string, or the text of each piece of a list of them.
fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(Value::as_str).or_else(|| p.as_str()))
            .collect::<Vec<_>>()
            .join("\n\n"),
        Value::Object(o) => o.get("parts").map(text_of).unwrap_or_default(),
        _ => String::new(),
    }
}

/// The request's messages, as (role, text), in any of the three wire
/// formats: OpenAI's (`messages`), Anthropic's (`system` and `messages`) or
/// Gemini's (`systemInstruction` and `contents`).
fn messages(body: &Value) -> Option<Vec<(String, String)>> {
    let mut out = Vec::new();
    for system in [body.get("system"), body.get("systemInstruction")].into_iter().flatten() {
        out.push(("system".to_owned(), text_of(system)));
    }
    let list = body.get("messages").or_else(|| body.get("contents"))?.as_array()?;
    for m in list {
        let role = m.get("role").and_then(Value::as_str).unwrap_or("user");
        let role = if role == "model" { "assistant" } else { role };
        let content = m.get("content").or_else(|| m.get("parts")).map(text_of).unwrap_or_default();
        out.push((role.to_owned(), content));
    }
    Some(out)
}

/// Everything else the request set, compact.
fn settings(body: &Value) -> Vec<(String, String)> {
    const MESSAGES: [&str; 4] = ["messages", "system", "contents", "systemInstruction"];
    body.as_object()
        .map(|o| {
            o.iter()
                .filter(|(k, _)| !MESSAGES.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_owned)))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn messages_in_each_wire_format() {
        let pair = |r: &str, t: &str| (r.to_owned(), t.to_owned());
        let openai = json!({"model": "m", "messages": [{"role": "system", "content": "Be kind."},
            {"role": "user", "content": [{"type": "text", "text": "Hi"}]}], "stream": true});
        assert_eq!(messages(&openai).unwrap(), [pair("system", "Be kind."), pair("user", "Hi")]);
        assert_eq!(settings(&openai), [pair("model", "m"), pair("stream", "true")]);
        let anthropic = json!({"system": [{"type": "text", "text": "Be kind."}],
            "messages": [{"role": "assistant", "content": "Hello"}]});
        assert_eq!(messages(&anthropic).unwrap(), [pair("system", "Be kind."), pair("assistant", "Hello")]);
        let gemini = json!({"systemInstruction": {"parts": [{"text": "Be kind."}]},
            "contents": [{"role": "model", "parts": [{"text": "Hel"}, {"text": "lo"}]}],
            "generationConfig": {"temperature": 1}});
        assert_eq!(messages(&gemini).unwrap(), [pair("system", "Be kind."), pair("assistant", "Hel\n\nlo")]);
        assert_eq!(settings(&gemini), [pair("generationConfig", r#"{"temperature":1}"#)]);
        assert!(messages(&json!({"prompt": "x"})).is_none());
        assert_eq!(bytes(2048), "2.0 KB");
    }
}
