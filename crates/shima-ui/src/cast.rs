//! A chat's cast: who's in it, in what order, and who replies.

use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::chat::{CastMember, ChatCommand, NewChat, ReplyMode, join_names};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::chats::{Avatar, by_activity, character_avatar, chat_list, new_chat_title};
use crate::panel::links;
use crate::socket::Socket;
use crate::ui::{Ic, Icon, Lead, NumberField, Pick, Reorder, SearchList, num};

/// A character in a chat, as shown.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub id: Uuid,
    pub name: String,
    pub picture: Option<String>,
    pub muted: bool,
    pub chance: u8,
}

impl Member {
    fn cast(&self) -> CastMember {
        CastMember { character_id: self.id, muted: self.muted, chance: self.chance }
    }
}

/// A whole percentage.
fn percent(s: &str) -> Result<u8, ()> {
    num::req::<u8>(s).and_then(|n| if n <= 100 { Ok(n) } else { Err(()) })
}

/// Pictures overlapping, the first on top; one alone as it is.
pub fn stacked(list: Vec<(String, Option<String>)>) -> AnyView {
    let count = list.len().min(3);
    let avatars = list.into_iter().take(3).map(|(name, url)| view! { <Avatar name url /> });
    if count == 1 {
        return avatars.collect_view().into_any();
    }
    view! { <span class="avatars" style:--count=count.to_string()>{avatars.collect_view()}</span> }.into_any()
}

