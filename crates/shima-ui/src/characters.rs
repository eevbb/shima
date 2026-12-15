//! The character library: browse, import, create, edit and export.

use futures::FutureExt;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_params_map, use_query_map};
use shima_protocol::characters::{CharacterDefaults, CharacterDetail, CharacterFields};
use shima_protocol::ws::Resource;
use uuid::Uuid;
use wasm_bindgen::JsCast;

use crate::api::{self, Versioned};
use crate::autosave::{Autosave, AutosaveBar, Spec};
use crate::chats::{Avatar, by_activity, character_avatar, chat_list, chats_href, start_chat};
use crate::lorebooks::{Locked, LockedBook, LorebookPicker, LorebookRow};
use crate::panel::{Here, links, with_param};
use crate::socket::Socket;
use crate::ui::{Actions, Choose, Field, Ic, Icon, Lead, PageHeader, Pick};
use crate::util::{ago, chosen_file, confirm, keep_scroll, plural, when};

/// The characters page's address: the search, the character open and its
/// tab. Kept in the address so coming back (from a chat, or a reload)
/// finds them as they were, and the next character opens on the same tab.
fn characters_href(q: &str, c: Option<Uuid>, tab: Option<&str>) -> String {
    let mut parts = Vec::new();
    if !q.is_empty() {
        parts.push(format!("q={}", String::from(js_sys::encode_uri_component(q))));
    }
    if let Some(c) = c {
        parts.push(format!("c={c}"));
    }
    if let Some(tab) = tab.filter(|t| !t.is_empty()) {
        parts.push(format!("tab={tab}"));
    }
    if parts.is_empty() { "/characters".to_owned() } else { format!("/characters?{}", parts.join("&")) }
}

/// The open part of a character's page (`?tab=`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Chats,
    Card,
    Settings,
}

impl Tab {
    fn from_query(s: &str) -> Option<Self> {
        match s {
            "chats" => Some(Self::Chats),
            "card" => Some(Self::Card),
            "settings" => Some(Self::Settings),
            _ => None,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Chats => "chats",
            Self::Card => "card",
            Self::Settings => "settings",
        }
    }
}

