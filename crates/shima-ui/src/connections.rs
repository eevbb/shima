//! AI provider connections, and the keyring they take their keys from.

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_params_map;
use shima_protocol::connections::{
    AuthHeader, ConnectionInfo, ConnectionInput, HeaderPair, KeyInfo, KeyInput, ModelInfo, ProbeModels,
    ProviderKind, TestResult,
};
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::dialog::{Yes, confirm};
use crate::list::{BY_USE, ListBar, Listing, Pager, no_match};
use crate::panel::links;
use crate::recent::recent;
use crate::socket::Socket;
use crate::ui::{
    Actions, Choose, ComboOption, Combobox, Field, FieldLabel, Ic, Icon, Lead, PageHeader, Pick, SecretInput,
};

#[component]
pub fn ConnectionsPage() -> impl IntoView {
    let links = links();
    let list = LocalResource::new(api::list_connections);
    let key_list = LocalResource::new(api::list_keys);
    let keys = Memo::new(move |_| key_list.get().and_then(Result::ok).unwrap_or_default());
    let reload = Callback::new(move |()| list.refetch());
    // The default connection (in Settings), which chats use.
    let socket = expect_context::<Socket>();
    let settings = LocalResource::new(move || {
        socket.version(Resource::Settings);
        api::settings()
    });
    let default = Memo::new(move |_| settings.get().and_then(Result::ok).and_then(|s| s.connection_id));
    let recent = recent();
    let listing = Listing::new("connections", BY_USE, 100);

    view! {
        <div class="stack narrow">
        <PageHeader>
            <h1>"Connections"</h1>
            <Actions slot>
                <a class="button secondary" href=links.to("/keys")>"Manage keys"</a>
                <a class="button" href=links.to("/connections/new")>"Add connection"</a>
            </Actions>
        </PageHeader>
        <p class="muted small">
            "To use a reverse proxy, set its URL as the base URL and its password as the key."
        </p>
        {move || list.get().and_then(Result::ok).is_some_and(|l| !l.is_empty()).then(|| view! { <ListBar listing what="connections" /> })}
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
                        Ok(mut items) => {
                            recent.sort(&mut items, Used::Connection, |c| c.id, default.get());
                            if listing.sort() == "name" {
                                items.sort_by_cached_key(|c| c.name.to_lowercase());
                            }
                            listing.search(&mut items, |c| {
                                vec![c.name.clone(), c.model.clone(), c.provider.label().to_owned(), c.base_url.clone().unwrap_or_default()]
                            });
                            if items.is_empty() {
                                return no_match(listing).into_any();
                            }
                            let (items, total) = listing.page(items);
                            view! {
                                {items
                                    .into_iter()
                                    .map(|c| {
                                        let id = c.id;
                                        let is_default = Signal::derive(move || default.get() == Some(id));
                                        view! { <ConnectionCard connection=c keys is_default on_deleted=reload /> }
                                    })
                                    .collect_view()}
                                <Pager listing total />
                            }
                                .into_any()
                        }
                    })
            }}
        </Transition>
        </div>
    }
}

/// A connection's own page: `/connections/new`, or `/connections/<id>` to
/// change one.
#[component]
pub fn ConnectionPage() -> impl IntoView {
    let links = links();
    let params = use_params_map();
    // `None` for a new one; `Some(None)` when the address names none.
    let id = Memo::new(move |_| params.read().get("id").map(|s| Uuid::parse_str(&s).ok()));
    let key_list = LocalResource::new(api::list_keys);
    let keys = Memo::new(move |_| key_list.get().and_then(Result::ok).unwrap_or_default());
    let reload_keys = Callback::new(move |()| key_list.refetch());
    let done = Callback::new(move |()| links.back("/connections"));
    let form = move |existing: Option<ConnectionInfo>| {
        let editing = existing.is_some();
        view! {
            <PageHeader back="/connections">
                <h1>{if editing { "Edit connection" } else { "New connection" }}</h1>
            </PageHeader>
            <ConnectionForm existing keys reload_keys on_saved=done on_cancel=done />
        }
    };
    view! {
        <div class="stack narrow">
            {move || match id.get() {
                None => form(None).into_any(),
                Some(None) => view! { <p class="muted center">"No such connection."</p> }.into_any(),
                Some(Some(id)) => {
                    let list = LocalResource::new(api::list_connections);
                    view! {
                        <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                            {move || list.get().map(|r| match r.map(|l| l.into_iter().find(|c| c.id == id)) {
                                Ok(Some(c)) => form(Some(c)).into_any(),
                                Ok(None) => view! { <p class="muted center">"No such connection."</p> }.into_any(),
                                Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                            })}
                        </Transition>
                    }
                    .into_any()
                }
            }}
        </div>
    }
}