/// The cast, to change: who's in it and in what order (the first leads),
/// who replies on their own and how likely, and a reply from one now.
#[component]
pub fn CastEditor(
    #[prop(into)] members: Signal<Vec<Member>>,
    /// How the cast replies.
    #[prop(into)]
    replies: Signal<ReplyMode>,
    run: Callback<ChatCommand>,
    /// A reply is being written.
    #[prop(into)]
    busy: Signal<bool>,
    error: RwSignal<Option<String>>,
) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let links = links();
    let reorder = Reorder::new();
    let group = move || members.with(|m| m.len() > 1);
    let set = move |change: &dyn Fn(&mut Vec<CastMember>)| {
        let mut cast: Vec<CastMember> = members.with_untracked(|m| m.iter().map(Member::cast).collect());
        change(&mut cast);
        run.run(ChatCommand::SetCast { cast });
    };
    let edit = move |id: Uuid, change: fn(&mut CastMember, u8), value: u8| {
        set(&|cast| {
            if let Some(m) = cast.iter_mut().find(|m| m.character_id == id) {
                change(m, value);
            }
        });
    };
    let reorder_to = move |order: Vec<Uuid>| {
        set(&|cast| cast.sort_by_key(|m| order.iter().position(|id| *id == m.character_id)));
    };

    // Adding: every character not in it yet, the most recently active first.
    let characters = LocalResource::new(move || {
        socket.version(Resource::Characters);
        api::list_characters()
    });
    let chats = chat_list(socket);
    let adding = RwSignal::new(false);
    let root = NodeRef::<leptos::html::Div>::new();
    let options = Signal::derive(move || {
        let list = characters.get().and_then(Result::ok).unwrap_or_default();
        let list = by_activity(list, &chats.get().and_then(Result::ok).unwrap_or_default());
        list.into_iter()
            .filter(|c| !members.with(|m| m.iter().any(|m| m.id == c.id)))
            .map(|c| Pick {
                key: c.id.to_string(),
                lead: Some(Lead::Avatar { url: character_avatar(&c), name: c.name.clone() }),
                title: c.name,
                detail: None,
            })
            .collect::<Vec<_>>()
    });
    let add = move |key: String| {
        if let Ok(id) = Uuid::parse_str(&key) {
            set(&|cast| cast.push(CastMember::new(id)));
        }
        adding.set(false);
    };
    let all_muted = move || members.with(|m| m.iter().all(|m| m.muted));
    let mute_all = move |muted: bool| {
        set(&|cast| {
            for m in cast.iter_mut() {
                m.muted = muted;
            }
        });
    };
    let new_chat = move |_| {
        let (characters, names): (Vec<Uuid>, Vec<String>) =
            members.with_untracked(|m| m.iter().map(|m| (m.id, m.name.clone())).unzip());
        let title = Some(new_chat_title(&join_names(names.iter().map(String::as_str))));
        spawn_local(async move {
            match api::create_chat(&NewChat { characters, title }).await {
                Ok(chat) => links.go_chat(chat.id),
                Err(e) => error.set(Some(e)),
            }
        });
    };

    // On a phone the panel covers the chat: closed, to see the reply.
    let reply_now = move |id: Uuid| {
        run.run(ChatCommand::Generate { reply_as: Some(id) });
        if crate::util::narrow_screen()
            && let Some(chat) = links.close()
        {
            links.go(&chat);
        }
    };
    let row = move |(place, m): (usize, Member)| {
        let id = m.id;
        let name = m.name.clone();
        let moving = reorder.is_moving(place);
        let chance = m.chance;
        view! {
            <li class="cast-member" class:muted=m.muted class:moving=moving data-sort=place.to_string()>
                {move || if group() { reorder.grip(place, reorder_to).into_any() } else { Reorder::no_grip().into_any() }}
                <Avatar name=m.name.clone() url=m.picture.clone() />
                <div class="grow stack tight">
                    <div class="row">
                        <a class="clamp" href=links.to(&format!("/characters/{id}"))>{m.name.clone()}</a>
                        {(place == 0 && group()).then(|| view! { <span class="tag" title="Its greetings start new chats, and its choices are the chat's">"lead"</span> })}
                    </div>
                    <div class="cast-controls">
                        {group().then(|| view! {
                            <label class="cast-chance" title="How likely it is to reply to a message">
                                <NumberField
                                    value=Signal::derive(move || chance)
                                    format=num::show
                                    parse=percent
                                    on_change=move |n: u8| edit(id, |m, n| m.chance = n, n)
                                    class="chance"
                                />
                                "% chance"
                            </label>
                            <button
                                class="secondary small"
                                class:active=m.muted
                                aria-pressed=if m.muted { "true" } else { "false" }
                                title=if m.muted { "Muted: it replies only when asked. Click to unmute." } else { "Mute: it replies only when asked" }
                                on:click=move |_| edit(id, |m, _| m.muted = !m.muted, 0)
                            >
                                {if m.muted { "Muted" } else { "Mute" }}
                            </button>
                        })}
                        <button
                            class="secondary small"
                            title=format!("{name} replies now")
                            disabled=busy
                            on:click=move |_| reply_now(id)
                        >
                            "Reply now"
                        </button>
                    </div>
                </div>
                {group().then(|| view! {
                    <button class="icon" title="Take out of the chat" on:click=move |_| set(&|cast| cast.retain(|m| m.character_id != id))>
                        <Icon icon=Ic::Close />
                    </button>
                })}
            </li>
        }
    };

    let modes = [
        (ReplyMode::EachCharacter, "One each", "Each character replies in a message of its own"),
        (
            ReplyMode::AllInOne,
            "All in one",
            "One message has every reply, written from all their cards at once",
        ),
    ];
    view! {
        <div class="stack tight cast-editor">
            {move || group().then(|| view! {
                <div class="row cast-replies">
                    <span class="grow">"Replies"</span>
                    <div class="segmented" role="group" aria-label="Replies">
                        {modes.map(|(mode, text, hint)| view! {
                            <button type="button" class="small" title=hint
                                aria-pressed=move || (replies.get() == mode).to_string()
                                on:click=move |_| run.run(ChatCommand::SetReplyMode { mode })>{text}</button>
                        })}
                    </div>
                </div>
            })}
            <ul class="cast-list" node_ref=reorder.list()>
                {move || reorder.arrange(members.get(), |m| m.id).into_iter().map(row).collect_view()}
            </ul>
            <div class="row wrap cast-add" node_ref=root>
                <button class="secondary small" class:active=adding on:click=move |_| adding.update(|v| *v = !*v)>
                    <Icon icon=Ic::Plus />
                    "Add a character"
                </button>
                {move || group().then(|| view! {
                    {move || if all_muted() {
                        view! { <button class="secondary small" on:click=move |_| mute_all(false)>"Unmute all"</button> }.into_any()
                    } else {
                        view! { <button class="secondary small" on:click=move |_| mute_all(true)>"Mute all"</button> }.into_any()
                    }}
                    <button class="secondary small" on:click=new_chat>"New chat with this cast"</button>
                })}
                {move || adding.get().then(|| view! {
                    <SearchList
                        options
                        placeholder="Search characters"
                        limit=8
                        within=root
                        empty=Signal::derive(|| "Every character is in this chat already.".to_owned())
                        on_pick=add
                        on_close=move || adding.set(false)
                    />
                })}
            </div>
        </div>
    }
}