/// The characters, and (from `?c=<id>`) one of them in the list's place,
/// with a back button to it. The list stays underneath, as it was.
#[component]
pub fn CharactersPage() -> impl IntoView {
    let socket = expect_context::<Socket>();
    let characters = LocalResource::new(move || {
        socket.version(Resource::Characters);
        api::list_characters()
    });
    let chats = chat_list(socket);
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let links = links();
    let query = use_query_map();
    let filter = Memo::new(move |_| query.read().get("q").unwrap_or_default());
    let selected = Memo::new(move |_| query.read().get("c").and_then(|s| Uuid::parse_str(&s).ok()));
    let tab = move || query.with_untracked(|q| q.get("tab"));
    let search = NodeRef::<html::Input>::new();
    let grid = NodeRef::<html::Div>::new();

    let import = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let result = api::import_character(&file).await;
            busy.set(false);
            match result {
                Ok(c) => {
                    links.go(&characters_href(&filter.get_untracked(), Some(c.summary.id), tab().as_deref()));
                }
                Err(e) => error.set(Some(format!("Couldn't import {}: {e}", file.name()))),
            }
        });
    };

    // Keys: "/" goes to the search; from it, Down goes to the first
    // character and Enter opens it; arrows move through the grid, and
    // Enter (a link's own) opens the one there.
    let tiles = move || {
        let grid = grid.get_untracked()?;
        let list = grid.query_selector_all(".tile").ok()?;
        Some(
            (0..list.length())
                .filter_map(|i| list.item(i)?.dyn_into::<web_sys::HtmlElement>().ok())
                .collect::<Vec<_>>(),
        )
    };
    let slash = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() != "/" || ev.ctrl_key() || ev.meta_key() || ev.alt_key() {
            return;
        }
        let typing = document().active_element().is_some_and(|e| {
            matches!(e.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT")
                || e.has_attribute("contenteditable")
        });
        if let (false, Some(input)) = (typing, search.get_untracked()) {
            ev.prevent_default();
            let _ = input.focus();
            input.select();
        }
    });
    on_cleanup(move || slash.remove());
    let on_search_key = move |ev: leptos::ev::KeyboardEvent| {
        let first = tiles().and_then(|t| t.into_iter().next());
        match ev.key().as_str() {
            "ArrowDown" => {
                if let Some(t) = first {
                    ev.prevent_default();
                    let _ = t.focus();
                }
            }
            "Enter" => {
                if let Some(t) = first {
                    ev.prevent_default();
                    t.click();
                    let _ = t.focus();
                }
            }
            _ => {}
        }
    };
    let on_grid_key = move |ev: leptos::ev::KeyboardEvent| {
        let key = ev.key();
        if !matches!(key.as_str(), "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown") {
            return;
        }
        let Some(tiles) = tiles() else { return };
        let active = document().active_element();
        let Some(i) = tiles
            .iter()
            .position(|t| active.as_ref().is_some_and(|a| a == t.unchecked_ref::<web_sys::Element>()))
        else {
            return;
        };
        let top = tiles.first().map_or(0, web_sys::HtmlElement::offset_top);
        let columns = tiles.iter().take_while(|t| t.offset_top() == top).count().max(1);
        let next = match key.as_str() {
            "ArrowLeft" => i.checked_sub(1),
            "ArrowRight" => Some(i + 1),
            "ArrowUp" => i.checked_sub(columns),
            _ => Some(i + columns),
        };
        ev.prevent_default();
        if let Some(t) = next.and_then(|n| tiles.get(n)) {
            let _ = t.focus();
        }
    };

    // The open character's Back: the list as searched, on the tab now open.
    let back_to_list =
        Signal::derive(move || characters_href(&filter.get(), None, query.read().get("tab").as_deref()));
    view! {
        <div class="characters stack" class:selected=move || selected.get().is_some()>
            <PageHeader>
                <h1>"Characters"</h1>
                <Actions slot>
                    <input
                        class="search"
                        type="search"
                        placeholder="Search"
                        aria-label="Search characters"
                        title="Search characters (/)"
                        node_ref=search
                        prop:value=filter
                        on:input=move |ev| links.replace(&characters_href(&event_target_value(&ev), selected.get_untracked(), tab().as_deref()))
                        on:keydown=on_search_key
                    />
                    <label class="button secondary" class:disabled=busy title="Import a character card: PNG, CHARX or JSON (V1, V2 and V3)">
                        {move || if busy.get() { "Importing…" } else { "Import" }}
                        <input type="file" accept=".png,.json,.charx,image/png,application/json" hidden on:change=import />
                    </label>
                    <a class="button" href=links.to("/characters/new")>"New character"</a>
                </Actions>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <div class="characters-body">
                <div class="characters-list">
                    <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                        {move || characters.get().map(|r| match r {
                            Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                            Ok(list) if list.is_empty() => {
                                view! { <p class="muted center">"No characters yet."</p> }.into_any()
                            }
                            Ok(list) => {
                                let list = by_activity(list, &chats.get().and_then(Result::ok).unwrap_or_default());
                                let q = filter.get();
                                let needle = q.to_lowercase();
                                view! {
                                    <div class="grid" node_ref=grid on:keydown=on_grid_key>
                                        {list
                                            .into_iter()
                                            .filter(|c| {
                                                needle.is_empty()
                                                    || c.name.to_lowercase().contains(&needle)
                                                    || c.tags.iter().any(|t| t.to_lowercase().contains(&needle))
                                            })
                                            .map(|c| {
                                                let url = character_avatar(&c);
                                                let id = c.id;
                                                view! {
                                                    <a
                                                        class="tile"
                                                        href={
                                                            let q = q.clone();
                                                            move || links.to(&characters_href(&q, Some(id), query.read().get("tab").as_deref()))
                                                        }
                                                        title=c.name.clone()
                                                        aria-current=move || (selected.get() == Some(id)).then_some("true")
                                                    >
                                                        <Avatar name=c.name.clone() url />
                                                        <span class="tile-name clamp">{c.name.clone()}</span>
                                                    </a>
                                                }
                                            })
                                            .collect_view()}
                                    </div>
                                }
                                    .into_any()
                            }
                        })}
                    </Transition>
                </div>
                {move || selected.get().map(|id| view! {
                    <div class="characters-hub">
                        <CharacterScreen id back=back_to_list />
                    </div>
                })}
            </div>
        </div>
    }
}

