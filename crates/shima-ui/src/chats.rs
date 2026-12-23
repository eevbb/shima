//! The home page: recent chats, and starting new ones.

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_query_map;
use shima_protocol::characters::CharacterSummary;
use shima_protocol::chat::{CastSummary, ChatSummary, NewChat};
use shima_protocol::pictures;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::dialog::{Yes, confirm};
use crate::layout::SquareAvatars;
use crate::list::{ListBar, Listing, Pager, Sort, matches, no_match};
use crate::panel::{Links, links};
use crate::socket::Socket;
use crate::ui::{Actions, Choose, Ic, Icon, Lead, PageHeader, Pick};
use crate::util::{ago, chosen_file, initial, when};

/// A character's or persona's picture, small: the browser takes the size
/// closest to the one it's shown at (`shima_protocol::pictures`), so it has
/// next to nothing to scale. Safari doesn't know `sizes="auto"` and takes
/// the one for 160px everywhere.
#[component]
#[allow(clippy::needless_pass_by_value)] // component props are owned
pub fn Avatar(name: String, url: Option<String>) -> impl IntoView {
    match url {
        Some(url) => {
            let square = use_context::<SquareAvatars>();
            let of = url.clone();
            let srcset = move || pictures::srcset(&of, square.is_some_and(|s| s.0.get()));
            view! { <img class="avatar" loading="lazy" sizes="auto, 160px" srcset=srcset src=url alt="" /> }
                .into_any()
        }
        None => view! { <span class="avatar placeholder">{initial(&name)}</span> }.into_any(),
    }
}

/// A picture that, clicked, is shown bigger over the page.
#[component]
#[allow(clippy::needless_pass_by_value)] // component props are owned
pub fn ShownAvatar(name: String, url: Option<String>) -> impl IntoView {
    let Some(url) = url else { return view! { <Avatar name url=None /> }.into_any() };
    let viewing = RwSignal::new(None::<usize>);
    let gallery = StoredValue::new(vec![(url.clone(), name.clone())]);
    view! {
        <button type="button" class="avatar-button" title="See the avatar bigger"
            on:click=move |ev| {
                ev.stop_propagation();
                viewing.set(Some(0));
            }>
            <Avatar name url=Some(url) />
        </button>
        {move || viewing.get().is_some().then(|| view! { <crate::attachments::Viewer gallery viewing /> })}
    }
    .into_any()
}

/// Several characters' avatars, overlapping, which clicked are shown
/// bigger, one at a time.
#[component]
#[allow(clippy::needless_pass_by_value)] // component props are owned
pub fn ShownAvatars(list: Vec<(String, Option<String>)>) -> impl IntoView {
    let gallery: Vec<(String, String)> =
        list.iter().filter_map(|(name, url)| Some((url.clone()?, name.clone()))).collect();
    if gallery.is_empty() {
        return crate::cast::stacked(list);
    }
    let viewing = RwSignal::new(None::<usize>);
    let gallery = StoredValue::new(gallery);
    view! {
        <button type="button" class="avatar-button" title="See their avatars bigger"
            on:click=move |ev| {
                ev.stop_propagation();
                viewing.set(Some(0));
            }>
            {crate::cast::stacked(list)}
        </button>
        {move || viewing.get().is_some().then(|| view! { <crate::attachments::Viewer gallery viewing /> })}
    }
    .into_any()
}

/// A character's picture, if it has one.
pub fn character_avatar(c: &CharacterSummary) -> Option<String> {
    c.has_avatar.then(|| api::avatar_url(c.id, c.updated_at))
}

/// A chat character's picture, if it has one: the chat's own for it, or
/// else the character's.
pub fn cast_avatar(chat: Uuid, c: &CastSummary) -> Option<String> {
    match &c.picture {
        Some(file) => Some(api::chat_picture_url(chat, file)),
        None => Some(api::avatar_url(c.character_id, c.avatar?)),
    }
}

