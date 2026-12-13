//! Settings page for AI provider connections.

use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::connections::{
    AuthHeader, ConnectionInfo, ConnectionInput, CredentialUpdate, HeaderPair, ModelInfo, ProbeModels,
    ProviderKind, TestResult,
};

use crate::api;
use crate::ui::{Actions, ComboOption, Combobox, FieldLabel, Ic, Icon, PageHeader};

#[derive(Debug, Clone, PartialEq)]
enum Editing {
    None,
    New,
    Existing(ConnectionInfo),
}

#[component]
pub fn ConnectionsPage() -> impl IntoView {
    let list = LocalResource::new(api::list_connections);
    let editing = RwSignal::new(Editing::None);
    let reload = Callback::new(move |()| {
        editing.set(Editing::None);
        list.refetch();
    });
    let cancel = Callback::new(move |()| editing.set(Editing::None));

    view! {
        <div class="stack narrow">
        <PageHeader back="/settings">
            <h1>"AI connections"</h1>
            <Actions slot>
                <button
                    on:click=move |_| editing.set(Editing::New)
                    disabled=move || editing.get() != Editing::None
                >
                    "Add connection"
                </button>
            </Actions>
        </PageHeader>
        <p class="muted small">
            "API keys are stored on the shima server and never sent back to the browser. "
            "To use a reverse proxy, set its URL as the base URL and its password as the key."
        </p>
        {move || match editing.get() {
            Editing::New => view! { <ConnectionForm existing=None on_saved=reload on_cancel=cancel /> }.into_any(),
            Editing::Existing(c) => {
                view! { <ConnectionForm existing=Some(c) on_saved=reload on_cancel=cancel /> }.into_any()
            }
            Editing::None => ().into_any(),
        }}
        <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
            {move || {
                list.get()
                    .map(|result| match result {
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                        Ok(items) if items.is_empty() => {
                            view! {
                                <p class="muted center">"No connections yet. Add one to start chatting."</p>
                            }
                                .into_any()
                        }
                        Ok(items) => {
                            items
                                .into_iter()
                                .map(|c| {
                                    let on_edit = Callback::new(move |c: ConnectionInfo| {
                                        editing.set(Editing::Existing(c))
                                    });
                                    view! { <ConnectionCard connection=c on_edit on_deleted=reload /> }
                                })
                                .collect_view()
                                .into_any()
                        }
                    })
            }}
        </Transition>
        </div>
    }
}

fn describe_test(result: &TestResult) -> String {
    let mut parts = vec![format!("{:.1}s", result.elapsed_ms as f64 / 1000.0)];
    if let Some(reason) = &result.finish_reason {
        parts.push(format!("stop: {reason}"));
    }
    if let (Some(i), Some(o)) = (result.usage.input_tokens, result.usage.output_tokens) {
        parts.push(format!("{i} in / {o} out tokens"));
    }
    parts.join(" · ")
}

#[component]
fn ConnectionCard(
    connection: ConnectionInfo,
    on_edit: Callback<ConnectionInfo>,
    on_deleted: Callback<()>,
) -> impl IntoView {
    let test = RwSignal::new(None::<Result<TestResult, String>>);
    let testing = RwSignal::new(false);
    let id = connection.id;
    let url = connection
        .base_url
        .clone()
        .unwrap_or_else(|| connection.provider.default_base_url().unwrap_or_default().to_owned());
    let key_status = if connection.has_credential {
        "key saved"
    } else if connection.provider.credential_optional() {
        "no key"
    } else {
        "no key set"
    };
    let missing_key = !connection.has_credential && !connection.provider.credential_optional();
    let edit_copy = connection.clone();

    let run_test = move |_| {
        testing.set(true);
        test.set(None);
        spawn_local(async move {
            let result = api::test_connection(id).await;
            testing.set(false);
            test.set(Some(result));
        });
    };
    let delete = move |_| {
        let sure =
            window().confirm_with_message("Delete this connection and its saved key?").unwrap_or(false);
        if sure {
            spawn_local(async move {
                match api::delete_connection(id).await {
                    Ok(()) => on_deleted.run(()),
                    Err(e) => test.set(Some(Err(e))),
                }
            });
        }
    };

    view! {
        <article class="card">
            <div class="row">
                <strong class="grow">{connection.name.clone()}</strong>
                <span class="tag">{connection.provider.label()}</span>
            </div>
            <p class="muted small mono">
                {if connection.model.is_empty() { "(no model chosen)".to_owned() } else { connection.model.clone() }}
                " · " {url} " · "
                <span class:error=missing_key>{key_status}</span>
            </p>
            <div class="row">
                <button on:click=run_test disabled=testing>
                    {move || if testing.get() { "Testing…" } else { "Test" }}
                </button>
                <button class="secondary" on:click=move |_| on_edit.run(edit_copy.clone())>"Edit"</button>
                <button class="secondary danger" on:click=delete>"Delete"</button>
            </div>
            {move || {
                test.get()
                    .map(|result| match result {
                        Ok(r) => {
                            view! {
                                <div class="result">
                                    <p class="ok small">"Connected · " {describe_test(&r)}</p>
                                    <p class="reply">
                                        {if r.reply.is_empty() { "(empty reply)".to_owned() } else { r.reply.clone() }}
                                    </p>
                                </div>
                            }
                                .into_any()
                        }
                        Err(e) => view! { <p class="error small">{e}</p> }.into_any(),
                    })
            }}
        </article>
    }
}