#[component]
pub fn NewCharacterPage() -> impl IntoView {
    let links = links();
    let form = FormState::new(&CharacterFields::default());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let create = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let fields = form.read_untracked();
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::create_character(&fields).await {
                Ok(c) => {
                    links.go(&format!("/characters/{}", c.summary.id));
                }
                Err(e) => {
                    let _ = busy.try_set(false);
                    let _ = error.try_set(Some(e));
                }
            }
        });
    };
    view! {
        <form class="stack narrow" on:submit=create>
            <PageHeader back="/characters">
                <h1>"New character"</h1>
                <Actions slot>
                    <button type="submit" disabled=busy>{move || if busy.get() { "Creating…" } else { "Create" }}</button>
                </Actions>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <CharacterForm form />
        </form>
    }
}

#[component]
pub fn CharacterPage() -> impl IntoView {
    let params = use_params_map();
    let id = Memo::new(move |_| params.read().get("id").and_then(|s| Uuid::parse_str(&s).ok()));
    move || match id.get() {
        Some(id) => view! { <CharacterScreen id back="/characters" /> }.into_any(),
        None => view! { <p class="muted center">"No such character."</p> }.into_any(),
    }
}

#[component]
fn CharacterScreen(id: Uuid, #[prop(into)] back: Signal<String>) -> impl IntoView {
    let socket = expect_context::<Socket>();
    // Loaded once, for the editor (which saves as it goes, and takes in
    // changes made elsewhere); the rest of the page follows `live`.
    let initial = LocalResource::new(move || api::character_versioned(id));
    let live = LocalResource::new(move || {
        socket.version(Resource::Characters);
        api::character(id)
    });
    let live = Signal::derive(move || live.get().and_then(Result::ok));
    view! {
        <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
            {move || initial.get().map(|r| match r {
                Ok(v) => view! { <CharacterDetailView detail=v.value version=v.version live back /> }.into_any(),
                Err(e) => view! { <p class="error">{e}</p> }.into_any(),
            })}
        </Transition>
    }
}

