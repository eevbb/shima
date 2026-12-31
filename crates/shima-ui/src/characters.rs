//! The character library: browse, import, create, edit and export.

use futures::FutureExt;
use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_params_map, use_query_map};
use shima_protocol::characters::{CharacterDefaults, CharacterDetail, CharacterFields, RenameCharacter};
use shima_protocol::presets::TokensRequest;
use shima_protocol::regexes::RegexUse;
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use uuid::Uuid;
use wasm_bindgen::JsCast;

use crate::api::{self, SaveError, Versioned};
use crate::autosave::{Autosave, AutosaveBar, Spec, downloader};
use crate::chats::{
    Avatar, CastAvatars, ShownAvatar, by_activity, character_avatar, chat_list, chats_href, start_chat,
};
use crate::dialog::{Yes, confirm};
use crate::list::{ListBar, Listing, Pager, Sort, matches, no_match};
use crate::lorebooks::{Locked, LockedBook, LorebookPicker, LorebookRow};
use crate::markdown::{MESSAGES, to_html};
use crate::panel::{Here, links, with_param};
use crate::recent::recent;
use crate::regexes::RegexPicker;
use crate::socket::Socket;
use crate::tokens::token_counts;
use crate::ui::{Actions, Choose, Field, Ic, Icon, Lead, ListInput, Menu, MenuItem, Modal, PageHeader, Pick};
use crate::util::{ago, chosen_file, keep_scroll, plural, when};
use serde::{Deserialize, Serialize};

/// The characters page's address: the search, the character open and its
/// tab. Kept in the address so coming back (from a chat, or a reload)
/// finds them as they were, and the next character opens on the same tab.
const CHARACTER_SORTS: &[Sort] = &[("active", "Last active"), ("name", "Name"), ("new", "Newest")];

