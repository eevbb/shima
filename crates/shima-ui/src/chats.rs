//! The home page: recent chats, and starting new ones.

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_query_map;
use shima_protocol::characters::CharacterSummary;
use shima_protocol::chat::{CastSummary, ChatSummary, NewChat, join_names};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::dialog::{Yes, confirm};
use crate::panel::{Links, links};
use crate::socket::Socket;
use crate::ui::{Actions, Choose, Ic, Icon, Lead, PageHeader, Pick};
use crate::util::{ago, chosen_file, initial, when};

#[component]
#[allow(clippy::needless_pass_by_value)] // component props are owned
pub fn Avatar(name: String, url: Option<String>) -> impl IntoView {
    match url {
        Some(url) => view! { <img class="avatar" src=url alt="" loading="lazy" /> }.into_any(),
        None => view! { <span class="avatar placeholder">{initial(&name)}</span> }.into_any(),
    }
}

/// A character's picture, if it has one.
pub fn character_avatar(c: &CharacterSummary) -> Option<String> {
    c.has_avatar.then(|| api::avatar_url(c.id, c.updated_at))
}

/// A chat character's picture, if it has one.
pub fn cast_avatar(c: &CastSummary) -> Option<String> {
    Some(api::avatar_url(c.character_id, c.avatar?))
}

/// A chat's characters' pictures, overlapping: the first three, the lead
/// on top.
#[component]
pub fn CastAvatars(cast: Vec<CastSummary>) -> impl IntoView {
    let one = cast.len() == 1;
    let avatars = cast.into_iter().take(3).map(|c| {
        let url = cast_avatar(&c);
        view! { <Avatar name=c.name url /> }
    });
    if one {
        return avatars.collect_view().into_any();
    }
    view! { <span class="avatars">{avatars.collect_view()}</span> }.into_any()
}

/// Chat summaries, kept current: they show their character's name and
/// picture, so they change when a character does.
pub fn chat_list(socket: Socket) -> LocalResource<Result<Vec<ChatSummary>, String>> {
    LocalResource::new(move || {
        socket.version(Resource::Chats);
        socket.version(Resource::Characters);
        api::list_chats()
    })
}