#[component]
fn CharacterDetailView(
    detail: CharacterDetail,
    version: Option<String>,
    live: Signal<Option<CharacterDetail>>,
    back: Signal<String>,
) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let id = detail.summary.id;
    let form = FormState::new(&detail.fields);
    let auto = Autosave::new(Spec {
        label: "the character".into(),
        resource: Resource::Characters,
        version,
        read: Box::new(move || form.read()),
        write: Box::new(move |f| form.write(&f)),
        save: Box::new(move |f, version| {
            async move {
                api::update_character(id, &f, version.as_deref())
                    .await
                    .map(|d| Versioned { value: d.value.fields, version: d.version })
            }
            .boxed_local()
        }),
        load: Box::new(move || {
            async move {
                api::character_versioned(id)
                    .await
                    .map(|d| Versioned { value: d.value.fields, version: d.version })
            }
            .boxed_local()
        }),
    });
    // The character as it is now (the page's copy until it's loaded again).
    let first = StoredValue::new(detail);
    let current = Memo::new(move |_| live.get().unwrap_or_else(|| first.get_value()));
    let linked = Signal::derive(move || current.with(|d| d.lorebooks.clone()));
    let defaults = Signal::derive(move || current.with(|d| d.defaults));
    let error = RwSignal::new(None::<String>);
    let links = links();
    let chats = chat_list(socket);

    let upload_avatar = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        spawn_local(async move {
            if let Err(e) = api::set_avatar(id, &file).await {
                error.set(Some(e));
            }
        });
    };
    let delete = move |_| {
        if !confirm("Delete this character? Chats with it are kept, but can't continue.") {
            return;
        }
        spawn_local(async move {
            match api::delete_character(id).await {
                Ok(()) => links.go("/characters"),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let set_linked = move |ids: Vec<Uuid>| {
        spawn_local(async move {
            if let Err(e) = api::set_character_lorebooks(id, &ids).await {
                error.set(Some(e));
            }
        });
    };
    let import_chat = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        spawn_local(async move {
            match api::import_chat(&file, Some(id)).await {
                Ok(chat) => links.go_chat(chat.id),
                Err(e) => error.set(Some(format!("Couldn't import {}: {e}", file.name()))),
            }
        });
    };
    let card_lorebook = move || current.with(|d| d.card_lorebook.clone());
    let name = move || current.with(|d| d.summary.name.clone());
    // The card's own lorebook, among the others in Settings.
    let card_book = Signal::derive(move || {
        card_lorebook()
            .map(|b| Locked { book: LockedBook::Card { name: b.name, entries: b.entries }, from: "card" })
            .into_iter()
            .collect::<Vec<_>>()
    });
    let avatar = move || current.with(|d| character_avatar(&d.summary));
    let extras = move || {
        current.with(|d| {
            let f = &d.fields;
            [
                d.card_lorebook.as_ref().map(|b| format!("lorebook with {}", plural(b.entries, "entry"))),
                (d.asset_count > 0).then(|| format!("{} assets", d.asset_count)),
                (!f.creator.is_empty()).then(|| format!("by {}", f.creator)),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
        })
    };
    let greetings = move || current.with(|d| 1 + d.fields.alternate_greetings.len());
    let updated = move || current.with(|d| d.summary.updated_at);
    // Its chats, the latest first.
    let chats = Memo::new(move |_| {
        let mut list: Vec<_> = chats
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .filter(|c| c.character_id == Some(id))
            .collect();
        list.sort_by_key(|c| std::cmp::Reverse(c.updated_at));
        list
    });
    // The tab is in the address (`?tab=`), so coming back to the page (from
    // the card's lorebook, a chat...) finds it open, scrolled as it was.
    let query = use_query_map();
    let tab = Memo::new(move |_| {
        query.read().get("tab").as_deref().and_then(Tab::from_query).unwrap_or(Tab::Chats)
    });
    let here = Here::new();
    let set_tab = move |t: Tab| links.replace(&with_param(&untrack(|| here.get()), "tab", t.key()));
    let root = NodeRef::<html::Div>::new();
    keep_scroll(root);
    let tab_button = move |which: Tab, label: Signal<String>| {
        view! {
            <button
                class="tab"
                role="tab"
                class:active=move || tab.get() == which
                aria-selected=move || (tab.get() == which).to_string()
                on:click=move |_| set_tab(which)
            >
                {label}
            </button>
        }
    };

    let chats_tab = move || {
        view! {
            <section class="stack">
                <div class="row wrap">
                    <a class="button secondary small" href=links.to(&chats_href(Some(id)))>"All chats"</a>
                    <label class="button secondary small" title="Import a SillyTavern chat (.jsonl) with this character">
                        "Import chat"
                        <input type="file" accept=".jsonl,application/jsonl,text/plain" hidden on:change=import_chat />
                    </label>
                </div>
                {move || {
                    let list = chats.get();
                    if list.is_empty() {
                        return view! { <p class="muted">"No chats with this character yet."</p> }.into_any();
                    }
                    view! {
                        <ul class="list card flush">
                            {list.into_iter().map(|c| view! {
                                <li>
                                    <a class="list-item" href={let chat = c.id; move || links.chat(chat)}>
                                        <span class="grow">
                                            <span class="row-between">
                                                <strong class="clamp">{c.title.clone()}</strong>
                                                <span class="muted small nowrap" title=when(c.updated_at)>{let at = c.updated_at; move || ago(at)}</span>
                                            </span>
                                            <span class="muted clamp">{c.preview.clone()}</span>
                                        </span>
                                    </a>
                                </li>
                            }).collect_view()}
                        </ul>
                    }.into_any()
                }}
            </section>
        }
    };
    // The card's lorebook editor comes back here.
    let lorebook_href = move || {
        let back = String::from(js_sys::encode_uri_component(&here.get()));
        links.to(&format!("/characters/{id}/lorebook?back={back}"))
    };
    let remove_lorebook = move |()| {
        if crate::lorebooks::confirm_delete() {
            spawn_local(async move {
                if let Err(api::SaveError::Failed(e)) = api::set_character_lorebook(id, None, None).await {
                    error.set(Some(e));
                }
            });
        }
    };
    let import_lorebook = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        spawn_local(async move {
            if let Err(e) = api::import_character_lorebook(id, &file).await {
                error.set(Some(format!("Couldn't import {}: {e}", file.name())));
            }
        });
    };
    let card_tab = move || {
        view! {
            <AutosaveBar auto />
            <CharacterForm form />
            <section class="card stack card-lorebook">
                <h2>"Lorebook"</h2>
                {move || match card_lorebook() {
                    Some(b) => view! {
                        <ul class="list flush">
                            <LorebookRow
                                href=Signal::derive(lorebook_href)
                                name=b.name
                                description=b.description
                                entries=b.entries
                                export=api::character_lorebook_export_url(id)
                                on_delete=Callback::new(remove_lorebook)
                            />
                        </ul>
                    }.into_any(),
                    None => view! {
                        <div class="row wrap">
                            <span class="muted grow">"This card has no lorebook."</span>
                            <label class="button secondary small" title="Import a lorebook file into the card: CCv3, a character book, or SillyTavern World Info">
                                "Import"
                                <input type="file" accept=".json,application/json" hidden on:change=import_lorebook />
                            </label>
                            <a class="button secondary small" href=lorebook_href>"Create one"</a>
                        </div>
                    }.into_any(),
                }}
            </section>
            <section class="card stack">
                <h2>"Card file"</h2>
                <div class="row wrap">
                    <details class="menu">
                        <summary class="button secondary">"Export"</summary>
                        <div class="menu-items left">
                            <a href=api::export_url(id, "png") download>"PNG card (V3 + V2)"</a>
                            <a href=api::export_url(id, "charx") download>"CHARX"</a>
                            <a href=api::export_url(id, "json_v3") download>"JSON (V3)"</a>
                            <a href=api::export_url(id, "json_v2") download>"JSON (V2)"</a>
                        </div>
                    </details>
                    <button class="danger" on:click=delete>"Delete character"</button>
                </div>
            </section>
        }
    };
    let settings_tab = move || {
        view! {
            <section class="card stack">
                <h2>"Lorebooks"</h2>
                <p class="hint">"Used in every chat with this character."</p>
                <LorebookPicker selected=linked locked=card_book on_change=set_linked />
            </section>
            <ChatDefaults id defaults error />
        }
    };

    view! {
        <div class="stack narrow character-hub" node_ref=root>
            <PageHeader back=back>
                <h1>{name}</h1>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <section class="card character-head">
                <label class="avatar-upload" title="Change picture">
                    {move || view! { <Avatar name=name() url=avatar() /> }}
                    <input type="file" accept="image/*" hidden on:change=upload_avatar />
                </label>
                <div class="stack grow">
                    <span class="muted small">{extras}</span>
                    <span class="muted small">{move || format!("{} · updated {}", plural(greetings(), "greeting"), ago(updated()))}</span>
                    <div class="row wrap">
                        <button on:click=move |_| start_chat(links, id, &name(), error)>"New chat"</button>
                    </div>
                </div>
            </section>
            <nav class="tabs" role="tablist" aria-label="Character">
                {tab_button(Tab::Chats, Signal::derive(move || match chats.with(Vec::len) {
                    0 => "Chats".to_owned(),
                    n => format!("Chats · {n}"),
                }))}
                {tab_button(Tab::Card, Signal::derive(|| "Card".to_owned()))}
                {tab_button(Tab::Settings, Signal::derive(|| "Settings".to_owned()))}
            </nav>
            {move || match tab.get() {
                Tab::Chats => chats_tab().into_any(),
                Tab::Card => card_tab().into_any(),
                Tab::Settings => settings_tab().into_any(),
            }}
        </div>
    }
}

/// The persona new chats with a character start with, and the preset its
/// chats use.
#[component]
fn ChatDefaults(
    id: Uuid,
    defaults: Signal<CharacterDefaults>,
    error: RwSignal<Option<String>>,
) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let settings = LocalResource::new(move || {
        socket.version(Resource::Settings);
        api::settings()
    });
    let presets = LocalResource::new(move || {
        socket.version(Resource::Presets);
        api::list_presets()
    });
    let personas = Signal::derive(move || {
        settings
            .get()
            .and_then(Result::ok)
            .map(|s| s.personas)
            .unwrap_or_default()
            .into_iter()
            .map(|p| Pick {
                key: p.id.to_string(),
                title: p.name.clone(),
                detail: Some(p.description.clone()).filter(|d| !d.trim().is_empty()),
                lead: Some(Lead::Avatar { name: p.name.clone(), url: api::persona_avatar_url(&p) }),
            })
            .collect::<Vec<_>>()
    });
    let preset_items = Signal::derive(move || {
        presets
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .map(|p| Pick {
                key: p.id.to_string(),
                title: p.name,
                detail: None,
                lead: Some(Lead::Icon(Ic::Presets)),
            })
            .collect::<Vec<_>>()
    });
    let set = move |change: fn(&mut CharacterDefaults, Option<Uuid>), value: Option<Uuid>| {
        let mut d = defaults.get_untracked();
        change(&mut d, value);
        spawn_local(async move {
            if let Err(e) = api::set_character_defaults(id, &d).await {
                error.set(Some(e));
            }
        });
    };
    let clear =
        move |title: &'static str, change: fn(&mut CharacterDefaults, Option<Uuid>), is_set: Signal<bool>| {
            move || {
                is_set.get().then(|| {
                    view! {
                        <button type="button" class="icon" title=title on:click=move |_| set(change, None)>
                            <Icon icon=Ic::Close />
                        </button>
                    }
                })
            }
        };
    let persona_set = Signal::derive(move || defaults.get().persona_id.is_some());
    let preset_set = Signal::derive(move || defaults.get().preset_id.is_some());
    view! {
        <section class="card stack">
            <h2>"Chats with this character"</h2>
            <div class="fields two">
                <Field label="New chat persona" hint="New chats with this character start as this persona." group=true>
                    <div class="row tight">
                        <Choose
                            class="grow"
                            label="New chat persona"
                            search="Search personas"
                            none="Default persona"
                            items=personas
                            current=Signal::derive(move || defaults.get().persona_id.map(|p| p.to_string()))
                            on_pick=move |k: String| set(|d, v| d.persona_id = v, Uuid::parse_str(&k).ok())
                            empty=Signal::derive(|| "No personas yet: add them in Settings.".to_owned())
                        />
                        {clear("Use the default persona", |d, v| d.persona_id = v, persona_set)}
                    </div>
                </Field>
                <Field label="Preset override" hint="The preset used for chats with this character." group=true>
                    <div class="row tight">
                        <Choose
                            class="grow"
                            label="Preset override"
                            search="Search presets"
                            none="None"
                            items=preset_items
                            current=Signal::derive(move || defaults.get().preset_id.map(|p| p.to_string()))
                            on_pick=move |k: String| set(|d, v| d.preset_id = v, Uuid::parse_str(&k).ok())
                        />
                        {clear("No override: use the preset in Settings", |d, v| d.preset_id = v, preset_set)}
                    </div>
                </Field>
            </div>
        </section>
    }
}