fn characters_href(q: &str, page: Option<&str>, c: Option<Uuid>, tab: Option<&str>) -> String {
    let mut parts = Vec::new();
    if !q.is_empty() {
        parts.push(format!("q={}", String::from(js_sys::encode_uri_component(q))));
    }
    if let Some(page) = page {
        parts.push(format!("page={page}"));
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
    let listing = Listing::new("characters", CHARACTER_SORTS, 100);
    let filter = listing.query;
    let page = move || query.read().get("page");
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
                    let page = untrack(page);
                    links.go(&characters_href(
                        &filter.get_untracked(),
                        page.as_deref(),
                        Some(c.summary.id),
                        tab().as_deref(),
                    ));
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
    let back_to_list = Signal::derive(move || {
        characters_href(&filter.get(), page().as_deref(), None, query.read().get("tab").as_deref())
    });
    view! {
        <div class="characters stack" class:selected=move || selected.get().is_some()>
            <PageHeader>
                <h1>"Characters"</h1>
                <Actions slot>
                    <label class="button secondary" class:disabled=busy title="Import a character card: PNG, CHARX or JSON (V1, V2 and V3)">
                        {move || if busy.get() { "Importing…" } else { "Import" }}
                        <input type="file" accept=".png,.json,.charx,image/png,application/json" hidden on:change=import />
                    </label>
                    <a class="button" href=links.to("/characters/new")>"New character"</a>
                </Actions>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <ListBar listing what="characters" input=search on_key=on_search_key />
            <div class="characters-body">
                <div class="characters-list">
                    <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                        {move || characters.get().map(|r| match r {
                            Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                            Ok(list) if list.is_empty() => {
                                view! { <p class="muted center">"No characters yet."</p> }.into_any()
                            }
                            Ok(list) => {
                                let mut list = by_activity(list, &chats.get().and_then(Result::ok).unwrap_or_default());
                                match listing.sort() {
                                    "name" => list.sort_by_cached_key(|c| c.name.to_lowercase()),
                                    "new" => list.sort_by_key(|c| std::cmp::Reverse(c.created_at)),
                                    _ => {}
                                }
                                let q = filter.get();
                                list.retain(|c| matches(&q, std::iter::once(c.name.as_str()).chain(c.tags.iter().map(String::as_str))));
                                if list.is_empty() {
                                    return no_match(listing).into_any();
                                }
                                let (list, total) = listing.page(list);
                                view! {
                                    <div class="grid" node_ref=grid on:keydown=on_grid_key>
                                        {list
                                            .into_iter()
                                            .map(|c| {
                                                let url = character_avatar(&c);
                                                let id = c.id;
                                                view! {
                                                    <a
                                                        class="tile"
                                                        href={
                                                            let q = q.clone();
                                                            move || links.to(&characters_href(&q, page().as_deref(), Some(id), query.read().get("tab").as_deref()))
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
                                    <Pager listing total />
                                }
                                    .into_any()
                            }
                        })}
                    </Transition>
                </div>
                {move || selected.get().map(|id| view! {
                    <div class="characters-hub">
                        <CharacterScreen id back=back_to_list closes=true />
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
                    // In place of the form: Back skips it.
                    links.replace(&format!("/characters/{}", c.summary.id));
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
fn CharacterScreen(
    id: Uuid,
    #[prop(into)] back: Signal<String>,
    /// Back closes it (beside the list) rather than going back a page.
    #[prop(optional)]
    closes: bool,
) -> impl IntoView {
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
                Ok(v) => view! { <CharacterDetailView detail=v.value version=v.version live back closes /> }.into_any(),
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
    closes: bool,
) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let id = detail.summary.id;
    let form = FormState::new(&detail.fields);
    // The avatar is edited with the card, so Revert takes it back too: by
    // its id, one of those the server keeps.
    let avatar_id = RwSignal::new(detail.avatar_id.clone());
    let on_server = StoredValue::new(detail.avatar_id.clone());
    let auto = Autosave::new(Spec {
        label: "the character".into(),
        resource: Some(Resource::Characters),
        version,
        read: Box::new(move || CardEdit { fields: form.read(), avatar: avatar_id.get() }),
        write: Box::new(move |e: CardEdit| {
            form.write(&e.fields);
            if avatar_id.try_with_untracked(|a| *a != e.avatar).unwrap_or(false) {
                let _ = avatar_id.try_set(e.avatar);
            }
        }),
        save: Box::new(move |e, version| {
            async move {
                if on_server.try_with_value(|a| *a != e.avatar).unwrap_or(false) {
                    let d = api::use_avatar(id, e.avatar.clone()).await.map_err(SaveError::Failed)?;
                    on_server.try_set_value(d.avatar_id);
                }
                let avatar = on_server.try_get_value().flatten();
                match api::update_character(id, &e.fields, version.as_deref()).await {
                    Ok(d) => Ok(Versioned {
                        value: CardEdit { fields: d.value.fields, avatar: d.value.avatar_id },
                        version: d.version,
                    }),
                    Err(SaveError::Conflict(theirs)) => Err(SaveError::Conflict(Box::new(Versioned {
                        value: CardEdit { fields: theirs.value, avatar },
                        version: theirs.version,
                    }))),
                    Err(SaveError::Failed(e)) => Err(SaveError::Failed(e)),
                }
            }
            .boxed_local()
        }),
        load: Box::new(move || {
            async move {
                api::character_versioned(id).await.map(|d| {
                    on_server.try_set_value(d.value.avatar_id.clone());
                    Versioned {
                        value: CardEdit { fields: d.value.fields, avatar: d.value.avatar_id },
                        version: d.version,
                    }
                })
            }
            .boxed_local()
        }),
    });
    // The character as it is now (the page's copy until it's loaded again).
    let first = StoredValue::new(detail);
    let current = Memo::new(move |_| live.get().unwrap_or_else(|| first.get_value()));
    let linked = Signal::derive(move || current.with(|d| d.lorebooks.clone()));
    let regexes = Signal::derive(move || current.with(|d| d.regexes.clone()));
    let defaults = Signal::derive(move || current.with(|d| d.defaults));
    let error = RwSignal::new(None::<String>);
    let links = links();
    let chats = chat_list(socket);

    let upload_avatar = Callback::new(move |file: web_sys::File| {
        spawn_local(async move {
            match api::set_avatar(id, &file).await {
                Ok(d) => {
                    on_server.set_value(d.avatar_id.clone());
                    avatar_id.set(d.avatar_id);
                }
                Err(e) => error.set(Some(e)),
            }
        });
    });
    let delete = move |_| {
        confirm(
            "Delete this character? Chats with it are kept, but can't continue.",
            Yes::Danger("Delete"),
            move || {
                spawn_local(async move {
                    match api::delete_character(id).await {
                        // Not Back: the page before may show it too.
                        Ok(()) => links.replace(&back.get_untracked()),
                        Err(e) => error.set(Some(e)),
                    }
                });
            },
        );
    };
    let set_regexes = move |uses: Vec<RegexUse>| {
        spawn_local(async move {
            if let Err(e) = api::set_character_regexes(id, &uses).await {
                error.set(Some(e));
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
            .map(|b| Locked {
                book: LockedBook::Card { character: id, name: b.name, entries: b.entries },
                from: "card",
            })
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
        let mut list: Vec<_> =
            chats.get().and_then(Result::ok).unwrap_or_default().into_iter().filter(|c| c.has(id)).collect();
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
    // Beside a chat, the tab is remembered for its Character button.
    let chat_tab = use_context::<crate::chat::ChatCharacterTab>();
    let set_tab = move |t: Tab| {
        if let Some(remember) = chat_tab {
            remember.set(t.key());
        }
        links.replace(&with_param(&untrack(|| here.get()), "tab", t.key()));
    };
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
                                        <CastAvatars chat=c.id cast=c.cast.clone() />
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
    let lorebook_href = move || links.to(&format!("/characters/{id}/lorebook"));
    let remove_lorebook = move |()| {
        crate::lorebooks::confirm_delete(move || {
            spawn_local(async move {
                if let Err(api::SaveError::Failed(e)) = api::set_character_lorebook(id, None, None).await {
                    error.set(Some(e));
                }
            });
        });
    };
    let import_lorebook = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        spawn_local(async move {
            if let Err(e) = api::import_character_lorebook(id, &file).await {
                error.set(Some(format!("Couldn't import {}: {e}", file.name())));
            }
        });
    };
    let download = downloader();
    let exports = move || {
        [
            ("PNG card (V3 + V2)", "png"),
            ("CHARX", "charx"),
            ("JSON (V3)", "json_v3"),
            ("JSON (V2)", "json_v2"),
        ]
        .map(|(label, format)| {
            MenuItem::new(label, Ic::Download, move || download(api::export_url(id, format)))
        })
        .to_vec()
    };
    let card_tab = move || {
        view! {
            <AutosaveBar auto />
            <CharacterForm form avatar=AvatarField { name: Signal::derive(name), url: Signal::derive(avatar), on_file: upload_avatar } rename=Rename { id, chats: Signal::derive(move || chats.with(Vec::len)) } />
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
                    <Menu items=exports title="Export" label="Export" icon=Ic::Download class="secondary" />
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
            <section class="card stack">
                <h2>"Regexes"</h2>
                <p class="hint">"Used in every chat with this character, after the global and preset ones."</p>
                <RegexPicker selected=regexes on_change=set_regexes />
            </section>
            <ChatDefaults id defaults error />
        }
    };

    view! {
        <div class="stack narrow character-hub" node_ref=root>
            <PageHeader back=back closes>
                <h1>{name}</h1>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <section class="card character-head">
                <span class="character-picture">
                    {move || view! { <ShownAvatar name=name() url=avatar() /> }}
                </span>
                <div class="stack grow">
                    <span class="muted small">{extras}</span>
                    <span class="muted small">{move || format!("{} · updated {}", plural(greetings(), "greeting"), ago(updated()))}</span>
                    <div class="row wrap">
                        <button on:click=move |_| start_chat(links, vec![id], error)>"New chat"</button>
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
    // The default in Settings first, then the latest used.
    let recent = recent();
    let settings = Memo::new(move |_| settings.get().and_then(Result::ok).unwrap_or_default());
    let personas = Signal::derive(move || {
        let s = settings.get();
        let first = s.persona(None).map(|p| p.id);
        let mut list = s.personas;
        recent.sort(&mut list, Used::Persona, |p| p.id, first);
        list.into_iter()
            .map(|p| Pick {
                key: p.id.to_string(),
                title: p.name.clone(),
                detail: Some(p.description.clone()).filter(|d| !d.trim().is_empty()),
                lead: Some(Lead::Avatar { name: p.name.clone(), url: api::persona_avatar_url(&p) }),
            })
            .collect::<Vec<_>>()
    });
    let preset_items = Signal::derive(move || {
        let mut list = presets.get().and_then(Result::ok).unwrap_or_default();
        recent.sort(&mut list, Used::Preset, |p| p.id, settings.with(|s| s.preset_id));
        list.into_iter()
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
                        />
                        {clear("Use the default persona", |d, v| d.persona_id = v, persona_set)}
                    </div>
                </Field>
                <Field label="Preset override" hint="Used for chats with this character." group=true>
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
    tags: RwSignal<Vec<String>>,
}

fn greeting_list(f: &CharacterFields) -> Vec<String> {
    (!f.first_mes.is_empty() || !f.alternate_greetings.is_empty())
        .then(|| f.first_mes.clone())
        .into_iter()
        .chain(f.alternate_greetings.iter().cloned())
        .collect()
}

/// Tags typed or pasted at once: separated by commas.
fn split_tags(text: &str) -> Vec<String> {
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
            tags: RwSignal::new(f.tags.clone()),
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
            tags: self.tags.get(),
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
        if self.tags.try_with_untracked(|t| *t != f.tags).unwrap_or(false) {
            let _ = self.tags.try_set(f.tags.clone());
        }
    }
}

/// What the Card tab edits: the card's fields, and which avatar.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct CardEdit {
    #[serde(flatten)]
    fields: CharacterFields,
    avatar: Option<String>,
}

/// The avatar, in the card's form.
#[derive(Clone, Copy)]
struct AvatarField {
    name: Signal<String>,
    url: Signal<Option<String>>,
    on_file: Callback<web_sys::File>,
}

/// The card's fields that go into prompts, in the form's order.
const PROMPT_FIELDS: [&str; 6] = [
    "Description",
    "Personality",
    "Scenario",
    "Example dialogue",
    "System prompt",
    "Post-history instructions",
];
/// Those sent with every reply: not the example dialogue (or a greeting),
/// which make way for the chat as it grows.
const PERMANENT_FIELDS: [usize; 5] = [0, 1, 2, 4, 5];
const TOTALS_HINT: &str = "Total: the fields that go into prompts, with the first greeting. \
Permanent: those sent with every reply; example dialogue and the greeting make way for the chat as it grows.";

/// What renaming a character needs: which it is, and how many of the
/// user's chats are with it.
#[derive(Clone, Copy)]
struct Rename {
    id: Uuid,
    chats: Signal<usize>,
}

/// Rename a character. Messages store the name they were written with, so
/// this offers to change it in the chats too (SillyTavern asks the same
/// after a rename). The nickname isn't stored in messages: it only changes
/// what `{{char}}` says from then on, so it's edited in place.
#[component]
fn RenameDialog(
    rename: Rename,
    current: RwSignal<String>,
    on_close: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let Rename { id, chats } = rename;
    let draft = RwSignal::new(current.get_untracked());
    let in_chats = RwSignal::new(true);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let saves = expect_context::<Socket>().saves;
    let unchanged =
        move || draft.with(|d| d.trim().is_empty() || d.trim() == current.with(|c| c.trim().to_owned()));
    let submit = move || {
        if unchanged() || busy.get_untracked() {
            return;
        }
        busy.set(true);
        let name = draft.get_untracked().trim().to_owned();
        let in_chats = in_chats.get_untracked() && chats.get_untracked() > 0;
        spawn_local(async move {
            // Edits waiting to be saved go first, so they don't meet the new
            // name as a conflict.
            let result = match saves.flush_all().await {
                Ok(()) => api::rename_character(id, &RenameCharacter { name, in_chats }).await,
                Err(e) => Err(e),
            };
            match result {
                // The editor takes the new name from the server, like any
                // change made elsewhere.
                Ok(_) => on_close(),
                Err(e) => {
                    error.set(Some(e));
                    busy.set(false);
                }
            }
        });
    };
    let input = NodeRef::<leptos::html::Input>::new();
    Effect::new(move || {
        if let Some(el) = input.get() {
            let _ = el.focus();
            el.select();
        }
    });
    view! {
        <Modal title="Rename character" on_close>
            <form class="stack" on:submit=move |ev| {
                ev.prevent_default();
                submit();
            }>
                <Field label="Name">
                    <input node_ref=input bind:value=draft required aria-label="New name" />
                </Field>
                <Show when={move || chats.get() > 0}>
                    <label class="inline">
                        <input type="checkbox" bind:checked=in_chats />
                        {move || match chats.get() {
                            1 => "Also rename it in your chat with this character".to_owned(),
                            n => format!("Also rename it in your {n} chats with this character"),
                        }}
                    </label>
                    <p class="muted small">
                        {move || if in_chats.get() {
                            "Its past messages will show the new name."
                        } else {
                            "Its past messages keep the name they were written with."
                        }}
                    </p>
                </Show>
                {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
                <div class="page-actions">
                    <button type="button" class="secondary" on:click=move |_| on_close()>"Cancel"</button>
                    <button type="submit" disabled=move || unchanged() || busy.get()>
                        {move || if busy.get() { "Renaming…" } else { "Rename" }}
                    </button>
                </div>
            </form>
        </Modal>
    }
}

#[component]
fn CharacterForm(
    form: FormState,
    /// For a character that exists: its avatar, to change.
    #[prop(optional)]
    avatar: Option<AvatarField>,
    /// For a character that exists: its name changes through [`RenameDialog`].
    #[prop(optional)]
    rename: Option<Rename>,
) -> impl IntoView {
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

    // Tokens of each field as it goes into a prompt (macros filled in): the
    // fields in `PROMPT_FIELDS` order, then each greeting.
    let fields = [description, personality, scenario, mes_example, system_prompt, post_history];
    let counted = token_counts(move || TokensRequest {
        texts: fields.iter().map(|f| f.get()).chain(greeting_list.get()).collect(),
        character: Some(form.read()),
    });
    // The count of `text`, if it isn't empty and has been counted, wherever
    // it was; else, while it's counted again, as text `i` last was.
    let count_of = move |i: Option<usize>, text: String| {
        if text.trim().is_empty() {
            return None;
        }
        counted.with(|c| {
            let c = c.as_ref()?;
            let at = c.texts.iter().position(|t| *t == text).or(i)?;
            c.counts.counts.get(at).map(|n| c.label(*n))
        })
    };
    let badge = move |i: usize| {
        // `Field` builds its badge once: the count inside follows the text.
        ViewFn::from(move || {
            move || {
                let text = fields[i].get();
                count_of(Some(i), text).map(|t| view! { <span class="tag tokens">{t}</span> })
            }
        })
    };
    let totals = move || {
        counted.with(|c| {
            let c = c.as_ref()?;
            let n = |i: usize| c.counts.counts.get(i).copied().unwrap_or(0);
            let permanent = PERMANENT_FIELDS.iter().map(|i| n(*i)).sum::<usize>();
            let first_greeting = n(PROMPT_FIELDS.len());
            let total = (0..PROMPT_FIELDS.len()).map(n).sum::<usize>() + first_greeting;
            Some(view! {
                <p class="token-totals small" title=TOTALS_HINT>
                    <strong>{format!("Total: {}", c.label(total))}</strong>
                    <span class="muted">{format!(" · Permanent: {}", c.label(permanent))}</span>
                </p>
            })
        })
    };

    let area = move |i: usize, hint: &'static str, rows: u32| {
        let value = fields[i];
        view! {
            <Field label=PROMPT_FIELDS[i] hint badge=badge(i)>
                <textarea class="fold-empty" placeholder=" " bind:value=value rows=rows></textarea>
            </Field>
        }
    };

    // One greeting at a time, as a message's swipes are; the list has them all.
    let at = RwSignal::new(0_usize);
    let listing = RwSignal::new(false);
    let greetings = move || greeting_list.with(Vec::len);
    // Back within the list when it gets shorter.
    Effect::new(move |_| {
        let last = greetings().saturating_sub(1);
        if at.get_untracked() > last {
            at.set(last);
        }
    });
    let greeting = move || greeting_list.with(|a| a.get(at.get()).cloned().unwrap_or_default());
    // With none yet, typing makes the first.
    let on_greeting = move |ev: leptos::ev::Event| {
        let v = event_target_value(&ev);
        let i = at.get_untracked();
        greeting_list.update(|a| match a.get_mut(i) {
            Some(s) => *s = v,
            None => a.push(v),
        });
    };
    // The shown greeting's tokens; while it's counted again (typed in), as
    // they last were, but not another greeting's: none just after going to
    // another, until it's counted.
    let last_count = StoredValue::new(None::<(usize, String)>);
    let greeting_tokens = move || {
        let i = at.get();
        if let Some(t) = count_of(None, greeting()) {
            last_count.set_value(Some((i, t.clone())));
            return Some(t);
        }
        let text = greeting();
        last_count.with_value(|l| {
            l.as_ref().filter(|(j, _)| *j == i && !text.trim().is_empty()).map(|(_, t)| t.clone())
        })
    };
    let greeting_nav = ViewFn::from(move || {
        view! {
            <div class="swipes">
                <button type="button" class="icon" title="Previous greeting" disabled=move || at.get() == 0
                    on:click=move |_| at.update(|i| *i = i.saturating_sub(1))>
                    <Icon icon=Ic::Back />
                </button>
                <button type="button" class="swipe-count" title="All greetings" on:click=move |_| listing.set(true)>
                    {move || format!("{}/{}", at.get() + 1, greetings().max(1))}
                </button>
                <button type="button" class="icon" title="Next greeting" disabled={move || at.get() + 1 >= greetings()}
                    on:click=move |_| at.update(|i| *i += 1)>
                    <Icon icon=Ic::Forward />
                </button>
                <button type="button" class="icon" title="Add a greeting"
                    on:click=move |_| {
                        greeting_list.update(|a| a.push(String::new()));
                        at.set(greetings() - 1);
                    }>
                    <Icon icon=Ic::Plus />
                </button>
            </div>
            {move || greeting_tokens().map(|t| view! { <span class="tag tokens">{t}</span> })}
        }
    });

    let avatar_field = avatar.map(|a| {
        view! {
            <Field label="Avatar" group=true>
                <div class="row">
                    {move || view! { <Avatar name=a.name.get() url=a.url.get() /> }}
                    <label class="button secondary">
                        {move || if a.url.with(Option::is_some) { "Change avatar" } else { "Add an avatar" }}
                        <input type="file" accept="image/*" hidden on:change=move |ev| {
                            if let Some(file) = chosen_file(&ev) {
                                a.on_file.run(file);
                            }
                        } />
                    </label>
                </div>
            </Field>
        }
    });
    view! {
        <div class="card stack">
            {totals}
            {avatar_field}
            <div class="fields two">
                {match rename {
                    None => view! { <Field label="Name"><input bind:value=name required /></Field> }.into_any(),
                    Some(r) => {
                        let open = RwSignal::new(false);
                        view! {
                            <Field label="Name">
                                <div class="row">
                                    <input class="grow" prop:value=name readonly title="Use Rename to change it" on:click=move |_| open.set(true) />
                                    <button type="button" class="secondary" on:click=move |_| open.set(true)>"Rename…"</button>
                                </div>
                                <Show when=move || open.get()>
                                    <RenameDialog rename=r current=name on_close=move || open.set(false) />
                                </Show>
                            </Field>
                        }
                        .into_any()
                    }
                }}
                <Field label="Nickname" hint="Used for `{{char}}` instead of the name, if set.">
                    <input bind:value=nickname />
                </Field>
            </div>
            {area(0, "", 8)}
            {area(1, "", 3)}
            {area(2, "", 3)}
            <Field label="Greetings" group=true class="greetings" badge=greeting_nav>
                <textarea class="fold-empty" placeholder=" " rows=4
                    aria-label=move || if at.get() == 0 { "First greeting".to_owned() } else { format!("Greeting {}", at.get() + 1) }
                    prop:value=greeting on:input=on_greeting></textarea>
            </Field>
            <Show when=move || listing.get()>
                <GreetingList list=greeting_list at on_close=move || listing.set(false) />
            </Show>
            {area(3, "Start each example with `<START>`. They're left out, last first, when the chat needs the room.", 6)}
            {area(4, "Replaces the preset's main prompt. Write `{{original}}` where its text should go.", 3)}
            {area(5, "Replaces the preset's post-history instructions. Write `{{original}}` where its text should go.", 3)}
            <Field label="Creator's notes" hint="Shown to users, never sent to the model.">
                <textarea class="fold-empty" placeholder=" " bind:value=creator_notes rows=3></textarea>
            </Field>
            <div class="fields">
                <Field label="Creator"><input bind:value=creator /></Field>
                <Field label="Version"><input bind:value=version /></Field>
                <Field label="Tags" group=true class="wide">
                    <ListInput items=tags on_change=move |t| tags.set(t) noun="tag" split=split_tags />
                </Field>
            </div>
        </div>
    }
}

/// Every greeting: to read, reorder, pick to edit, add or delete.
#[component]
fn GreetingList(
    list: RwSignal<Vec<String>>,
    at: RwSignal<usize>,
    on_close: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    // Moved, the one being edited stays so.
    let swap = move |i: usize, j: usize| {
        list.update(|a| a.swap(i, j));
        at.update(|k| {
            if *k == i {
                *k = j;
            } else if *k == j {
                *k = i;
            }
        });
    };
    let remove = move |i: usize| {
        list.update(|a| {
            if i < a.len() {
                a.remove(i);
            }
        });
        at.update(|k| {
            if *k > i {
                *k -= 1;
            }
        });
    };
    let rows = move || {
        let all = list.get();
        let count = all.len();
        all.into_iter()
            .enumerate()
            .map(|(i, text)| {
                let editing = i == at.get();
                let empty = text.trim().is_empty();
                view! {
                    <li class="swipe-item" class:shown=editing>
                        <div class="swipe-head">
                            <span class="swipe-title">
                                <strong>{if i == 0 { "First greeting".to_owned() } else { format!("Greeting {}", i + 1) }}</strong>
                                {editing.then(|| view! { <span class="tag">"editing"</span> })}
                            </span>
                            <span class="swipe-actions">
                                <button type="button" class="icon" title="Edit this greeting" disabled=editing
                                    on:click=move |_| {
                                        at.set(i);
                                        on_close();
                                    }>
                                    <Icon icon=Ic::Check />
                                </button>
                                <button type="button" class="icon" title="Move up" disabled=i == 0 on:click=move |_| swap(i, i - 1)>
                                    <Icon icon=Ic::Up />
                                </button>
                                <button type="button" class="icon" title="Move down" disabled=i + 1 == count on:click=move |_| swap(i, i + 1)>
                                    <Icon icon=Ic::Down />
                                </button>
                                <button type="button" class="icon" title="Delete this greeting"
                                    on:click=move |_| if empty {
                                        remove(i);
                                    } else {
                                        confirm("Delete this greeting?", Yes::Danger("Delete"), move || remove(i));
                                    }>
                                    <Icon icon=Ic::Trash />
                                </button>
                            </span>
                        </div>
                        // Roughly past the height it's cut to: fade it out.
                        <div class="swipe-text" class:long={text.len() > 420 || text.lines().count() > 6}>
                            {if empty {
                                view! { <p class="muted">"(empty)"</p> }.into_any()
                            } else {
                                view! { <div class="text" inner_html=to_html(&text, MESSAGES)></div> }.into_any()
                            }}
                        </div>
                    </li>
                }
            })
            .collect_view()
    };
    view! {
        <Modal title="Greetings" class="wide" on_close>
            {move || (list.with(Vec::is_empty)).then(|| view! { <p class="muted">"No greetings yet."</p> })}
            <ul class="swipe-items">{rows}</ul>
            <div class="row">
                <button type="button" class="secondary" title="Add an empty greeting at the end, and edit it"
                    on:click=move |_| {
                        list.update(|a| a.push(String::new()));
                        at.set(list.with_untracked(Vec::len) - 1);
                        on_close();
                    }>
                    <Icon icon=Ic::Plus />
                    "New greeting"
                </button>
            </div>
        </Modal>
    }
}