/// The keyring's own page.
#[component]
pub fn KeysPage() -> impl IntoView {
    let key_list = LocalResource::new(api::list_keys);
    let connections = LocalResource::new(api::list_connections);
    let keys = Memo::new(move |_| key_list.get().and_then(Result::ok).unwrap_or_default());
    let reload = Callback::new(move |()| {
        key_list.refetch();
        connections.refetch();
    });
    let adding = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let listing = Listing::new("keys", BY_USE, 100);
    let add = Callback::new(move |input: KeyInput| {
        spawn_local(async move {
            match api::add_key(&input).await {
                Ok(_) => {
                    adding.set(false);
                    error.set(None);
                    reload.run(());
                }
                Err(e) => error.set(Some(e)),
            }
        });
    });
    view! {
        <div class="stack narrow">
            <PageHeader>
                <h1>"Keys"</h1>
                <Actions slot>
                    <button on:click=move |_| adding.set(true) disabled=adding>"New key"</button>
                </Actions>
            </PageHeader>
            <p class="muted small">
                "API keys and proxy passwords. Kept on the server and never sent back to the browser."
            </p>
            {move || adding.get().then(|| view! {
                <section class="card">
                    <KeyEditor save=add on_cancel=Callback::new(move |()| adding.set(false)) />
                </section>
            })}
            {move || error.get().map(|e| view! { <p class="error small">{e}</p> })}
            {move || keys.with(|k| !k.is_empty()).then(|| view! { <ListBar listing what="keys" /> })}
            <Keyring
                listing
                keys
                connections=Signal::derive(move || connections.get().and_then(Result::ok).unwrap_or_default())
                on_change=reload
            />
        </div>
    }
}

/// The keys connections use, to rename, replace or delete.
#[component]
fn Keyring(
    listing: Listing,
    keys: Memo<Vec<KeyInfo>>,
    connections: Signal<Vec<ConnectionInfo>>,
    on_change: Callback<()>,
) -> impl IntoView {
    let editing = RwSignal::new(None::<Uuid>);
    let error = RwSignal::new(None::<String>);
    let recent = recent();
    let names = move |ids: &[Uuid]| {
        connections.with(|list| {
            ids.iter()
                .filter_map(|id| list.iter().find(|c| c.id == *id).map(|c| c.name.clone()))
                .collect::<Vec<_>>()
                .join(", ")
        })
    };
    let row = move |key: KeyInfo| {
        let id = key.id;
        let used = key.used_by.clone();
        let delete = move |_| {
            let question = if used.is_empty() {
                "Delete this key from the keyring?".to_owned()
            } else {
                format!("Delete this key? {} will be left without one.", names(&used))
            };
            confirm(question, Yes::Danger("Delete"), move || {
                spawn_local(async move {
                    match api::delete_key(id).await {
                        Ok(()) => on_change.run(()),
                        Err(e) => error.set(Some(e)),
                    }
                });
            });
        };
        let used_text = if key.used_by.is_empty() {
            "unused".to_owned()
        } else {
            format!("used by {}", names(&key.used_by))
        };
        let name = key.name.clone();
        view! {
            <li class="key-row">
                <Icon icon=Ic::Key />
                <span class="grow clamp">
                    <strong>{key.name.clone()}</strong>
                    <span class="muted small mono">{format!(" {}", key.hint)}</span>
                    <span class="muted small">{format!(" · {used_text}")}</span>
                </span>
                <button class="icon" title="Rename or replace" on:click=move |_| editing.set(Some(id))>
                    <Icon icon=Ic::Edit />
                </button>
                <button class="icon" title="Delete" on:click=delete><Icon icon=Ic::Trash /></button>
            </li>
            {move || (editing.get() == Some(id)).then(|| {
                let name = name.clone();
                view! {
                    <KeyEditor
                        name
                        replacing=true
                        on_cancel=Callback::new(move |()| editing.set(None))
                        save=Callback::new(move |input: KeyInput| {
                            spawn_local(async move {
                                match api::update_key(id, &input).await {
                                    Ok(_) => { editing.set(None); on_change.run(()); }
                                    Err(e) => error.set(Some(e)),
                                }
                            });
                        })
                    />
                }
            })}
        }
    };
    view! {
        <section class="card stack">
            {move || {
                let mut list = keys.get();
                if list.is_empty() {
                    return view! { <p class="muted small">"No keys yet."</p> }.into_any();
                }
                recent.sort(&mut list, Used::Key, |k| k.id, None);
                if listing.sort() == "name" {
                    list.sort_by_cached_key(|k| k.name.to_lowercase());
                }
                listing.search(&mut list, |k| vec![k.name.clone(), names(&k.used_by)]);
                if list.is_empty() {
                    return no_match(listing).into_any();
                }
                let (list, total) = listing.page(list);
                view! {
                    <ul class="key-list">{list.into_iter().map(row).collect_view()}</ul>
                    <Pager listing total />
                }
                    .into_any()
            }}
            {move || error.get().map(|e| view! { <p class="error small">{e}</p> })}
        </section>
    }
}

