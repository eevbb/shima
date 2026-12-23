//! A chat's cast: who's in it, in what order, and who replies.

use leptos::prelude::*;
use shima_protocol::chat::{AttachmentKind, CastMember, ChatCommand, ReplyMode, join_names};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::chats::{Avatar, ShownAvatar, by_activity, character_avatar, chat_list, start_chat};
use crate::panel::links;
use crate::socket::Socket;
use crate::ui::{Ic, Icon, Lead, Menu, MenuItem, Pick, Reorder, SearchList};

/// A character in a chat, as shown.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub id: Uuid,
    pub name: String,
    /// Its picture as shown: the chat's for it, or its own.
    pub picture: Option<String>,
    /// The chat's picture for it (a file of the chat's), if it has one.
    pub avatar: Option<String>,
    pub muted: bool,
    pub chance: u8,
}

impl Member {
    fn cast(&self) -> CastMember {
        CastMember {
            muted: self.muted,
            chance: self.chance,
            avatar: self.avatar.clone(),
            ..CastMember::new(self.id)
        }
    }
}

/// What happens after you send a message: who replies, and how surely.
fn next_replies(members: &[Member], mode: ReplyMode, last: Option<Uuid>) -> String {
    let unmuted: Vec<&Member> = members.iter().filter(|m| !m.muted).collect();
    if unmuted.is_empty() {
        return "Everyone is muted: nothing gets a reply until you choose who replies.".to_owned();
    }
    if mode == ReplyMode::AllInOne {
        let names = join_names(unmuted.iter().map(|m| m.name.as_str()));
        return format!("Your next message gets one reply for {names}.");
    }
    // Those who may reply, in order; the one who just wrote doesn't go first.
    let mut turns: Vec<&Member> = unmuted.iter().copied().filter(|m| m.chance > 0).collect();
    if turns.len() > 1 && turns.first().map(|m| m.id) == last {
        turns.rotate_left(1);
    }
    // When no chance comes up, the first of the most likely replies.
    let best = |m: &&&Member| std::cmp::Reverse(m.chance);
    let fallback = (!turns.iter().any(|m| m.chance == 100))
        .then(|| {
            unmuted
                .iter()
                .filter(|m| Some(m.id) != last)
                .min_by_key(best)
                .or_else(|| unmuted.iter().min_by_key(best))
        })
        .flatten();
    let sure = |m: &Member| m.chance == 100 || (turns.len() == 1 && fallback.is_some_and(|f| f.id == m.id));
    let shown =
        |m: &Member| if sure(m) { m.name.clone() } else { format!("{} ({}% chance)", m.name, m.chance) };
    let names: Vec<String> = turns.iter().map(|m| shown(m)).collect();
    match (names.as_slice(), fallback) {
        ([], Some(f)) => format!("Your next message gets a reply from {}.", f.name),
        ([one], f) if f.is_none_or(|f| sure(f)) => format!("Your next message gets a reply from {one}."),
        ([one], Some(f)) => {
            format!("Your next message gets a reply from {one}. If no chance comes up, {} replies.", f.name)
        }
        ([rest @ .., end], f) => {
            let text = format!("Your next message gets replies from {}, then {end}.", rest.join(", then "));
            match f {
                Some(f) => format!("{text} If no chance comes up, {} replies.", f.name),
                None => text,
            }
        }
        ([], None) => String::new(),
    }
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
    chat: Uuid,
    #[prop(into)] members: Signal<Vec<Member>>,
    /// How the cast replies.
    #[prop(into)]
    replies: Signal<ReplyMode>,
    /// The character that wrote last.
    #[prop(into)]
    last_writer: Signal<Option<Uuid>>,
    run: Callback<ChatCommand>,
    /// A reply is being written.
    #[prop(into)]
    busy: Signal<bool>,
    error: RwSignal<Option<String>>,
) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let links = links();
    // A character's page, at the tab last open beside the chat.
    let tab = use_context::<crate::chat::ChatCharacterTab>();
    let page = move |id: Uuid| tab.map_or_else(|| format!("/characters/{id}"), |t| t.href(id));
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
    // An avatar for one of them in this chat only: uploaded to the chat's
    // files, then set.
    let set_picture = move |id: Uuid, ev: leptos::ev::Event| {
        let Some(file) = crate::util::chosen_file(&ev) else { return };
        leptos::task::spawn_local(async move {
            match api::upload_chat_file(chat, &file).await {
                Ok(f) if f.kind == AttachmentKind::Picture => set(&|cast| {
                    if let Some(m) = cast.iter_mut().find(|m| m.character_id == id) {
                        m.avatar = Some(f.id.clone());
                    }
                }),
                Ok(_) => error.set(Some(format!("{} isn't an image.", file.name()))),
                Err(e) => error.set(Some(format!("Couldn't upload {}: {e}", file.name()))),
            }
        });
    };
    let clear_picture = move |id: Uuid| {
        set(&|cast| {
            if let Some(m) = cast.iter_mut().find(|m| m.character_id == id) {
                m.avatar = None;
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
    let new_chat =
        move |_| start_chat(links, members.with_untracked(|m| m.iter().map(|m| m.id).collect()), error);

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
        // Shown while sliding; set when let go.
        let chance = RwSignal::new(m.chance);
        let has_own = m.avatar.is_some();
        let file_input = NodeRef::<leptos::html::Input>::new();
        view! {
            <li class="cast-member" class:muted=m.muted class:moving=moving data-sort=place.to_string()>
                {move || if group() { reorder.grip(place, reorder_to).into_any() } else { Reorder::no_grip().into_any() }}
                <ShownAvatar name=m.name.clone() url=m.picture.clone() />
                <div class="grow stack tight">
                    <div class="row">
                        <a class="clamp" href=move || links.to(&page(id))>{m.name.clone()}</a>
                        {(place == 0 && group()).then(|| view! { <span class="tag" title="Its greetings start new chats, and its choices are the chat's">"lead"</span> })}
                    </div>
                    <div class="cast-controls">
                        {group().then(|| view! {
                            <label class="cast-chance" title="How likely it is to reply to a message">
                                <input type="range" min="0" max="100" step="10" aria-label="Chance to reply"
                                    prop:value=move || chance.get()
                                    on:input=move |ev| {
                                        if let Ok(n) = event_target_value(&ev).parse() {
                                            chance.set(n);
                                        }
                                    }
                                    on:change=move |_| edit(id, |m, n| m.chance = n, chance.get_untracked()) />
                                <span class="cast-percent">{move || format!("{}%", chance.get())}</span>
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
                <input type="file" accept="image/*" hidden node_ref=file_input
                    on:change=move |ev| set_picture(id, ev) />
                <Menu items=move || {
                    let mut items = vec![MenuItem::new("Change avatar for this chat", Ic::Edit, move || {
                        if let Some(input) = file_input.get_untracked() {
                            input.click();
                        }
                    })];
                    if has_own {
                        items.push(MenuItem::new("Use its own avatar again", Ic::Undo, move || clear_picture(id)));
                    }
                    if group() {
                        items.push(
                            MenuItem::new("Take out of the chat", Ic::Close, move || {
                                set(&|cast| cast.retain(|m| m.character_id != id));
                            })
                            .danger(),
                        );
                    }
                    items
                } />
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
                <p class="muted small cast-next">{move || members.with(|m| next_replies(m, replies.get(), last_writer.get()))}</p>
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

#[cfg(test)]
mod tests {
    use super::*;

    fn member(n: u128, name: &str, chance: u8, muted: bool) -> Member {
        Member { id: Uuid::from_u128(n), name: name.into(), picture: None, avatar: None, muted, chance }
    }

    #[test]
    fn says_who_replies_next() {
        let each = ReplyMode::EachCharacter;
        let cast = [member(1, "Aki", 100, false), member(2, "Ren", 100, false), member(3, "Mio", 100, true)];
        assert_eq!(next_replies(&cast, each, None), "Your next message gets replies from Aki, then Ren.");
        // The one who just wrote goes last.
        assert_eq!(
            next_replies(&cast, each, Some(Uuid::from_u128(1))),
            "Your next message gets replies from Ren, then Aki."
        );
        assert_eq!(
            next_replies(&cast, ReplyMode::AllInOne, None),
            "Your next message gets one reply for Aki and Ren."
        );
        let chancy = [member(1, "Aki", 50, false), member(2, "Ren", 0, false)];
        assert_eq!(next_replies(&chancy, each, None), "Your next message gets a reply from Aki.");
        let both = [member(1, "Aki", 50, false), member(2, "Ren", 20, false)];
        assert_eq!(
            next_replies(&both, each, None),
            "Your next message gets replies from Aki (50% chance), then Ren (20% chance). If no chance comes up, \
             Aki replies."
        );
        let never = [member(1, "Aki", 0, false), member(2, "Ren", 0, false)];
        assert_eq!(
            next_replies(&never, each, Some(Uuid::from_u128(1))),
            "Your next message gets a reply from Ren."
        );
        let muted = [member(1, "Aki", 100, true)];
        assert!(next_replies(&muted, each, None).starts_with("Everyone is muted"));
    }
}