/// A chat's characters' pictures, overlapping: the first three, the lead
/// on top.
#[component]
pub fn CastAvatars(chat: Uuid, cast: Vec<CastSummary>) -> impl IntoView {
    crate::cast::stacked(
        cast.into_iter()
            .map(|c| {
                let url = cast_avatar(chat, &c);
                (c.name, url)
            })
            .collect(),
    )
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

const CHAT_SORTS: &[Sort] = &[("active", "Last active"), ("new", "Newest"), ("title", "Title")];

/// Where the chats list is, showing only `character`'s chats if given.
pub fn chats_href(character: Option<Uuid>) -> String {
    character.map_or_else(|| "/".to_owned(), |id| format!("/?character={id}"))
}

/// A new chat's title: when it was started, "2026/12/14 18:05:09" in local
/// time.
pub fn new_chat_title() -> String {
    let d = js_sys::Date::new_0();
    format!(
        "{}/{:02}/{:02} {:02}:{:02}:{:02}",
        d.get_full_year(),
        d.get_month() + 1,
        d.get_date(),
        d.get_hours(),
        d.get_minutes(),
        d.get_seconds()
    )
}

/// Start a chat with these characters (the first leads) and open it.
pub fn start_chat(links: Links, characters: Vec<Uuid>, error: RwSignal<Option<String>>) {
    let title = Some(new_chat_title());
    spawn_local(async move {
        match api::create_chat(&NewChat { characters, title }).await {
            Ok(chat) => links.go_new_chat(chat.id),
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
    let listing = Listing::new("chats", CHAT_SORTS, 100);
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
                    <CastAvatars chat=id cast=chat.cast.clone() />
                    <span class="grow">
                        <span class="row-between">
                            <span class="clamp chat-row-title">
                                <strong>{chat.names()}</strong>
                                <span class="muted">{chat.title.clone()}</span>
                            </span>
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
            {move || picking.get().then(|| view! {
                <NewChatPanel
                    characters=Signal::derive(characters)
                    error
                    on_close=Callback::new(move |()| picking.set(false))
                />
            })}
            // Out of the way while a chat is being started.
            <div class="stack" style:display=move || if picking.get() { "none" } else { "" }>
            <ListBar listing what="chats">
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
            </ListBar>
            <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {move || {
                    chats.get().map(|r| match r {
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                        Ok(list) => {
                            let only = only.get();
                            let mut list: Vec<_> =
                                list.into_iter().filter(|c| only.is_none_or(|id| c.has(id))).collect();
                            let q = listing.query.get();
                            if !list.is_empty() && !q.is_empty() {
                                list.retain(|c| {
                                    let names = c.cast.iter().map(|m| m.name.as_str());
                                    matches(&q, names.chain([c.title.as_str(), c.preview.as_str()]))
                                });
                                if list.is_empty() {
                                    return no_match(listing).into_any();
                                }
                            }
                            match listing.sort() {
                                "new" => list.sort_by_key(|c| std::cmp::Reverse(c.created_at)),
                                "title" => list.sort_by_cached_key(|c| c.title.to_lowercase()),
                                _ => list.sort_by_key(|c| std::cmp::Reverse(c.updated_at)),
                            }
                            if list.is_empty() {
                                let text = match only_name() {
                                    Some(name) if only.is_some() => format!("No chats with {name} yet."),
                                    _ if only.is_some() => "No chats with this character.".to_owned(),
                                    _ => "No chats yet. Start one with “New chat”.".to_owned(),
                                };
                                return view! { <p class="muted center">{text}</p> }.into_any();
                            }
                            let (shown, total) = listing.page(list);
                            view! {
                                <ul class="list card flush">
                                    {shown.into_iter().map(row).collect_view()}
                                </ul>
                                <Pager listing total />
                            }.into_any()
                        }
                    })
                }}
            </Transition>
            </div>
        </div>
    }
}

/// How the characters to start a chat with can be ordered.
const NEW_CHAT_SORTS: &[Sort] = &[("active", "Last active"), ("name", "Name")];

/// Starting a chat: the characters to pick from, one or more. The first
/// picked leads.
#[component]
fn NewChatPanel(
    /// Most recently active first.
    characters: Signal<Option<Result<Vec<CharacterSummary>, String>>>,
    error: RwSignal<Option<String>>,
    on_close: Callback<()>,
) -> impl IntoView {
    let links = links();
    let listing = Listing::local("new-chat", NEW_CHAT_SORTS, 50);
    let picked = RwSignal::new(Vec::<Uuid>::new());
    let toggle = move |id: Uuid| {
        picked.update(|p| match p.iter().position(|x| *x == id) {
            Some(i) => {
                p.remove(i);
            }
            None => p.push(id),
        });
    };
    let picked_names = move || {
        let list = characters.get().and_then(Result::ok).unwrap_or_default();
        picked
            .get()
            .iter()
            .filter_map(|id| list.iter().find(|c| c.id == *id).map(|c| c.name.clone()))
            .collect::<Vec<_>>()
    };
    let summary = move || match picked_names().as_slice() {
        [] => "Pick one or more characters.".to_owned(),
        [one] => format!("With {one}."),
        [lead, rest @ ..] => format!("With {lead} (leads), {}.", rest.join(", ")),
    };
    let row = move |c: CharacterSummary| {
        let id = c.id;
        let on = move || picked.with(|p| p.contains(&id));
        let url = character_avatar(&c);
        view! {
            <li>
                <button class="list-item" class:picked=on aria-pressed=move || on().to_string() on:click=move |_| toggle(id)>
                    <span class="check" class:on=on>{move || on().then(|| view! { <Icon icon=Ic::Check /> })}</span>
                    <Avatar name=c.name.clone() url />
                    <span class="grow">
                        <strong>{c.name.clone()}</strong>
                        <span class="muted clamp">{c.preview.clone()}</span>
                    </span>
                </button>
            </li>
        }
    };
    view! {
        <section class="card stack new-chat">
            <h2>"New chat"</h2>
            <ListBar listing what="characters" />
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
                    Ok(mut list) => {
                        if listing.sort() == "name" {
                            list.sort_by_cached_key(|c| c.name.to_lowercase());
                        }
                        listing.search(&mut list, |c| {
                            [c.name.clone(), c.creator.clone()].into_iter().chain(c.tags.iter().cloned()).collect()
                        });
                        if list.is_empty() {
                            return no_match(listing).into_any();
                        }
                        let (shown, total) = listing.page(list);
                        view! {
                            <ul class="list">{shown.into_iter().map(row).collect_view()}</ul>
                            <Pager listing total />
                        }.into_any()
                    }
                })}
            </Transition>
            <div class="row new-chat-go">
                <span class="grow muted small">{summary}</span>
                <button class="secondary" on:click=move |_| on_close.run(())>"Cancel"</button>
                <button
                    disabled=move || picked.with(Vec::is_empty)
                    on:click=move |_| start_chat(links, picked.get_untracked(), error)
                >"Start chat"</button>
            </div>
        </section>
    }
}
