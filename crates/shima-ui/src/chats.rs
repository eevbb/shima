//! The home page: recent chats, and starting new ones.

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::NavigateOptions;
use leptos_router::hooks::use_navigate;
use shima_protocol::characters::CharacterSummary;
use shima_protocol::chat::{ChatSummary, NewChat};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::socket::Socket;
use crate::ui::{Actions, Ic, Icon, PageHeader};
use crate::util::{ago, chosen_file, confirm, initial, when};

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

/// A chat's picture: its character's, wherever the chat is shown.
pub fn chat_avatar(chat: &ChatSummary) -> Option<String> {
    Some(api::avatar_url(chat.character_id?, chat.character_avatar?))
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
pub fn start_chat(
    navigate: impl Fn(&str, NavigateOptions) + 'static,
    character_id: Uuid,
    name: &str,
    error: RwSignal<Option<String>>,
) {
    let title = Some(new_chat_title(name));
    spawn_local(async move {
        match api::create_chat(&NewChat { character_id, title }).await {
            Ok(chat) => navigate(&format!("/chat/{}", chat.id), NavigateOptions::default()),
            Err(e) => error.set(Some(e)),
        }
    });
}

#[component]
pub fn ChatsPage() -> impl IntoView {
    let socket = expect_context::<Socket>();
    let chats = chat_list(socket);
    let characters = LocalResource::new(move || {
        socket.version(Resource::Characters);
        api::list_characters()
    });
    let picking = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let navigate = StoredValue::new(use_navigate());

    let import = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        spawn_local(async move {
            match api::import_chat(&file, None).await {
                Ok(chat) => navigate.get_value()(&format!("/chat/{}", chat.id), NavigateOptions::default()),
                Err(e) => error.set(Some(format!("Couldn't import {}: {e}", file.name()))),
            }
        });
    };
    let picker = move || {
        picking.get().then(|| {
            view! {
                <section class="card">
                    <div class="row">
                        <h2 class="grow">"Chat with…"</h2>
                        <button class="secondary" on:click=move |_| picking.set(false)>"Cancel"</button>
                    </div>
                    <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                        {move || characters.get().map(|r| match r {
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
                                        view! {
                                            <li>
                                                <button class="list-item" on:click=move |_| start_chat(navigate.get_value(), id, &name, error)>
                                                    <Avatar name=c.name.clone() url />
                                                    <span class="grow">
                                                        <strong>{c.name.clone()}</strong>
                                                        <span class="muted clamp">{c.preview.clone()}</span>
                                                    </span>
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

    let row = move |chat: ChatSummary, avatar: Option<String>| {
        let id = chat.id;
        let delete = move |ev: leptos::ev::MouseEvent| {
            ev.prevent_default();
            ev.stop_propagation();
            if confirm("Delete this chat? This can't be undone.") {
                spawn_local(async move {
                    if let Err(e) = api::delete_chat(id).await {
                        error.set(Some(e));
                    }
                });
            }
        };
        view! {
            <li>
                <a class="list-item" href=format!("/chat/{id}")>
                    <Avatar name=chat.character_name.clone() url=avatar />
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
                    <button on:click=move |_| picking.set(true)>"New chat"</button>
                </Actions>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            {picker}
            <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {move || {
                    chats.get().map(|r| match r {
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                        Ok(list) if list.is_empty() => view! {
                            <p class="muted center">"No chats yet. Start one with “New chat”."</p>
                        }.into_any(),
                        Ok(list) => view! {
                            <ul class="list card flush">
                                {list.into_iter().map(|chat| {
                                    let avatar = chat_avatar(&chat);
                                    row(chat, avatar)
                                }).collect_view()}
                            </ul>
                        }.into_any(),
                    })
                }}
            </Transition>
        </div>
    }
}