/// A name and a secret, for a new key or to change one.
#[component]
fn KeyEditor(
    #[prop(optional)] name: String,
    /// Changing a saved key: the secret may stay empty to keep it.
    #[prop(optional)]
    replacing: bool,
    save: Callback<KeyInput>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let name = RwSignal::new(name);
    let value = RwSignal::new(String::new());
    let submit = move || {
        let value = value.get_untracked();
        save.run(KeyInput { name: name.get_untracked(), value: (!value.trim().is_empty()).then_some(value) });
    };
    view! {
        <div class="new-key stack tight">
            <div class="fields two">
                <Field label="Key name">
                    <input bind:value=name placeholder="e.g. OpenRouter, Work proxy" />
                </Field>
                <Field label=if replacing { "New key" } else { "Key" } group=true>
                    <SecretInput
                        value
                        label=if replacing { "New key" } else { "Key" }
                        placeholder=if replacing { "Leave empty to keep it".to_owned() } else { "Paste the key".to_owned() }
                    />
                </Field>
            </div>
            <div class="row">
                <button type="button" class="small" on:click=move |_| submit()>
                    {if replacing { "Save key" } else { "Add to keyring" }}
                </button>
                <button type="button" class="secondary small" on:click=move |_| on_cancel.run(())>"Cancel"</button>
            </div>
        </div>
    }
}

/// What a test brought back: the reply, or what went wrong.
fn test_outcome(result: Result<TestResult, String>) -> AnyView {
    match result {
        Ok(r) => view! {
            <div class="result">
                <p class="ok small">"Connected · " {describe_test(&r)}</p>
                <p class="reply">{if r.reply.is_empty() { "(empty reply)".to_owned() } else { r.reply.clone() }}</p>
            </div>
        }
        .into_any(),
        Err(e) => view! { <p class="error small">{e}</p> }.into_any(),
    }
}