const AUTH_CHOICES: [(&str, &str); 4] = [
    ("default", "Provider default"),
    ("bearer", "Authorization: Bearer"),
    ("header", "Custom header"),
    ("none", "Don't send"),
];

fn auth_choice(auth: &AuthHeader) -> (&'static str, String) {
    match auth {
        AuthHeader::ProviderDefault => ("default", String::new()),
        AuthHeader::Bearer => ("bearer", String::new()),
        AuthHeader::Header { name } => ("header", name.clone()),
        AuthHeader::None => ("none", String::new()),
    }
}

fn headers_to_text(headers: &[HeaderPair]) -> String {
    headers.iter().map(|h| format!("{}: {}", h.name, h.value)).collect::<Vec<_>>().join("\n")
}

fn text_to_headers(text: &str) -> Vec<HeaderPair> {
    text.lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(n, v)| HeaderPair { name: n.trim().to_owned(), value: v.trim().to_owned() })
        .collect()
}

fn provider_index(p: ProviderKind) -> usize {
    ProviderKind::ALL.iter().position(|x| *x == p).unwrap_or(0)
}

#[component]
fn ConnectionForm(
    existing: Option<ConnectionInfo>,
    on_saved: Callback<()>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let existing_id = existing.as_ref().map(|c| c.id);
    let has_saved_key = existing.as_ref().is_some_and(|c| c.has_credential);
    let initial = existing.unwrap_or(ConnectionInfo {
        id: Default::default(),
        name: String::new(),
        provider: ProviderKind::OpenAi,
        model: String::new(),
        base_url: None,
        auth_header: AuthHeader::ProviderDefault,
        extra_headers: Vec::new(),
        api_version: None,
        has_credential: false,
    });
    let (auth_kind_init, auth_name_init) = auth_choice(&initial.auth_header);

    let name = RwSignal::new(initial.name);
    let provider = RwSignal::new(initial.provider);
    let model = RwSignal::new(initial.model);
    let base_url = RwSignal::new(initial.base_url.unwrap_or_default());
    let credential = RwSignal::new(String::new());
    let clear_credential = RwSignal::new(false);
    let auth_kind = RwSignal::new(auth_kind_init.to_owned());
    let auth_name = RwSignal::new(auth_name_init);
    let extra_headers = RwSignal::new(headers_to_text(&initial.extra_headers));
    let api_version = RwSignal::new(initial.api_version.unwrap_or_default());

    let models = RwSignal::new(Vec::<ModelInfo>::new());
    let models_status = RwSignal::new(None::<Result<String, String>>);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    let input = move || ConnectionInput {
        name: name.get_untracked(),
        provider: provider.get_untracked(),
        model: model.get_untracked(),
        base_url: Some(base_url.get_untracked()),
        auth_header: match auth_kind.get_untracked().as_str() {
            "bearer" => AuthHeader::Bearer,
            "header" => AuthHeader::Header { name: auth_name.get_untracked() },
            "none" => AuthHeader::None,
            _ => AuthHeader::ProviderDefault,
        },
        extra_headers: text_to_headers(&extra_headers.get_untracked()),
        api_version: Some(api_version.get_untracked()),
        credential: {
            let key = credential.get_untracked();
            if !key.trim().is_empty() {
                CredentialUpdate::Set { value: key }
            } else if clear_credential.get_untracked() {
                CredentialUpdate::Clear
            } else {
                CredentialUpdate::Keep
            }
        },
    };

    let fetched = RwSignal::new(false);
    let fetch_models = move || {
        fetched.set(true);
        models_status.set(Some(Ok("Fetching the model list…".into())));
        let probe = ProbeModels { connection_id: existing_id, input: input() };
        spawn_local(async move {
            match api::probe_models(&probe).await {
                Ok(list) => {
                    models.set(list);
                    models_status.set(None);
                }
                Err(e) => models_status.set(Some(Err(e))),
            }
        });
    };

    let save = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let input = input();
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let result = match existing_id {
                Some(id) => api::update_connection(id, &input).await,
                None => api::create_connection(&input).await,
            };
            busy.set(false);
            match result {
                Ok(_) => on_saved.run(()),
                Err(e) => error.set(Some(e)),
            }
        });
    };

    let key_label = move || {
        if base_url.get().trim().is_empty() { "API key" } else { "API key or proxy password" }
    };
    let key_placeholder = move || {
        if has_saved_key && !clear_credential.get() {
            "Saved. Leave empty to keep it."
        } else if provider.get().credential_optional() {
            "Optional for most local servers"
        } else {
            ""
        }
    };
    let url_placeholder = move || match provider.get().default_base_url() {
        Some(url) => url.to_owned(),
        None => "http://127.0.0.1:5000/v1".to_owned(),
    };

    view! {
        <form class="card" on:submit=save>
            <h2>{if existing_id.is_some() { "Edit connection" } else { "New connection" }}</h2>
            <label>
                "Provider"
                <select on:change=move |ev| {
                    let i: usize = event_target_value(&ev).parse().unwrap_or(0);
                    provider.set(ProviderKind::ALL[i.min(ProviderKind::ALL.len() - 1)]);
                    models.set(Vec::new());
                    models_status.set(None);
                    fetched.set(false);
                }>
                    {ProviderKind::ALL
                        .iter()
                        .map(|p| {
                            let p = *p;
                            view! {
                                <option value=provider_index(p).to_string() selected=move || provider.get() == p>
                                    {p.label()}
                                </option>
                            }
                        })
                        .collect_view()}
                </select>
            </label>
            <label>
                "Name"
                <input bind:value=name placeholder="e.g. Claude, Local llama, My proxy" required />
            </label>
            <label>
                "Base URL"
                <input bind:value=base_url placeholder=url_placeholder inputmode="url" autocapitalize="none" spellcheck="false" />
                <span class="hint">
                    {move || {
                        if provider.get().default_base_url().is_some() {
                            "Leave empty for the provider's own API. Set it to go through a reverse proxy."
                        } else {
                            "Required: your server's OpenAI-compatible URL, usually ending in /v1."
                        }
                    }}
                </span>
            </label>
            <label>
                {key_label}
                <input type="password" bind:value=credential placeholder=key_placeholder autocomplete="off" />
            </label>
            {has_saved_key
                .then(|| {
                    view! {
                        <label class="inline">
                            <input type="checkbox" bind:checked=clear_credential />
                            "Remove the saved key"
                        </label>
                    }
                })}
            <div class="stack tight">
                <FieldLabel text="Model" info="The model replies are written by. Pick one from the list (it's fetched from the provider when you open it) or type any model name: whatever you type is sent as is.\n\nSome servers (local ones, proxies) don't list models; type the name then." />
                <div class="row tight">
                    <Combobox
                        value=model
                        options=Signal::derive(move || models.get().into_iter().map(|m| ComboOption { value: m.id, label: m.name }).collect::<Vec<_>>())
                        on_open=Callback::new(move |()| if !fetched.get_untracked() { fetch_models() })
                        empty=Signal::derive(move || {
                            if models.with(Vec::is_empty) && fetched.get() {
                                "No models listed; your text is used as is.".to_owned()
                            } else {
                                "No matches; your text is used as is.".to_owned()
                            }
                        })
                        placeholder="e.g. gpt-4o, claude-sonnet-5-5"
                    />
                    <button type="button" class="icon" title="Fetch the model list again" on:click=move |_| fetch_models()>
                        <Icon icon=Ic::Refresh />
                    </button>
                </div>
                {move || {
                    models_status
                        .get()
                        .map(|s| match s {
                            Ok(msg) => view! { <span class="hint">{msg}</span> }.into_any(),
                            Err(e) => view! { <span class="error small">{e}</span> }.into_any(),
                        })
                }}
            </div>
            <details>
                <summary>"Advanced"</summary>
                <div class="stack">
                    <label>
                        "Send the key as"
                        <select on:change=move |ev| auth_kind.set(event_target_value(&ev))>
                            {AUTH_CHOICES
                                .iter()
                                .map(|(value, label)| {
                                    let value = *value;
                                    view! {
                                        <option value=value selected=move || auth_kind.get() == value>{*label}</option>
                                    }
                                })
                                .collect_view()}
                        </select>
                    </label>
                    {move || {
                        (auth_kind.get() == "header")
                            .then(|| {
                                view! {
                                    <label>
                                        "Header name"
                                        <input bind:value=auth_name placeholder="e.g. X-Api-Key" class="mono" />
                                    </label>
                                }
                            })
                    }}
                    <label>
                        "Extra headers"
                        <textarea bind:value=extra_headers rows="3" class="mono" placeholder="Header-Name: value"></textarea>
                        <span class="hint">"One per line. Sent with every request."</span>
                    </label>
                    {move || {
                        (provider.get() == ProviderKind::Anthropic)
                            .then(|| {
                                view! {
                                    <label>
                                        "API version"
                                        <input bind:value=api_version placeholder="2026-10-21" class="mono" />
                                        <span class="hint">
                                            "The current version no longer accepts temperature, top P or top K, so shima "
                                            "doesn't send them. Use 2023-06-01 to send them to older Claude models."
                                        </span>
                                    </label>
                                }
                            })
                    }}
                </div>
            </details>
            <div class="row">
                <button type="submit" disabled=busy>{move || if busy.get() { "Saving…" } else { "Save" }}</button>
                <button type="button" class="secondary" on:click=move |_| on_cancel.run(())>"Cancel"</button>
            </div>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
        </form>
    }
}