/// The card's text fields as the form edits them.
#[derive(Clone, Copy)]
struct FormState {
    name: RwSignal<String>,
    nickname: RwSignal<String>,
    description: RwSignal<String>,
    personality: RwSignal<String>,
    scenario: RwSignal<String>,
    /// The first message and the alternate greetings, as one list: the
    /// first is what new chats open with.
    greetings: RwSignal<Vec<String>>,
    mes_example: RwSignal<String>,
    system_prompt: RwSignal<String>,
    post_history: RwSignal<String>,
    creator_notes: RwSignal<String>,
    creator: RwSignal<String>,
    version: RwSignal<String>,
    /// As typed: comma-separated.
    tags: RwSignal<String>,
}

fn greeting_list(f: &CharacterFields) -> Vec<String> {
    (!f.first_mes.is_empty() || !f.alternate_greetings.is_empty())
        .then(|| f.first_mes.clone())
        .into_iter()
        .chain(f.alternate_greetings.iter().cloned())
        .collect()
}

fn parse_tags(text: &str) -> Vec<String> {
    text.split(',').map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).collect()
}

impl FormState {
    fn new(f: &CharacterFields) -> Self {
        Self {
            name: RwSignal::new(f.name.clone()),
            nickname: RwSignal::new(f.nickname.clone()),
            description: RwSignal::new(f.description.clone()),
            personality: RwSignal::new(f.personality.clone()),
            scenario: RwSignal::new(f.scenario.clone()),
            greetings: RwSignal::new(greeting_list(f)),
            mes_example: RwSignal::new(f.mes_example.clone()),
            system_prompt: RwSignal::new(f.system_prompt.clone()),
            post_history: RwSignal::new(f.post_history_instructions.clone()),
            creator_notes: RwSignal::new(f.creator_notes.clone()),
            creator: RwSignal::new(f.creator.clone()),
            version: RwSignal::new(f.character_version.clone()),
            tags: RwSignal::new(f.tags.join(", ")),
        }
    }