fn describe_test(result: &TestResult) -> String {
    let mut parts = vec![format!("{:.1}s", crate::util::ms_to_js(result.elapsed_ms) / 1000.0)];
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
    keys: Memo<Vec<KeyInfo>>,
    /// Whether it's the one chats use.
    is_default: Signal<bool>,
    on_deleted: Callback<()>,
) -> impl IntoView {
    let links = links();
    let test = RwSignal::new(None::<Result<TestResult, String>>);
    let testing = RwSignal::new(false);
    let id = connection.id;
    let url = connection
        .base_url
        .clone()
        .unwrap_or_else(|| connection.provider.default_base_url().unwrap_or_default().to_owned());
    let key_id = connection.key_id;
    let optional = connection.provider.credential_optional();
    let key_status =
        move || match keys.with(|k| k.iter().find(|k| Some(k.id) == key_id).map(|k| k.name.clone())) {
            Some(name) => format!("key: {name}"),
            None if optional => "no key".to_owned(),
            None => "no key set".to_owned(),
        };
    let missing_key = key_id.is_none() && !optional;

    let run_test = move |_| {
        testing.set(true);
        test.set(None);
        spawn_local(async move {
            let result = api::test_connection(id).await;
            testing.set(false);
            test.set(Some(result));
        });
    };
    let make_default = move |_| {
        spawn_local(async move {
            if let Err(e) = api::update_settings(|s| s.connection_id = Some(id)).await {
                test.set(Some(Err(e)));
            }
        });
    };
    let delete = move |_| {
        confirm("Delete this connection? Its key stays in the keyring.", Yes::Danger("Delete"), move || {
            spawn_local(async move {
                match api::delete_connection(id).await {
                    Ok(()) => on_deleted.run(()),
                    Err(e) => test.set(Some(Err(e))),
                }
            });
        });
    };

    view! {
        <article class="card">
            <div class="row">
                <strong class="grow">{connection.name.clone()}</strong>
                {move || is_default.get().then(|| view! { <span class="tag accent">"default"</span> })}
                <span class="tag">{connection.provider.label()}</span>
            </div>
            <p class="muted small mono">
                {if connection.model.is_empty() { "(no model chosen)".to_owned() } else { connection.model.clone() }}
                " · " {url} " · "
                <span class:error=missing_key>{key_status}</span>
            </p>
            <div class="row wrap">
                <button on:click=run_test disabled=testing>
                    {move || if testing.get() { "Testing…" } else { "Test" }}
                </button>
                <a class="button secondary" href=links.to(&format!("/connections/{id}"))>"Edit"</a>
                {move || (!is_default.get()).then(|| view! {
                    <button class="secondary" on:click=make_default>"Make default"</button>
                })}
                <button class="secondary danger" on:click=delete>"Delete"</button>
            </div>
            {move || test.get().map(test_outcome)}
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
    keys: Memo<Vec<KeyInfo>>,
    reload_keys: Callback<()>,
    on_saved: Callback<()>,
    on_cancel: Callback<()>,
) -> impl IntoView {
    let links = links();
    let existing_id = existing.as_ref().map(|c| c.id);
    let initial = existing.unwrap_or(ConnectionInfo {
        id: Uuid::default(),
        name: String::new(),
        provider: ProviderKind::OpenAi,
        model: String::new(),
        base_url: None,
        auth_header: AuthHeader::ProviderDefault,
        extra_headers: Vec::new(),
        api_version: None,
        key_id: None,
    });
    let (auth_kind_init, auth_name_init) = auth_choice(&initial.auth_header);

    let name = RwSignal::new(initial.name);
    let provider = RwSignal::new(initial.provider);
    let model = RwSignal::new(initial.model);
    let base_url = RwSignal::new(initial.base_url.unwrap_or_default());
    let key_id = RwSignal::new(initial.key_id);
    let adding_key = RwSignal::new(false);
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
        key_id: key_id.get_untracked(),
    };

    // Leaving for the keys page loses what isn't saved here: ask first.
    let unchanged = StoredValue::new(input());
    let leave = move |ev: leptos::ev::MouseEvent| {
        if unchanged.with_value(|u| *u != input()) {
            ev.prevent_default();
            confirm("Leave without saving this connection?", Yes::Plain("Leave"), move || links.go("/keys"));
        }
    };

    let fetched = RwSignal::new(false);
    // The server keeps each provider's list once fetched; `refresh` asks
    // the provider again.
    let fetch_models = move |refresh: bool| {
        fetched.set(true);
        models_status.set(Some(Ok("Fetching the model list…".into())));
        let probe = ProbeModels { input: input(), refresh };
        spawn_local(async move {
            // The editor may have closed meanwhile.
            match api::probe_models(&probe).await {
                Ok(list) => {
                    let _ = models.try_set(list);
                    let _ = models_status.try_set(None);
                }
                Err(e) => {
                    let _ = models_status.try_set(Some(Err(e)));
                }
            }
        });
    };

    let test = RwSignal::new(None::<Result<TestResult, String>>);
    let testing = RwSignal::new(false);
    let run_test = move |_| {
        let input = input();
        testing.set(true);
        test.set(None);
        spawn_local(async move {
            let result = api::test_unsaved_connection(&input).await;
            let _ = testing.try_set(false);
            let _ = test.try_set(Some(result));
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

    let recent = recent();
    let key_items = Signal::derive(move || {
        let mut list = keys.get();
        recent.sort(&mut list, Used::Key, |k| k.id, None);
        list.into_iter()
            .map(|k| Pick {
                key: k.id.to_string(),
                title: k.name,
                detail: Some(k.hint),
                lead: Some(Lead::Icon(Ic::Key)),
            })
            .collect::<Vec<_>>()
    });
    let key_error = RwSignal::new(None::<String>);
    let add_key = Callback::new(move |input: KeyInput| {
        spawn_local(async move {
            match api::add_key(&input).await {
                Ok(k) => {
                    key_id.set(Some(k.id));
                    adding_key.set(false);
                    key_error.set(None);
                    reload_keys.run(());
                    // Fetch the models again with the new key.
                    fetched.set(false);
                }
                Err(e) => key_error.set(Some(e)),
            }
        });
    });
    let url_placeholder = move || match provider.get().default_base_url() {
        Some(url) => url.to_owned(),
        None => "http://127.0.0.1:5000/v1".to_owned(),
    };

    view! {
        <form class="card stack" on:submit=save>
            <div class="fields two">
            <Field label="Provider">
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
            </Field>
            <Field label="Name">
                <input bind:value=name placeholder="e.g. Claude, Local llama, My proxy" required />
            </Field>
            </div>
            <Field label="Base URL" hint=Signal::derive(move || {
                if provider.get().default_base_url().is_some() {
                    "Leave empty for the provider's own API. Set it to go through a reverse proxy.".to_owned()
                } else {
                    "Required: your server's OpenAI-compatible URL, usually ending in /v1.".to_owned()
                }
            })>
                <input bind:value=base_url placeholder=url_placeholder inputmode="url" autocapitalize="none" spellcheck="false" />
            </Field>
            <Field label="API key or proxy password" group=true>
                <div class="row tight wrap key-pick">
                    <Choose
                        label="Key"
                        search="Search keys"
                        none="No key"
                        items=key_items
                        current=Signal::derive(move || key_id.get().map(|id| id.to_string()))
                        on_pick=move |k: String| { key_id.set(Uuid::parse_str(&k).ok()); fetched.set(false); }
                        empty=Signal::derive(|| "The keyring is empty: add a key.".to_owned())
                        class="grow"
                    />
                    {move || key_id.get().is_some().then(|| view! {
                        <button type="button" class="icon" title="Don't use a key (it stays in the keyring)"
                            on:click=move |_| { key_id.set(None); fetched.set(false); }>
                            <Icon icon=Ic::Close />
                        </button>
                    })}
                    <button type="button" class="secondary" on:click=move |_| adding_key.update(|a| *a = !*a)>
                        <Icon icon=Ic::Plus />"New key"
                    </button>
                    <a class="button secondary" href=links.to("/keys") on:click=leave>"Manage keys"</a>
                </div>
            </Field>
            {move || adding_key.get().then(|| view! {
                <KeyEditor
                    name=if name.get_untracked().trim().is_empty() { String::new() } else { format!("{} key", name.get_untracked().trim()) }
                    save=add_key
                    on_cancel=Callback::new(move |()| adding_key.set(false))
                />
            })}
            {move || key_error.get().map(|e| view! { <p class="error small">{e}</p> })}
            <div class="field">
                <span class="field-head"><FieldLabel text="Model" info="The model replies are written by. Type any model name, or open the list beside it to search the provider's models (fetched the first time, then kept; ↻ fetches them again). Whatever is in the box is sent as is.\n\nSome servers (local ones, proxies) don't list models; type the name then." /></span>
                <div class="row tight">
                    <Combobox
                        value=model
                        options=Signal::derive(move || models.get().into_iter().map(|m| ComboOption { value: m.id, label: m.name }).collect::<Vec<_>>())
                        on_open=Callback::new(move |()| if !fetched.get_untracked() { fetch_models(false) })
                        empty=Signal::derive(move || {
                            if fetched.get() {
                                "This server lists no models: type the name in the box.".to_owned()
                            } else {
                                "Loading models…".to_owned()
                            }
                        })
                        placeholder="e.g. gpt-4o, claude-sonnet-5-5"
                        search="Search models"
                    />
                    <button type="button" class="icon" title="Fetch the model list again from the provider" on:click=move |_| fetch_models(true)>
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
            <details class="advanced">
                <summary>"Advanced"</summary>
                <div class="stack">
                    <Field label="Send the key as">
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
                    </Field>
                    {move || {
                        (auth_kind.get() == "header")
                            .then(|| {
                                view! {
                                    <Field label="Header name">
                                        <input bind:value=auth_name placeholder="e.g. X-Api-Key" class="mono" />
                                    </Field>
                                }
                            })
                    }}
                    <Field label="Extra headers" hint="One per line. Sent with every request.">
                        <textarea bind:value=extra_headers rows="3" class="mono fold-empty" placeholder="Header-Name: value"></textarea>
                    </Field>
                    {move || {
                        (provider.get() == ProviderKind::Anthropic)
                            .then(|| {
                                view! {
                                    <Field label="API version" hint="The current version no longer accepts temperature, top P or top K, so shima doesn't send them. Use `2023-06-01` to send them to older Claude models.">
                                        <input bind:value=api_version placeholder="2026-10-21" class="mono" />
                                    </Field>
                                }
                            })
                    }}
                </div>
            </details>
            <div class="row">
                <button type="submit" disabled=busy>{move || if busy.get() { "Saving…" } else { "Save" }}</button>
                <button type="button" class="secondary" on:click=move |_| on_cancel.run(())>"Cancel"</button>
                <span class="grow"></span>
                <button type="button" class="secondary" on:click=run_test disabled=testing title="Send a short message with these settings, saved or not">
                    {move || if testing.get() { "Testing…" } else { "Test" }}
                </button>
            </div>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            {move || test.get().map(test_outcome)}
        </form>
    }
}