/// Characters, the most recently active first: the last change to one of
/// its chats, or to the character itself, whichever is later.
pub fn by_activity(mut characters: Vec<CharacterSummary>, chats: &[ChatSummary]) -> Vec<CharacterSummary> {
    let mut last = std::collections::HashMap::new();
    for chat in chats {
        for c in &chat.cast {
            let at = last.entry(c.character_id).or_insert(0);
            *at = chat.updated_at.max(*at);
        }
    }
    let active = |c: &CharacterSummary| last.get(&c.id).copied().unwrap_or(0).max(c.updated_at);
    characters.sort_by(|a, b| {
        active(b).cmp(&active(a)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    characters
}

/// Where the chats list is, showing only `character`'s chats if given.
pub fn chats_href(character: Option<Uuid>) -> String {
    character.map_or_else(|| "/".to_owned(), |id| format!("/?character={id}"))
}

/// A new chat's title: "2026/12/14 18:05:09 - Chat with Aki", in local time
/// (so chats with one character sort by when they started).
pub fn new_chat_title(name: &str) -> String {
    let d = js_sys::Date::new_0();
    format!(
        "{}/{:02}/{:02} {:02}:{:02}:{:02} - Chat with {name}",
        d.get_full_year(),
        d.get_month() + 1,
        d.get_date(),
        d.get_hours(),
        d.get_minutes(),
        d.get_seconds()
    )
}

/// Start a chat with a character and open it.
pub fn start_chat(links: Links, character_id: Uuid, name: &str, error: RwSignal<Option<String>>) {
    start_group_chat(links, vec![character_id], name, error);
}

/// Start a chat with these characters (the first leads), named for them,
/// and open it.
pub fn start_group_chat(links: Links, characters: Vec<Uuid>, names: &str, error: RwSignal<Option<String>>) {
    let title = Some(new_chat_title(names));
    spawn_local(async move {
        match api::create_chat(&NewChat { characters, title }).await {
            Ok(chat) => links.go_chat(chat.id),
            Err(e) => error.set(Some(e)),
        }
    });
}

#[component]
pub fn ChatsPage() -> impl IntoView {
    let socket = expect_context::<Socket>();
    let chats = chat_list(socket);
    let character_list = LocalResource::new(move || {
        socket.version(Resource::Characters);
        api::list_characters()
    });
    // Characters, most recently active first, for the filter and "New chat".
    let characters = move || {
        character_list
            .get()
            .map(|r| r.map(|list| by_activity(list, &chats.get().and_then(Result::ok).unwrap_or_default())))
    };
    let picking = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let links = links();
    // Picking several for a group chat, and those picked, in order.
    let grouping = RwSignal::new(false);
    let picked = RwSignal::new(Vec::<(Uuid, String)>::new());
    let open_picker = move |group: bool| {
        grouping.set(group);
        picked.set(Vec::new());
        picking.set(true);
    };
    let start_group = move |_| {
        let (ids, names): (Vec<Uuid>, Vec<String>) = picked.get_untracked().into_iter().unzip();
        start_group_chat(links, ids, &join_names(names.iter().map(String::as_str)), error);
    };
    // The filter lives in the address (`/?character=<id>`), so a chat's back
    // button and the browser's both come back to it.
    let query = use_query_map();
    let only = Memo::new(move |_| query.read().get("character").and_then(|s| Uuid::parse_str(&s).ok()));
    let filter_items = Signal::derive(move || {
        let all = Pick {
            key: String::new(),
            title: "All characters".to_owned(),
            detail: None,
            lead: Some(Lead::Icon(Ic::Chats)),
        };
        let each = characters().and_then(Result::ok).unwrap_or_default().into_iter().map(|c| Pick {
            key: c.id.to_string(),
            lead: Some(Lead::Avatar { url: character_avatar(&c), name: c.name.clone() }),
            title: c.name,
            detail: None,
        });
        std::iter::once(all).chain(each).collect::<Vec<_>>()
    });
    let pick_filter = move |key: String| {
        let href = chats_href(Uuid::parse_str(&key).ok());
        links.replace(&href);
    };
    let name_of = move |id: Uuid| characters()?.ok()?.into_iter().find(|c| c.id == id).map(|c| c.name);
    let only_name = move || name_of(only.get()?);
    // Beside a chat: a shortcut to its character's chats.
    let open_character = expect_context::<crate::OpenChatCharacter>().0;
    let chat_character = move || {
        let id = open_character.get().filter(|_| links.close().is_some())?;
        (only.get() != Some(id)).then_some(id)
    };

    let import = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        spawn_local(async move {
            match api::import_chat(&file, None).await {
                Ok(chat) => links.go_chat(chat.id),
                Err(e) => error.set(Some(format!("Couldn't import {}: {e}", file.name()))),
            }
        });
    };
    let pick_list = move || {
        picking.get().then(|| {
            view! {
                <section class="card">
                    <div class="row">
                        <h2 class="grow">{move || if grouping.get() { "Group chat with…" } else { "Chat with…" }}</h2>
                        <button class="secondary" on:click=move |_| picking.set(false)>"Cancel"</button>
                        {move || grouping.get().then(|| view! {
                            <button
                                title="The first picked leads: its greetings start the chat"
                                disabled={move || picked.with(|p| p.len() < 2)}
                                on:click=start_group
                            >
                                "Start"
                            </button>
                        })}
                    </div>
                    {move || grouping.get().then(|| view! { <p class="muted small">"Pick two or more, in the order they reply."</p> })}
                    <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                        {move || characters().map(|r| match r {
                            Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                            Ok(list) if list.is_empty() => view! {
                                <p class="muted">
                                    "No characters yet. "
                                    <a href="/characters">"Import or create one"</a>
                                    " first."
                                </p>
                            }.into_any(),
                            Ok(list) => view! {
                                <ul class="list">
                                    {list.into_iter().map(|c| {
                                        let id = c.id;
                                        let name = c.name.clone();
                                        let url = character_avatar(&c);
                                        let place = move || picked.with(|p| p.iter().position(|(x, _)| *x == id));
                                        let click = move |_| {
                                            if !grouping.get_untracked() {
                                                start_chat(links, id, &name, error);
                                            } else if place().is_some() {
                                                picked.update(|p| p.retain(|(x, _)| *x != id));
                                            } else {
                                                picked.update(|p| p.push((id, name.clone())));
                                            }
                                        };
                                        view! {
                                            <li>
                                                <button
                                                    class="list-item"
                                                    class:active=move || place().is_some()
                                                    aria-pressed=move || grouping.get().then(|| if place().is_some() { "true" } else { "false" })
                                                    on:click=click
                                                >
                                                    <Avatar name=c.name.clone() url />
                                                    <span class="grow">
                                                        <strong>{c.name.clone()}</strong>
                                                        <span class="muted clamp">{c.preview.clone()}</span>
                                                    </span>
                                                    {move || place().map(|i| view! { <span class="pick-order" title="Its place in the cast">{i + 1}</span> })}
                                                </button>
                                            </li>
                                        }
                                    }).collect_view()}
                                </ul>
                            }.into_any(),
                        })}
                    </Transition>
                </section>
            }
        })
    };

    let row = move |chat: ChatSummary| {
        let id = chat.id;
        let delete = move |ev: leptos::ev::MouseEvent| {
            ev.prevent_default();
            ev.stop_propagation();
            confirm("Delete this chat? This can't be undone.", Yes::Danger("Delete"), move || {
                spawn_local(async move {
                    if let Err(e) = api::delete_chat(id).await {
                        error.set(Some(e));
                    }
                });
            });
        };
        view! {
            <li>
                <a class="list-item" href=move || links.chat(id)>
                    <CastAvatars cast=chat.cast.clone() />
                    <span class="grow">
                        <span class="row-between">
                            <strong class="clamp">{chat.title.clone()}</strong>
                            <span class="muted small nowrap" title=when(chat.updated_at)>{let at = chat.updated_at; move || ago(at)}</span>
                        </span>
                        <span class="muted clamp">{chat.preview.clone()}</span>
                    </span>
                    <button class="icon" title="Delete chat" on:click=delete><Icon icon=Ic::Trash /></button>
                </a>
            </li>
        }
    };

    view! {
        <div class="stack narrow">
            <PageHeader>
                <h1>"Chats"</h1>
                <Actions slot>
                    <label class="button secondary" title="Import a SillyTavern chat (.jsonl); it goes with the character it names">
                        "Import"
                        <input type="file" accept=".jsonl,application/jsonl,text/plain" hidden on:change=import />
                    </label>
                    <button class="secondary" on:click=move |_| open_picker(true)>"New group chat"</button>
                    <button on:click=move |_| open_picker(false)>"New chat"</button>
                </Actions>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            {pick_list}
            <div class="row">
                <Choose
                    label="Show chats with"
                    search="Search characters"
                    none="All characters"
                    items=filter_items
                    current=Signal::derive(move || Some(only.get().map(|id| id.to_string()).unwrap_or_default()))
                    on_pick=pick_filter
                />
                {move || only.get().is_some().then(|| {
                                        view! {
                        <button class="icon" title="Show all chats" on:click=move |_| pick_filter(String::new())>
                            <Icon icon=Ic::Close />
                        </button>
                    }
                })}
                {move || chat_character().map(|id| {
                                        let name = name_of(id).unwrap_or_else(|| "this character".into());
                    view! {
                        <button class="secondary small" on:click=move |_| pick_filter(id.to_string())>
                            {format!("Only {name}")}
                        </button>
                    }
                })}
            </div>
            <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {move || {
                    chats.get().map(|r| match r {
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                        Ok(list) => {
                            let only = only.get();
                            let list: Vec<_> =
                                list.into_iter().filter(|c| only.is_none_or(|id| c.has(id))).collect();
                            if list.is_empty() {
                                let text = match only_name() {
                                    Some(name) if only.is_some() => format!("No chats with {name} yet."),
                                    _ if only.is_some() => "No chats with this character.".to_owned(),
                                    _ => "No chats yet. Start one with “New chat”.".to_owned(),
                                };
                                return view! { <p class="muted center">{text}</p> }.into_any();
                            }
                            view! {
                            <ul class="list card flush">
                                {list.into_iter().map(row).collect_view()}
                            </ul>
                            }.into_any()
                        }
                    })
                }}
            </Transition>
        </div>
    }
}