    /// The fields as typed (a tracked read). Empty greetings are kept: the
    /// server leaves them out, and the form keeps showing them.
    fn read(self) -> CharacterFields {
        let mut greetings = self.greetings.get().into_iter();
        CharacterFields {
            name: self.name.get(),
            nickname: self.nickname.get(),
            description: self.description.get(),
            personality: self.personality.get(),
            scenario: self.scenario.get(),
            first_mes: greetings.next().unwrap_or_default(),
            alternate_greetings: greetings.collect(),
            mes_example: self.mes_example.get(),
            system_prompt: self.system_prompt.get(),
            post_history_instructions: self.post_history.get(),
            creator_notes: self.creator_notes.get(),
            creator: self.creator.get(),
            character_version: self.version.get(),
            tags: parse_tags(&self.tags.get()),
        }
    }

    fn read_untracked(self) -> CharacterFields {
        untrack(|| self.read())
    }

    /// Show `f`, changing only what differs (so a field being typed in
    /// isn't touched by a change elsewhere).
    fn write(self, f: &CharacterFields) {
        let set = |signal: RwSignal<String>, value: &String| {
            if signal.try_with_untracked(|v| v != value).unwrap_or(false) {
                let _ = signal.try_set(value.clone());
            }
        };
        set(self.name, &f.name);
        set(self.nickname, &f.nickname);
        set(self.description, &f.description);
        set(self.personality, &f.personality);
        set(self.scenario, &f.scenario);
        let list = greeting_list(f);
        if self.greetings.try_with_untracked(|g| *g != list).unwrap_or(false) {
            let _ = self.greetings.try_set(list);
        }
        set(self.mes_example, &f.mes_example);
        set(self.system_prompt, &f.system_prompt);
        set(self.post_history, &f.post_history_instructions);
        set(self.creator_notes, &f.creator_notes);
        set(self.creator, &f.creator);
        set(self.version, &f.character_version);
        if self.tags.try_with_untracked(|t| parse_tags(t) != f.tags).unwrap_or(false) {
            let _ = self.tags.try_set(f.tags.join(", "));
        }
    }
}

/// The card's text fields.
#[component]
fn CharacterForm(form: FormState) -> impl IntoView {
    let FormState {
        name,
        nickname,
        description,
        personality,
        scenario,
        greetings: greeting_list,
        mes_example,
        system_prompt,
        post_history,
        creator_notes,
        creator,
        version,
        tags,
    } = form;

    let area = |label: &'static str, hint: &'static str, value: RwSignal<String>, rows: u32| {
        view! {
            <Field label hint>
                <textarea class="fold-empty" placeholder=" " bind:value=value rows=rows></textarea>
            </Field>
        }
    };

    let greeting_indices = move || (0..greeting_list.with(Vec::len)).collect::<Vec<usize>>();
    let greeting_row = move |i: usize| {
        let value = move || greeting_list.with(|a| a.get(i).cloned().unwrap_or_default());
        let on_input = move |ev: leptos::ev::Event| {
            let v = event_target_value(&ev);
            greeting_list.update(|a| {
                if let Some(s) = a.get_mut(i) {
                    *s = v;
                }
            });
        };
        let remove = move |_| {
            greeting_list.update(|a| {
                if i < a.len() {
                    a.remove(i);
                }
            });
        };
        // Rows are keyed by position: moving one swaps the texts.
        let swap = move |with: usize| {
            greeting_list.update(|a| {
                if i < a.len() && with < a.len() {
                    a.swap(i, with);
                }
            });
        };
        let last = move || greeting_list.with(Vec::len).saturating_sub(1);
        view! {
            <div class="row top">
                <textarea class="grow fold-empty" placeholder=" " rows=4 aria-label=format!("Greeting {}", i + 1) prop:value=value on:input=on_input></textarea>
                <div class="icon-column">
                    <button type="button" class="icon" title="Remove" on:click=remove><Icon icon=Ic::Close /></button>
                    <button type="button" class="icon" title="Move up" disabled=i == 0 on:click=move |_| swap(i.wrapping_sub(1))>
                        <Icon icon=Ic::Up />
                    </button>
                    <button type="button" class="icon" title="Move down" disabled={move || i >= last()} on:click=move |_| swap(i + 1)>
                        <Icon icon=Ic::Down />
                    </button>
                </div>
            </div>
        }
    };

    view! {
        <div class="card stack">
            <div class="fields two">
                <Field label="Name"><input bind:value=name required /></Field>
                <Field label="Nickname" hint="Used for {{char}} instead of the name, if set.">
                    <input bind:value=nickname />
                </Field>
            </div>
            {area("Description", "", description, 8)}
            {area("Personality", "", personality, 3)}
            {area("Scenario", "", scenario, 3)}
            <div class="field" role="group" aria-label="Greetings">
                <span class="field-head"><span class="field-label">"Greetings"</span></span>
                <For each=greeting_indices key=|i| *i children=greeting_row />
                <button type="button" class="secondary small" on:click=move |_| greeting_list.update(|a| a.push(String::new()))>
                    "Add a greeting"
                </button>
            </div>
            {area("Example dialogue", "Start each example with <START>.", mes_example, 6)}
            {area("System prompt", "Replaces the default main prompt; {{original}} inserts it.", system_prompt, 3)}
            {area("Post-history instructions", "Sent after the chat history.", post_history, 3)}
            {area("Creator's notes", "Shown to users, never sent to the model.", creator_notes, 3)}
            <div class="fields">
                <Field label="Creator"><input bind:value=creator /></Field>
                <Field label="Version"><input bind:value=version /></Field>
                <Field label="Tags" hint="Separated by commas."><input bind:value=tags /></Field>
            </div>
        </div>
    }
}
