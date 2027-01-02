//! A chat: the live message list and the composer.

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::NavigateOptions;
use leptos_router::hooks::{use_location, use_navigate, use_params_map};
use shima_core::rewrite::{Purpose, Rules};
use shima_protocol::UserInfo;
use std::collections::{BTreeSet, HashMap, HashSet};

use shima_protocol::characters::CharacterDetail;
use shima_protocol::chat::{
    Author, AuthorChoice, BranchChat, Chat, ChatCommand, GenerationKind, Message, NextReply, join_names,
    more_reasoning, more_reasoning_ms,
};
use shima_protocol::layouts::Layout;
use shima_protocol::messages::{Detail, MessageAction, MessageSettings};
use shima_protocol::presets::{AssembledPrompt, MessageTokens};
use shima_protocol::regexes::UsedRegex;
use shima_protocol::settings::{Persona, UserSettings};
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use uuid::Uuid;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

use crate::OpenChatCharacter;
use crate::api;
use crate::attachments::Attachments;
use crate::authors_note::AuthorsNoteSection;
use crate::cast::{CastEditor, Member, stacked};
use crate::chat_info::{MessageStats, live_tokens, reply_icons};
use crate::chats::{Avatar, ShownAvatar, ShownAvatars, character_avatar};
use crate::dialog::{Yes, confirm};
use crate::inspector::PromptInspector;
use crate::looks::Looks;
use crate::lorebooks::{Locked, LockedBook, LoreSwitch, LorebookPicker};
use crate::markdown::{MESSAGES, to_html};
use crate::message_settings::action_look;
use crate::panel::{Here, SidePanel, close_chat_href, links};
use crate::recent::recent;
use crate::regexes::{sample_env, summary as regex_summary};
use crate::reply_with::{ReplyWith, next_reply};
use crate::socket::{ChatView, Socket};
use crate::summaries::{PromptMenu, SummariesSection, SummaryStatus};
use crate::tokens::format_count;
use crate::ui::{Choose, Ic, Icon, Lead, Menu, MenuItem, Modal, PageHeader, Pick, PickNote, SearchList};
use crate::util::{ago, coarse_pointer, fit_textarea, narrow_screen, scroll_top, set_scroll_top, when};

#[component]
pub fn ChatPage() -> impl IntoView {
    let params = use_params_map();
    let id = Memo::new(move |_| params.read().get("chat").and_then(|s| Uuid::parse_str(&s).ok()));
    move || match id.get() {
        Some(id) => view! { <ChatScreen id /> }.into_any(),
        None => view! { <p class="muted center">"No such chat."</p> }.into_any(),
    }
}

/// A character as a pick's key (persona keys are plain ids).
fn character_key(id: Uuid) -> String {
    format!("character:{id}")
}

fn key_character(key: &str) -> Option<Uuid> {
    key.strip_prefix("character:").and_then(|id| Uuid::parse_str(id).ok())
}

/// Who a message is from, as picked (keys of [`AuthorPicker`]'s picks).
fn author_choice(keys: &[String]) -> Option<AuthorChoice> {
    let characters: Vec<Uuid> = keys.iter().filter_map(|k| key_character(k)).collect();
    match characters[..] {
        [] => keys.first().and_then(|k| Uuid::parse_str(k).ok()).map(|id| AuthorChoice::Persona { id }),
        [character_id] => Some(AuthorChoice::Character { character_id }),
        _ => Some(AuthorChoice::Cast { character_ids: characters }),
    }
}

/// Who a message is from, while it's edited: one of the chat's characters,
/// several of them together ("Multiple characters", which keeps the list
/// open to tick them), or a persona.
#[component]
fn AuthorPicker(
    #[prop(into)] characters: Signal<Vec<Pick>>,
    #[prop(into)] personas: Signal<Vec<Pick>>,
    /// The picks' keys.
    #[prop(into)]
    chosen: Signal<Vec<String>>,
    /// The name shown for a choice none of the picks is (a character since
    /// taken out of the chat).
    fallback: String,
    on_change: Callback<Vec<String>>,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let several = RwSignal::new(chosen.with_untracked(|c| c.len() > 1));
    let root = NodeRef::<html::Div>::new();
    let button = NodeRef::<html::Button>::new();
    let options = Signal::derive(move || {
        let mut list = characters.get();
        if !several.get() {
            list.extend(personas.get());
        }
        list
    });
    let fallback = StoredValue::new(fallback);
    let label = move || {
        let keys = chosen.get();
        let names: Vec<String> = keys
            .iter()
            .filter_map(|k| {
                characters
                    .with(|c| c.iter().find(|p| p.key == *k).map(|p| p.title.clone()))
                    .or_else(|| personas.with(|p| p.iter().find(|p| p.key == *k).map(|p| p.title.clone())))
            })
            .collect();
        if names.len() < keys.len() || names.is_empty() {
            return fallback.get_value();
        }
        join_names(names.iter().map(String::as_str))
    };
    let close = move || {
        open.set(false);
        if let Some(b) = button.get_untracked() {
            let _ = b.focus();
        }
    };
    let pick = move |key: String| {
        if several.get_untracked() && key_character(&key).is_some() {
            let mut keys: Vec<String> =
                chosen.get_untracked().into_iter().filter(|k| key_character(k).is_some()).collect();
            match keys.iter().position(|k| *k == key) {
                // One stays ticked.
                Some(i) if keys.len() > 1 => {
                    keys.remove(i);
                }
                Some(_) => {}
                None => keys.push(key),
            }
            on_change.run(keys);
        } else {
            on_change.run(vec![key]);
            close();
        }
    };
    let set_several = move |on: bool| {
        several.set(on);
        let keys = chosen.get_untracked();
        if !on && keys.len() > 1 {
            on_change.run(keys.into_iter().take(1).collect());
        }
    };
    let footer = PickNote {
        shown: Signal::derive(move || characters.with(|c| c.len() > 1)),
        view: ViewFn::from(move || {
            view! {
                <label class="inline author-several">
                    <input type="checkbox" prop:checked=several
                        on:change=move |ev| set_several(event_target_checked(&ev)) />
                    "Multiple characters"
                </label>
            }
        }),
    };
    view! {
        <div class="choose plain" node_ref=root>
            <button
                type="button"
                class="choose-button"
                node_ref=button
                aria-label="Author"
                title="Who this message is from"
                aria-haspopup="listbox"
                aria-expanded=move || open.get().to_string()
                on:click=move |_| open.update(|o| *o = !*o)
            >
                <span class="clamp grow">{label}</span>
                <Icon icon=Ic::Chevron />
            </button>
            {move || open.get().then(|| view! {
                <SearchList
                    options
                    current=Signal::derive(move || chosen.with(|c| c.first().cloned().unwrap_or_default()))
                    ticked=chosen
                    placeholder="Search"
                    within=root
                    footer=Some(footer.clone())
                    on_pick=pick
                    on_close=close
                />
            })}
        </div>
    }
}

/// Everything a message row needs besides the message.
#[derive(Clone, Copy)]
struct Ctx {
    socket: Socket,
    view: ChatView,
    /// The lead character's picture.
    avatar: Signal<Option<String>>,
    /// Every character's picture, by id.
    pictures: Memo<HashMap<Uuid, Option<String>>>,
    /// The characters in the chat, in order.
    members: Memo<Vec<Member>>,
    /// For the user's personas.
    settings: Memo<Option<UserSettings>>,
    character: Memo<Option<CharacterDetail>>,
    error: RwSignal<Option<String>>,
    /// Messages being edited, with their unsaved text. Kept here, not in the
    /// rows: a row is rebuilt when its message changes (moved, new author),
    /// and the text must survive that.
    drafts: RwSignal<HashMap<Uuid, String>>,
    /// Messages being edited whose author is changed, to whom (picks' keys):
    /// it changes with the text, on Save.
    authors: RwSignal<HashMap<Uuid, Vec<String>>>,
    /// Messages being edited that were moved meanwhile, with their revision
    /// since, for Save.
    moved: StoredValue<HashMap<Uuid, u64>>,
    /// Messages added empty to be written ("Add a message above") and not
    /// saved yet: canceling takes them away again.
    inserted: StoredValue<HashSet<Uuid>>,
    /// The message whose swipes are listed.
    swipe_list: RwSignal<Option<Uuid>>,
    scroll: ChatScroll,
    /// What the next reply is written with.
    next: Memo<Option<NextReply>>,
    /// The regex scripts that change how messages are shown.
    rules: Memo<Rules>,
    /// Each message's tokens, and whether they're exact.
    tokens: Memo<Option<MessageTokens>>,
    /// Whether the layout shown has messages' details under their avatars:
    /// else under the message.
    details_beside: Memo<bool>,
    /// The time by the server's clock (ms), ticking while a reply is written.
    now: RwSignal<f64>,
    /// Every regex the chat uses, with where from.
    regexes: Memo<Vec<UsedRegex>>,
    /// The message whose shown swipe was just changed, to which swipe,
    /// whether forward (it slides in from that side), and whether quickly
    /// after the change before (it slides in faster). Only that swipe
    /// slides in: one passed on the way there doesn't.
    swipe_motion: StoredValue<Option<(Uuid, usize, bool, bool)>>,
    /// The swipe last asked for, by message, shown at once and until the
    /// server has caught up (so its answers to the asks before don't show
    /// those for a moment). The next step goes on from there.
    swipe_asked: RwSignal<Option<(Uuid, usize)>>,
    /// How many asks for a swipe the server hasn't answered yet.
    swipe_pending: StoredValue<u32>,
    /// When a swipe was last asked for (ms).
    swipe_at: StoredValue<f64>,
    /// The reasoning opened, by message and swipe: a reply's stays open
    /// when the streamed reply becomes the saved one.
    reasoning_open: StoredValue<HashSet<(Uuid, usize)>>,
    /// The prompt the next reply would be written from.
    prompt: Memo<Option<AssembledPrompt>>,
    /// The first message shown: a long chat shows its last `PAGE` at first,
    /// and earlier ones as you scroll up to them. New messages don't push
    /// any out.
    first_shown: RwSignal<Option<Uuid>>,
    /// How deep in summaries each message is (those in any), when messages
    /// show that.
    summary_levels: Memo<HashMap<Uuid, usize>>,
    /// Your persona's name here ("You" without one), for the regex scripts.
    /// A memo: messages shown through them aren't shown again whenever the
    /// chat changes (a slide still under way would stop), only when it does.
    user_name: Memo<String>,
    /// Messages being edited, with the revision, author and hidden state
    /// they're shown with: saving changes the revision, and the row isn't
    /// built again (with a new editor, the list jumping as it grows) until
    /// the editor closes. A new author or hiding does build it again.
    frozen: StoredValue<HashMap<Uuid, (u64, Author, bool)>>,
}

/// How many messages a chat shows at first, and how many more each time
/// you scroll up to the earliest shown.
const PAGE: usize = 50;

impl Ctx {
    /// A message's tokens, and whether they're exact.
    fn tokens_of(self, id: Uuid) -> Signal<Option<(usize, bool)>> {
        Signal::derive(move || {
            self.tokens.with(|t| t.as_ref().and_then(|t| Some((*t.counts.get(&id)?, t.tokenizer.is_exact()))))
        })
    }

    /// The persona you write as here: the chat's, else your default. (A
    /// character's persona is set on its chats when they start.)
    fn persona(self) -> Option<Persona> {
        let chosen = self.view.chat.with(|c| c.as_ref().and_then(|c| c.header.persona_id));
        self.settings.with(|s| s.as_ref().and_then(|s| s.persona(chosen)).cloned())
    }

    /// A message's text as it's shown: after the regex scripts for that,
    /// for a message by the character (or not) `depth` from the end. The
    /// depth is only asked for when a script cares, so a message isn't
    /// shown again whenever others are added.
    fn shown(self, text: &str, character: bool, depth: impl FnOnce() -> usize) -> String {
        self.rules.with(|rules| {
            if rules.is_empty() {
                return text.to_owned();
            }
            let depth = if rules.uses_depth() { depth() } else { 0 };
            let mut env = self.user_name.with(|user| sample_env(&self.character_name(), user));
            rules.apply(text, Purpose::Display, character, depth, &mut env)
        })
    }

    /// How far from the end a message is. (Read only through `shown`:
    /// reading `rules` here too would make a diamond the message's view
    /// can miss changes through.)
    fn depth_of(self, id: Uuid) -> Memo<usize> {
        let chat = self.view.chat;
        Memo::new(move |_| {
            chat.with(|c| c.as_ref().and_then(|c| Some(c.messages.len() - 1 - c.index_of(id)?))).unwrap_or(0)
        })
    }

    /// The picture of a message's character: the lead's for a message that
    /// doesn't say which.
    fn picture(self, character: Option<Uuid>) -> Option<String> {
        match character {
            Some(id) => self.pictures.with(|p| p.get(&id).cloned().flatten()),
            None => self.avatar.get(),
        }
    }

    /// The pictures of the characters a reply is by.
    fn character_pictures(self, author: &Author) -> AnyView {
        match author {
            Author::Cast { members, .. } => {
                let list =
                    members.iter().map(|m| (m.name.clone(), self.picture(Some(m.character_id)))).collect();
                view! { <ShownAvatars list /> }.into_any()
            }
            Author::Character { character_id, name } => {
                view! { <ShownAvatar name=name.clone() url=self.picture(*character_id) /> }.into_any()
            }
            other => view! { <Avatar name=other.name().to_owned() url=None /> }.into_any(),
        }
    }

    /// The avatars of an author picked in a message's editor (picks' keys),
    /// shown before it's saved.
    fn picked_avatars(self, keys: &[String]) -> Option<AnyView> {
        let characters: Vec<Uuid> = keys.iter().filter_map(|k| key_character(k)).collect();
        let name_of = |id: Uuid| {
            self.members.with(|m| m.iter().find(|m| m.id == id).map(|m| m.name.clone())).unwrap_or_default()
        };
        match characters[..] {
            [] => {
                let id = keys.first().and_then(|k| Uuid::parse_str(k).ok())?;
                let (name, url) = self.settings.with(|s| {
                    let p = s.as_ref()?.personas.iter().find(|p| p.id == id)?;
                    Some((p.name.clone(), api::persona_avatar_url(p)))
                })?;
                Some(view! { <ShownAvatar name url /> }.into_any())
            }
            [one] => Some(view! { <ShownAvatar name=name_of(one) url=self.picture(Some(one)) /> }.into_any()),
            _ => {
                let list = characters.iter().map(|id| (name_of(*id), self.picture(Some(*id)))).collect();
                Some(view! { <ShownAvatars list /> }.into_any())
            }
        }
    }

    /// The characters, to pick as a message's author.
    fn character_picks(self) -> Vec<Pick> {
        self.members.with(|members| {
            members
                .iter()
                .map(|m| Pick {
                    key: character_key(m.id),
                    title: m.name.clone(),
                    detail: Some("character".into()),
                    lead: Some(Lead::Avatar { name: m.name.clone(), url: m.picture.clone() }),
                })
                .collect()
        })
    }

    /// A character in the chat, if it's in it.
    fn member(self, id: Uuid) -> Option<Member> {
        self.members.with(|m| m.iter().find(|m| m.id == id).cloned())
    }

    fn character_name(self) -> String {
        self.character
            .with(|c| c.as_ref().map(|c| c.summary.name.clone()))
            .unwrap_or_else(|| "Character".into())
    }

    /// The last message, when its swipes can change now: not while it's
    /// edited or a reply is written, and only if it has swipes or is the
    /// character's. Its id, shown swipe, number of swipes, and whether it's
    /// the character's.
    fn swipeable(self) -> Option<(Uuid, usize, usize, bool)> {
        if self.view.generation.with_untracked(Option::is_some) {
            return None;
        }
        let (id, active, count, character) = self.view.chat.with_untracked(|c| {
            let m = c.as_ref()?.messages.last()?;
            Some((m.id, m.active, m.swipes.len(), m.author.is_character()))
        })?;
        let active = match self.swipe_asked.get_untracked() {
            Some((asked, swipe)) if asked == id && swipe < count => swipe,
            _ => active,
        };
        let editing = self.drafts.with_untracked(|d| d.contains_key(&id));
        (!editing && (character || count > 1)).then_some((id, active, count, character))
    }

    /// Show another swipe of a message.
    fn select_swipe(self, id: Uuid, swipe: usize, forward: bool) {
        let now = js_sys::Date::now();
        let quick = now - self.swipe_at.get_value() < 400.0;
        self.swipe_at.set_value(now);
        self.swipe_motion.set_value(Some((id, swipe, forward, quick)));
        self.swipe_asked.set(Some((id, swipe)));
        self.swipe_pending.update_value(|n| *n += 1);
        let error = self.error;
        error.set(None);
        self.socket.command(self.view.id, ChatCommand::SelectSwipe { message_id: id, swipe }, move |r| {
            self.swipe_pending.update_value(|n| *n = n.saturating_sub(1));
            if let Err(e) = r {
                // The message shows what the server has.
                self.swipe_asked.set(None);
                error.set(Some(e));
            } else {
                self.settle_swipe();
            }
        });
    }

    /// Once the server has answered every ask and shows the swipe last
    /// asked for, the message is shown as it has it again.
    fn settle_swipe(self) {
        let Some((id, swipe)) = self.swipe_asked.get_untracked() else { return };
        let there = self.view.chat.with_untracked(|c| {
            c.as_ref().and_then(|c| c.messages.iter().find(|m| m.id == id)).is_none_or(|m| m.active == swipe)
        });
        if there && self.swipe_pending.get_value() == 0 {
            self.swipe_asked.set(None);
        }
    }

    /// The chat's messages, the one a swipe was just asked for showing it.
    fn shown_messages(self) -> Vec<Message> {
        let asked = self.swipe_asked.get();
        self.view.chat.with(|c| {
            let mut messages =
                c.as_ref().map(|c| c.messages[self.shown_start(c)..].to_vec()).unwrap_or_default();
            if let Some((id, swipe)) = asked
                && let Some(m) = messages.iter_mut().find(|m| m.id == id && swipe < m.swipes.len())
            {
                m.active = swipe;
            }
            self.drafts.with(|drafts| {
                self.frozen.update_value(|frozen| {
                    frozen.retain(|id, _| drafts.contains_key(id));
                    for m in messages.iter_mut().filter(|m| drafts.contains_key(&m.id)) {
                        // Its author changes with its text, on Save: only
                        // hiding it shows at once.
                        let held = frozen.entry(m.id).or_insert_with(|| (m.rev, m.author.clone(), m.hidden));
                        if held.2 != m.hidden {
                            *held = (m.rev, m.author.clone(), m.hidden);
                        }
                        m.rev = held.0;
                        m.author = held.1.clone();
                    }
                });
            });
            messages
        })
    }

    /// Where the messages shown start: at the first shown, and at least
    /// `PAGE` from the end.
    fn shown_start(self, c: &Chat) -> usize {
        let least = c.messages.len().saturating_sub(PAGE);
        self.first_shown.with(|f| f.and_then(|id| c.index_of(id))).map_or(least, |i| i.min(least))
    }

    /// How many messages before those shown aren't.
    fn earlier(self) -> usize {
        self.view.chat.with(|c| c.as_ref().map_or(0, |c| self.shown_start(c)))
    }

    /// Show `PAGE` more of the messages before those shown.
    fn show_earlier(self) {
        let first = self.view.chat.with_untracked(|c| {
            let c = c.as_ref()?;
            let start = self.first_shown.with_untracked(|f| f.and_then(|id| c.index_of(id)));
            let start = start.unwrap_or_else(|| c.messages.len().saturating_sub(PAGE));
            (start > 0).then(|| c.messages[start.saturating_sub(PAGE)].id)
        });
        if let Some(first) = first {
            self.first_shown.set(Some(first));
        }
    }

    /// Show the last message's next (`forward`) or previous swipe; with
    /// `write_past_end`, going past its last writes a new one. Whether
    /// anything happened.
    fn step_swipe(self, forward: bool, write_past_end: bool) -> bool {
        let Some((id, active, count, character)) = self.swipeable() else { return false };
        match (forward, active) {
            (false, 0) => false,
            (false, _) => {
                self.select_swipe(id, active - 1, false);
                true
            }
            (true, _) if active + 1 < count => {
                self.select_swipe(id, active + 1, true);
                true
            }
            (true, _) => {
                let write = write_past_end && character;
                if write {
                    self.run(ChatCommand::Regenerate);
                }
                write
            }
        }
    }

    /// Write a new swipe of the character's last reply, or continue it.
    fn redo_reply(self, command: ChatCommand) -> bool {
        let ok = self.swipeable().is_some_and(|(.., character)| character);
        if ok {
            self.run(command);
        }
        ok
    }

    /// Stop the reply being written, keeping it as it's shown now.
    fn stop(self) {
        let view = self.view;
        let shown = view.generation.with_untracked(|g| g.as_ref().map(|g| (g.id, g.shown())));
        if let Some((id, _)) = shown {
            view.stopped.set(Some(id));
        }
        self.run(ChatCommand::Abort { shown: shown.map(|(_, s)| s) });
    }

    /// Save a message's edited text.
    fn save_edit(self, id: Uuid, swipe: usize, rev: u64) {
        let Some(text) = self.drafts.with_untracked(|d| d.get(&id).cloned()) else { return };
        let author = self.authors.with_untracked(|a| a.get(&id).and_then(|keys| author_choice(keys)));
        let rev = self.moved.with_value(|m| m.get(&id).copied()).unwrap_or(rev);
        let (error, drafts, inserted, authors, moved) =
            (self.error, self.drafts, self.inserted, self.authors, self.moved);
        error.set(None);
        self.socket.command(
            self.view.id,
            ChatCommand::Edit { message_id: id, swipe, text, expected_rev: rev, author },
            move |r| match r {
                Ok(()) => self.scroll.keep_still(id, move || {
                    inserted.update_value(|i| {
                        i.remove(&id);
                    });
                    authors.update(|a| {
                        a.remove(&id);
                    });
                    moved.update_value(|m| {
                        m.remove(&id);
                    });
                    drafts.update(|d| {
                        d.remove(&id);
                    });
                }),
                Err(e) => error.set(Some(e)),
            },
        );
    }

    /// Move a message being edited up or down. A move changes its revision
    /// but not what's edited, so Save goes by the new one and isn't refused
    /// as a change made elsewhere. The row isn't built again for it (that
    /// would jump the chat).
    fn move_editing(self, id: Uuid, up: bool) {
        let (error, moved, chat, scroll) = (self.error, self.moved, self.view.chat, self.scroll);
        // It stays where it is on screen; the one it passes moves around it.
        scroll.hold_still(id);
        self.socket.command(self.view.id, ChatCommand::MoveMessage { message_id: id, up }, move |r| {
            // Moved by now, or not at all.
            scroll.steady.set_value(None);
            match r {
                Ok(()) => {
                    let rev = chat.with_untracked(|c| {
                        c.as_ref().and_then(|c| c.messages.iter().find(|m| m.id == id)).map(|m| m.rev)
                    });
                    if let Some(rev) = rev {
                        moved.update_value(|m| {
                            m.insert(id, rev);
                        });
                    }
                }
                Err(e) => error.set(Some(e)),
            }
        });
    }

    fn cancel_edit(self, id: Uuid) {
        self.authors.update(|a| {
            a.remove(&id);
        });
        self.moved.update_value(|m| {
            m.remove(&id);
        });
        if self.inserted.try_update_value(|i| i.remove(&id)).unwrap_or(false) {
            self.drafts.update(|d| {
                d.remove(&id);
            });
            self.run(ChatCommand::DeleteMessage { message_id: id });
            return;
        }
        let drafts = self.drafts;
        self.scroll.keep_still(id, move || {
            drafts.update(|d| {
                d.remove(&id);
            });
        });
    }

    /// Add an empty message above `before`, from the same author, and open it
    /// for editing.
    fn insert_above(self, before: Uuid) {
        let (error, view, drafts, inserted) = (self.error, self.view, self.drafts, self.inserted);
        error.set(None);
        self.socket.command(view.id, ChatCommand::InsertBefore { before }, move |r| match r {
            // The chat's events arrive before the reply: the new message is there.
            Ok(()) => {
                let new = view.chat.with_untracked(|c| {
                    let c = c.as_ref()?;
                    let i = c.index_of(before)?;
                    c.messages.get(i.checked_sub(1)?).filter(|m| m.text().is_empty()).map(|m| m.id)
                });
                if let Some(new) = new {
                    inserted.update_value(|i| {
                        i.insert(new);
                    });
                    drafts.update(|d| {
                        d.insert(new, String::new());
                    });
                }
            }
            Err(e) => error.set(Some(e)),
        });
    }

    fn run(self, command: ChatCommand) {
        let error = self.error;
        error.set(None);
        self.socket.command(self.view.id, command, move |r| {
            if let Err(e) = r {
                error.set(Some(e));
            }
        });
    }
}

#[component]
fn ChatScreen(id: Uuid) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let view = socket.watch(id);
    on_cleanup(move || socket.unwatch(id));
    // Deleted (here, beside it, or elsewhere): closed, as its close button
    // would, in place of this address, which is gone.
    let leave = links();
    let address = Here::new();
    Effect::new(move |_| {
        if view.deleted.get() {
            leave.replace(&close_chat_href(&untrack(|| address.get())));
        }
    });
    // The lead character.
    let character_id = Memo::new(move |_| view.chat.with(|c| c.as_ref().and_then(|c| c.header.lead())));
    let cast = Memo::new(move |_| {
        view.chat
            .with(|c| c.as_ref().map(|c| c.header.cast.iter().map(|m| m.character_id).collect::<Vec<_>>()))
            .unwrap_or_default()
    });
    let characters = LocalResource::new(move || {
        socket.version(Resource::Characters);
        api::list_characters()
    });
    let characters = Memo::new(move |_| characters.get().and_then(Result::ok).unwrap_or_default());
    // The pictures this chat has for its cast instead of their own.
    let own_pictures = Memo::new(move |_| {
        view.chat
            .with(|c| {
                let c = c.as_ref()?;
                let own = c.header.cast.iter().filter_map(|m| Some((m.character_id, m.avatar.clone()?)));
                Some(
                    own.map(|(who, file)| (who, api::chat_picture_url(id, &file))).collect::<HashMap<_, _>>(),
                )
            })
            .unwrap_or_default()
    });
    // Memos, so refreshing the characters doesn't re-create every avatar
    // image. Every character's, for messages by one no longer in the cast.
    let pictures = Memo::new(move |_| {
        let mut all: HashMap<Uuid, Option<String>> =
            characters.with(|l| l.iter().map(|c| (c.id, character_avatar(c))).collect());
        own_pictures.with(|own| all.extend(own.iter().map(|(who, url)| (*who, Some(url.clone())))));
        all
    });
    let members = Memo::new(move |_| {
        view.chat.with(|c| {
            let Some(c) = c else { return Vec::new() };
            characters.with(|list| {
                c.header
                    .cast
                    .iter()
                    .map(|m| {
                        let found = list.iter().find(|c| c.id == m.character_id);
                        Member {
                            id: m.character_id,
                            name: found.map_or_else(|| "Deleted character".to_owned(), |c| c.name.clone()),
                            picture: own_pictures
                                .with(|own| own.get(&m.character_id).cloned())
                                .or_else(|| found.and_then(character_avatar)),
                            avatar: m.avatar.clone(),
                            muted: m.muted,
                            chance: m.chance,
                        }
                    })
                    .collect()
            })
        })
    });
    // Each character's details, in the cast's order.
    let details = LocalResource::new(move || {
        socket.version(Resource::Characters);
        let ids = cast.get();
        async move {
            futures::future::join_all(ids.into_iter().map(api::character))
                .await
                .into_iter()
                .filter_map(Result::ok)
                .collect::<Vec<_>>()
        }
    });
    let details = Memo::new(move |_| details.get().unwrap_or_default());
    let character = Memo::new(move |_| {
        let lead = character_id.get();
        details.with(|d| d.iter().find(|d| Some(d.summary.id) == lead).cloned())
    });
    // A memo, so refreshing the character doesn't re-create every avatar image.
    let avatar = Memo::new(move |_| {
        let own = character_id.get().and_then(|lead| own_pictures.with(|own| own.get(&lead).cloned()));
        own.or_else(|| character.with(|c| c.as_ref().and_then(|c| character_avatar(&c.summary))))
    });
    let avatar = Signal::from(avatar);
    let creator_notes = move || character.with(|c| c.as_ref().map(|c| c.fields.creator_notes.clone()));
    let settings = LocalResource::new(move || {
        socket.version(Resource::Settings);
        api::settings()
    });
    let settings = Memo::new(move |_| settings.get().and_then(Result::ok));
    let error = RwSignal::new(None::<String>);
    let drafts = RwSignal::new(HashMap::new());
    let authors = RwSignal::new(HashMap::new());
    let inserted = StoredValue::new(HashSet::new());
    let swipe_list = RwSignal::new(None);
    let scroll = ChatScroll::new(view);
    let next = next_reply(id);
    let scripts = LocalResource::new(move || {
        for r in [Resource::Regexes, Resource::Settings, Resource::Presets, Resource::Characters] {
            socket.version(r);
        }
        api::chat_regexes(id)
    });
    let regexes = Memo::new(move |_| scripts.get().and_then(Result::ok).map(|r| r.used).unwrap_or_default());
    let rules = Memo::new(move |_| {
        let scripts = scripts.get().and_then(Result::ok).map(|r| r.scripts).unwrap_or_default();
        let name = character.with(|c| c.as_ref().map(|c| c.summary.name.clone())).unwrap_or_default();
        Rules::new(scripts, &mut sample_env(&name, "You"))
    });
    let ctx = Ctx {
        socket,
        view,
        avatar,
        pictures,
        members,
        settings,
        character,
        error,
        drafts,
        authors,
        moved: StoredValue::new(HashMap::new()),
        inserted,
        swipe_list,
        scroll,
        next,
        rules,
        tokens: chat_tokens(id, view),
        details_beside: {
            let layouts = expect_context::<Looks<Layout>>();
            Memo::new(move |_| layouts.shown().is_none_or(|l| l.details_beside()))
        },
        now: generation_clock(view),
        regexes,
        swipe_motion: StoredValue::new(None),
        swipe_asked: RwSignal::new(None),
        swipe_pending: StoredValue::new(0),
        swipe_at: StoredValue::new(0.0),
        reasoning_open: StoredValue::new(HashSet::new()),
        prompt: next_prompt(view),
        first_shown: RwSignal::new(None),
        frozen: StoredValue::new(HashMap::new()),
        user_name: Memo::new(move |_| {
            let chosen = view.chat.with(|c| c.as_ref().and_then(|c| c.header.persona_id));
            settings
                .with(|s| s.as_ref().and_then(|s| s.persona(chosen)).map(|p| p.name.clone()))
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| "You".to_owned())
        }),
        summary_levels: Memo::new(move |_| {
            if !settings.with(|s| s.as_ref().is_some_and(|s| s.messages.shows(Detail::SummaryLevel))) {
                return HashMap::new();
            }
            view.chat.with(|c| {
                let Some(c) = c else { return HashMap::new() };
                c.messages
                    .iter()
                    .zip(c.summary_levels())
                    .filter(|(_, l)| *l > 0)
                    .map(|(m, l)| (m.id, l))
                    .collect()
            })
        }),
    };
    // Once there are messages, the first shown is fixed: new ones don't
    // push it out.
    Effect::new(move |_| {
        if ctx.first_shown.with(Option::is_some) {
            return;
        }
        let first = view.chat.with(|c| {
            let c = c.as_ref()?;
            Some(c.messages.get(c.messages.len().saturating_sub(PAGE))?.id)
        });
        if first.is_some() {
            ctx.first_shown.set(first);
        }
    });
    swipe_keys(&ctx);
    // The server's answer may come before or after the change it made.
    Effect::new(move |_| {
        view.chat.track();
        ctx.settle_swipe();
    });
    let chat_lorebooks = Signal::derive(move || {
        view.chat.with(|c| c.as_ref().map(|c| c.header.lorebooks.clone()).unwrap_or_default())
    });
    // Lorebooks the chat uses from elsewhere, broadest first: yours, then
    // each character's (its card's own, then linked ones).
    let other_lorebooks = Signal::derive(move || {
        let mut books: Vec<Locked> = settings
            .with(|s| s.as_ref().map(|s| s.lorebook_ids.clone()).unwrap_or_default())
            .into_iter()
            .map(|id| Locked { book: LockedBook::Library(id), from: "global" })
            .collect();
        details.with(|all| {
            for c in all {
                if let Some(b) = &c.card_lorebook {
                    books.push(Locked {
                        book: LockedBook::Card {
                            character: c.summary.id,
                            name: b.name.clone(),
                            entries: b.entries,
                        },
                        from: "card",
                    });
                }
                for id in &c.lorebooks {
                    if !books.iter().any(|b| b.book == LockedBook::Library(*id)) {
                        books.push(Locked { book: LockedBook::Library(*id), from: "character" });
                    }
                }
            }
        });
        books
    });
    // What's left out from elsewhere: (the characters' card books, others).
    let lore_off = Signal::derive(move || {
        view.chat.with(|c| {
            c.as_ref()
                .map(|c| (c.header.cards_lorebook_off.clone(), c.header.lorebooks_off.clone()))
                .unwrap_or_default()
        })
    });
    // Rebuild the preview when the chat changes.
    let refresh = Signal::derive(move || view.chat.with(|c| c.as_ref().map_or(0, |c| c.seq)));

    let title = move || view.chat.with(|c| c.as_ref().map(|c| c.header.title.clone()).unwrap_or_default());
    // Renaming happens in place: the title becomes a text box.
    let renaming = RwSignal::new(None::<String>);
    // Only starting and stopping rebuild the box, not each keystroke (that
    // would refocus it and select everything typed so far).
    let is_renaming = Memo::new(move |_| renaming.with(Option::is_some));
    let title_box = NodeRef::<html::Input>::new();
    Effect::new(move |_| {
        if let Some(el) = title_box.get() {
            let _ = el.focus();
            el.select();
        }
    });
    let finish_rename = move |save: bool| {
        let Some(new) = renaming.get_untracked() else { return };
        renaming.set(None);
        if save && !new.trim().is_empty() && new.trim() != title().trim() {
            ctx.run(ChatCommand::Rename { title: new });
        }
    };
    let title_view = move || {
        if is_renaming.get() {
            view! {
            <form class="grow row tight rename" on:submit=move |ev| { ev.prevent_default(); finish_rename(true); }>
                <input
                    class="grow"
                    aria-label="Chat title"
                    node_ref=title_box
                    prop:value=renaming.get_untracked().unwrap_or_default()
                    on:input=move |ev| renaming.set(Some(event_target_value(&ev)))
                    on:keydown=move |ev| if ev.key() == "Escape" { finish_rename(false) }
                />
                <button type="submit" class="icon" title="Save the title"><Icon icon=Ic::Check /></button>
                <button type="button" class="icon" title="Cancel" on:click=move |_| finish_rename(false)><Icon icon=Ic::Close /></button>
            </form>
        }
        .into_any()
        } else {
            view! {
            <span class="chat-title grow row tight">
                <strong class="clamp">{title}</strong>
                <button class="icon" title="Rename this chat" on:click=move |_| renaming.set(Some(title()))>
                    <Icon icon=Ic::Edit />
                </button>
            </span>
        }
        .into_any()
        }
    };

    // Messages, re-rendered individually when their revision changes.
    let rows = move || ctx.shown_messages();
    let last_id =
        Memo::new(move |_| view.chat.with(|c| c.as_ref().and_then(|c| c.messages.last().map(|m| m.id))));
    // Mounted once per new reply; its text updates in place.
    let streaming_id = Memo::new(move |_| {
        view.generation.with(|g| g.as_ref().filter(|g| g.kind == GenerationKind::New).map(|g| g.id))
    });
    let notes = move || {
        creator_notes().filter(|n| !n.trim().is_empty()).map(|n| {
            view! {
                <details class="creator-notes" open>
                    <summary>"Creator's notes"</summary>
                    <div class="text" inner_html=to_html(&n, ".creator-notes .text")></div>
                </details>
            }
        })
    };

    provide_context(ChatTools { id, ctx, chat_lorebooks, other_lorebooks, lore_off, refresh });
    let character_tab = ChatCharacterTab::load();
    provide_context(character_tab);
    let base = format!("/chat/{id}");
    let panel_base = StoredValue::new(base.clone());
    // A tool opens its page in the panel, or closes the panel if the page is
    // already open there.
    let location = use_location();
    let here = Here::new();
    // The top bar's Chats shows this character's.
    let open_character = expect_context::<OpenChatCharacter>().0;
    Effect::new(move |_| open_character.set(character_id.get()));
    on_cleanup(move || open_character.set(None));
    let navigate = StoredValue::new(use_navigate());
    // A page beside the chat. One in a list (`via`) opens as if from the
    // list: Back from it goes there.
    let tool = move |page: Option<String>, via: Option<&'static str>, label: String, title: &'static str| {
        let base = panel_base.get_value();
        let target = format!("{base}{}", page?);
        let path = target.split('?').next().unwrap_or_default();
        let open = location.pathname.with(|p| p == path || p.starts_with(&format!("{path}/")));
        let via = via.filter(|v| !open && path != format!("{base}{v}")).map(|v| format!("{base}{v}"));
        let href = if open { base } else { target };
        let go = move |ev: leptos::ev::MouseEvent| {
            let Some(via) = &via else { return };
            if ev.button() != 0 || ev.ctrl_key() || ev.meta_key() || ev.shift_key() || ev.alt_key() {
                return;
            }
            let Some(href) = ev
                .current_target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .and_then(|a| a.get_attribute("href"))
            else {
                return;
            };
            ev.prevent_default();
            // Through the list, as two steps the router keeps track of.
            navigate.get_value()(via, NavigateOptions::default());
            crate::history::when_at(via.clone(), move || {
                navigate.get_value()(&href, NavigateOptions::default());
            });
        };
        Some(
            view! { <a class="button secondary small" class:active=open href=href title=title on:click=go>{label}</a> },
        )
    };
    view! {
        <div class="chat-split">
        // The room beside the side panel, the chat in its middle.
        <div class="chat-area">
        // The character's picture behind the chat, as the theme has it
        // (--character-picture is its opacity; 0 hides it): centered here,
        // so on the chat.
        {move || avatar.get().map(|url| view! {
            <div class="chat-backdrop" aria-hidden="true" style=format!("background-image: url(\"{url}\")")></div>
        })}
        <div class="chat">
            <header class="chat-head">
                {move || stacked(members.with(|m| m.iter().map(|m| (m.name.clone(), m.picture.clone())).collect()))}
                {title_view}
                // The tools and the close button go to the next row together
                // when the title would get too short.
                <div class="chat-head-end">
                <nav class="chat-tools" aria-label="Open beside the chat">
                    {move || if members.with(|m| m.len() > 1) {
                        tool(Some("/cast".into()), None, "Cast".into(), "The characters in this chat, and who replies")
                    } else {
                        tool(
                            character_id.get().map(|c| character_tab.href(c)),
                            Some("/characters"),
                            "Character".into(),
                            "This chat's character",
                        )
                    }}
                    {move || tool(
                        // The presets until the one in use is known: there from the
                        // start, so the header doesn't shift when it is.
                        Some(ctx.next.get().map_or_else(|| "/presets".to_owned(), |n| format!("/presets/{}", n.preset_id))),
                        Some("/presets"),
                        "Preset".into(),
                        "The preset the next reply is written with",
                    )}
                    {move || tool(Some("/details".into()), None, "Details".into(), "This chat's characters, author's note, summaries, lorebooks and regexes")}
                    {move || tool(Some("/prompt".into()), None, "Prompt".into(), "See the prompt the next reply will be written from")}
                </nav>
                <a
                    class="icon chat-close"
                    href=move || close_chat_href(&here.get())
                    title="Close chat"
                >
                    <Icon icon=Ic::Close />
                </a>
                </div>
            </header>
            {move || view.closed.get().map(|reason| view! { <p class="error center">{reason}</p> })}
            <div class="messages" node_ref=scroll.scroller
                on:wheel=move |_| scroll.yours_for(600.0)
                on:pointerdown=move |ev| if ev.pointer_type() != "touch" { scroll.pressed.set_value(true) }
                on:touchstart=move |_| scroll.touch(true)
                on:touchend=move |_| scroll.touch(false)
                on:touchcancel=move |_| scroll.touch(false)
                on:scroll=move |_| {
                scroll.on_scroll();
                // Near the earliest shown: show those before.
                if scroll.top() < 600.0 && untrack(|| ctx.earlier()) > 0 {
                    ctx.show_earlier();
                }
            }>
                <div node_ref=scroll.content>
                {move || view.chat.with(std::option::Option::is_none).then(|| view! { <p class="muted center">"Loading…"</p> })}
                {notes}
                {move || match ctx.earlier() {
                    0 => None,
                    n => Some(view! {
                        <p class="center">
                            <button type="button" class="secondary small" on:click=move |_| ctx.show_earlier()>
                                {format!("Show earlier messages ({} more)", format_count(n))}
                            </button>
                        </p>
                    }),
                }}
                <For
                    each=rows
                    // Its shown swipe isn't in its rev (the text is as it was).
                    key=|m| (m.id, m.rev, m.active)
                    children=move |message| {
                        let id = message.id;
                        let is_last = Signal::derive(move || last_id.get() == Some(id));
                        view! { <MessageRow message is_last ctx /> }
                    }
                />
                {move || streaming_id.get().map(|_| view! { <StreamingMessage view ctx /> })}
                </div>
                <div class="chat-floor" node_ref=scroll.floor></div>
            </div>
            <Composer ctx />
            {move || ctx.swipe_list.get().map(|id| view! { <SwipeList id ctx /> })}
        </div>
        </div>
        <SidePanel base />
        </div>
    }
}

/// The arrow keys swipe the last message, unless something else takes
/// them (typing, a dialog): Left and Right show the other swipes,
/// Ctrl+Right writes a new one and Shift+Right continues it.
fn swipe_keys(ctx: &Ctx) {
    let ctx = *ctx;
    let keys = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.default_prevented()
            || ev.alt_key()
            || ev.meta_key()
            || ev.repeat() && ev.ctrl_key()
            || keys_taken()
        {
            return;
        }
        if ctx.swipe_list.get_untracked().is_some() {
            return;
        }
        let done = match (ev.key().as_str(), ev.ctrl_key(), ev.shift_key()) {
            ("ArrowLeft", false, false) => ctx.step_swipe(false, false),
            ("ArrowRight", false, false) => ctx.step_swipe(true, false),
            ("ArrowRight", true, false) => ctx.redo_reply(ChatCommand::Regenerate),
            ("ArrowRight", false, true) => ctx.redo_reply(ChatCommand::Continue),
            _ => false,
        };
        if done {
            ev.prevent_default();
        }
    });
    on_cleanup(move || keys.remove());
}

/// Tab goes to the message box when nothing has the focus (as after Escape
/// in it). Otherwise it moves the focus as usual.
fn tab_to_composer(textarea: NodeRef<html::Textarea>) {
    let keys = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() != "Tab"
            || ev.default_prevented()
            || ev.shift_key()
            || ev.ctrl_key()
            || ev.alt_key()
            || ev.meta_key()
            || keys_taken()
        {
            return;
        }
        let document = document();
        let focused = document.active_element().is_some_and(|el| el.tag_name() != "BODY");
        // A menu, or what covers the chat on a narrow screen, has its own
        // things to go to.
        let covers =
            if narrow_screen() { ".action-menu, .drawer-open, .side-panel.open" } else { ".action-menu" };
        if focused || document.query_selector(covers).ok().flatten().is_some() {
            return;
        }
        if let Some(el) = textarea.get_untracked() {
            ev.prevent_default();
            let _ = el.focus();
        }
    });
    on_cleanup(move || keys.remove());
}

/// Whether the arrow keys belong to something else: a text box (or other
/// field) has the focus, or a dialog (or a picture opened large) is open.
fn keys_taken() -> bool {
    let document = document();
    let field = document.active_element().is_some_and(|el| {
        matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT")
            || el.dyn_ref::<web_sys::HtmlElement>().is_some_and(web_sys::HtmlElement::is_content_editable)
    });
    field || document.query_selector(".modal-backdrop, .search-pop, .picture-viewer").ok().flatten().is_some()
}

/// A finger dragging the last message sideways: its text follows the
/// finger, and let go far enough (or flicked) it shows the next swipe
/// (right to left; past the last, it writes a new one) or the one before.
#[derive(Clone, Copy)]
struct SwipeDrag {
    article: NodeRef<html::Article>,
    start: StoredValue<Option<Touchdown>>,
}

/// Where a finger went down (x, y), when, and once it has moved enough,
/// whether it's going sideways.
type Touchdown = (i32, i32, f64, Option<bool>);

/// How far (px) a finger moves before it's known which way it's going, and
/// how far sideways it takes to swipe.
const DRAG_SLOP: i32 = 10;
const DRAG_SWIPE: i32 = 80;

impl SwipeDrag {
    fn new() -> Self {
        Self { article: NodeRef::new(), start: StoredValue::new(None) }
    }

    /// The text that moves.
    fn content(self) -> Option<web_sys::HtmlElement> {
        self.article.get_untracked()?.query_selector(".msg-content").ok()??.dyn_into().ok()
    }

    fn place(el: &web_sys::HtmlElement, dx: f64, eased: bool) {
        let style = el.style();
        // A finger on it ends any slide still going (which would hold it).
        let _ = style.set_property("animation", "none");
        let _ = style.set_property(
            "transition",
            if eased { "transform 0.18s ease-out, opacity 0.18s ease-out" } else { "none" },
        );
        let _ = style.set_property("transform", &format!("translateX({dx}px)"));
        let _ = style.set_property("opacity", &format!("{}", 1.0 - (dx.abs() / 400.0).min(0.6)));
    }

    /// While a finger drags a message sideways, the chat doesn't scroll.
    fn hold_scroll(self, held: bool) {
        let scroller = self.article.get_untracked().and_then(|a| a.closest(".messages").ok().flatten());
        if let Some(scroller) = scroller.and_then(|s| s.dyn_into::<web_sys::HtmlElement>().ok()) {
            let _ = scroller.style().set_property("overflow-y", if held { "hidden" } else { "" });
        }
    }

    /// Follow a finger across the message. Listened to on the message
    /// itself, and not passively, so a sideways drag can keep the page from
    /// scrolling too.
    fn listen(self, ctx: &Ctx) {
        let ctx = *ctx;
        let on_move =
            Closure::<dyn Fn(web_sys::TouchEvent)>::new(move |ev: web_sys::TouchEvent| self.moved(&ctx, &ev));
        let on_move = StoredValue::new_local(on_move);
        Effect::new(move |_| {
            let Some(article) = self.article.get() else { return };
            let options = web_sys::AddEventListenerOptions::new();
            options.set_passive(false);
            on_move.with_value(|f| {
                let _ = article.add_event_listener_with_callback_and_add_event_listener_options(
                    "touchmove",
                    f.as_ref().unchecked_ref(),
                    &options,
                );
            });
        });
        on_cleanup(move || {
            if let Some(article) = self.article.get_untracked() {
                on_move.with_value(|f| {
                    let _ =
                        article.remove_event_listener_with_callback("touchmove", f.as_ref().unchecked_ref());
                });
            }
        });
    }

    /// Back to where it was.
    fn settle(self) {
        self.hold_scroll(false);
        if let Some(el) = self.content() {
            Self::place(&el, 0.0, true);
        }
    }

    fn down(self, ev: &web_sys::TouchEvent, swipeable: bool) {
        let touches = ev.touches();
        // Not where a finger scrolls or presses something else.
        let on_text = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .is_some_and(|el| el.closest("pre, table, input, textarea, button, a").ok().flatten().is_none());
        let start = touches.get(0).filter(|_| touches.length() == 1 && on_text && swipeable);
        self.start.set_value(start.map(|t| (t.client_x(), t.client_y(), js_sys::Date::now(), None)));
    }

    fn moved(self, ctx: &Ctx, ev: &web_sys::TouchEvent) {
        let Some((x, y, at, sideways)) = self.start.get_value() else { return };
        let Some(touch) = ev.touches().get(0) else { return };
        let (dx, dy) = (touch.client_x() - x, touch.client_y() - y);
        let sideways = sideways.or_else(|| {
            if dx.abs() > DRAG_SLOP && dx.abs() > dy.abs() {
                Some(true)
            } else {
                (dy.abs() > DRAG_SLOP).then_some(false)
            }
        });
        let started = self.start.get_value().is_some_and(|(.., s)| s == Some(true));
        self.start.set_value(Some((x, y, at, sideways)));
        if sideways != Some(true) {
            return;
        }
        if ev.cancelable() {
            ev.prevent_default();
        }
        if !started {
            self.hold_scroll(true);
        }
        // Where there's nothing to go to, it gives way only a little.
        let open =
            ctx.swipeable().is_some_and(
                |(_, active, count, character)| {
                    if dx < 0 { active + 1 < count || character } else { active > 0 }
                },
            );
        let dx = f64::from(dx);
        if let Some(el) = self.content() {
            Self::place(&el, if open { dx } else { dx / 4.0 }, false);
        }
    }

    fn up(self, ctx: &Ctx, ev: &web_sys::TouchEvent) {
        let Some((x, y, at, sideways)) = self.start.get_value() else { return };
        self.start.set_value(None);
        self.hold_scroll(false);
        let Some(touch) = ev.changed_touches().get(0) else { return self.settle() };
        let (dx, dy) = (touch.client_x() - x, touch.client_y() - y);
        let sideways = sideways.unwrap_or(dx.abs() > DRAG_SLOP && dx.abs() > dy.abs());
        let speed = f64::from(dx.abs()) / (js_sys::Date::now() - at).max(1.0);
        let far = dx.abs() >= DRAG_SWIPE || (dx.abs() >= 30 && speed > 0.5);
        if !(sideways && far && ctx.step_swipe(dx < 0, true)) {
            return self.settle();
        }
        // On its way out; what's shown next slides in from the other side.
        let Some(el) = self.content() else { return };
        let width = f64::from(el.offset_width());
        Self::place(&el, if dx < 0 { -width } else { width }, true);
        // If nothing replaces it (the change failed), it comes back.
        gloo_timers::callback::Timeout::new(3000, move || {
            if el.is_connected() {
                Self::place(&el, 0.0, true);
            }
        })
        .forget();
    }
}

/// Each message's size, counted again when the chat (or the tokenizer)
/// changes; the last counts stay until the next arrive.
fn chat_tokens(id: Uuid, view: ChatView) -> Memo<Option<MessageTokens>> {
    let socket = expect_context::<Socket>();
    let counted = LocalResource::new(move || {
        view.chat.with(|c| c.as_ref().map(|c| c.seq));
        socket.version(Resource::Settings);
        socket.version(Resource::Connections);
        api::chat_tokens(id)
    });
    Memo::new(move |last: Option<&Option<MessageTokens>>| {
        counted.get().and_then(Result::ok).or_else(|| last.cloned().flatten())
    })
}

/// The next reply's prompt, for its size: worked out again when the chat,
/// or anything it's made from, changes. The last one stays until then.
fn next_prompt(view: ChatView) -> Memo<Option<AssembledPrompt>> {
    let socket = expect_context::<Socket>();
    let prompt = LocalResource::new(move || {
        view.chat.with(|c| c.as_ref().map(|c| c.seq));
        for r in [
            Resource::Settings,
            Resource::Presets,
            Resource::Connections,
            Resource::Characters,
            Resource::Lorebooks,
            Resource::Regexes,
        ] {
            socket.version(r);
        }
        api::preview_prompt(view.id, None)
    });
    Memo::new(move |last: Option<&Option<AssembledPrompt>>| {
        prompt.get().and_then(Result::ok).or_else(|| last.cloned().flatten())
    })
}

/// The time (ms), ticking a few times a second while a reply is written.
fn generation_clock(view: ChatView) -> RwSignal<f64> {
    let socket = expect_context::<Socket>();
    let now = RwSignal::new(socket.server_now());
    let ticker = StoredValue::new_local(None::<gloo_timers::callback::Interval>);
    Effect::new(move |_| {
        if view.generation.with(Option::is_some) {
            if ticker.with_value(Option::is_none) {
                now.set(socket.server_now());
                ticker.set_value(Some(gloo_timers::callback::Interval::new(100, move || {
                    now.set(socket.server_now());
                })));
            }
        } else {
            ticker.set_value(None);
        }
    });
    now
}

/// The character page's tab last opened beside a chat: Character opens on
/// it next time.
#[derive(Clone, Copy)]
pub struct ChatCharacterTab(RwSignal<String>);

const CHARACTER_TAB_KEY: &str = "shima.chat-character-tab";

impl ChatCharacterTab {
    fn load() -> Self {
        let tab = window()
            .local_storage()
            .ok()
            .flatten()
            .and_then(|s| s.get_item(CHARACTER_TAB_KEY).ok().flatten())
            .unwrap_or_else(|| "card".to_owned());
        Self(RwSignal::new(tab))
    }

    /// A character's page, at the tab last open.
    pub fn href(self, id: Uuid) -> String {
        format!("/characters/{id}?tab={}", self.0.get())
    }

    pub fn set(self, tab: &str) {
        self.0.set(tab.to_owned());
        if let Ok(Some(s)) = window().local_storage() {
            let _ = s.set_item(CHARACTER_TAB_KEY, tab);
        }
    }
}

/// What the chat's own panel pages (Details, Prompt) need from it.
#[derive(Clone, Copy)]
struct ChatTools {
    id: Uuid,
    ctx: Ctx,
    chat_lorebooks: Signal<Vec<Uuid>>,
    other_lorebooks: Signal<Vec<Locked>>,
    lore_off: Signal<(BTreeSet<Uuid>, Vec<Uuid>)>,
    refresh: Signal<u64>,
}

/// The chat's characters, in its panel.
#[component]
pub fn CastPanel() -> impl IntoView {
    let Some(t) = use_context::<ChatTools>() else { return ().into_any() };
    view! {
        <div class="stack">
            <PageHeader><h1>"Cast"</h1></PageHeader>
            <section class="card stack">
                <CastSection ctx=t.ctx />
            </section>
        </div>
    }
    .into_any()
}

/// The cast editor, for a chat.
#[component]
fn CastSection(ctx: Ctx) -> impl IntoView {
    view! {
        <CastEditor
            chat=ctx.view.id
            members=ctx.members
            replies=Signal::derive(move || ctx.view.chat.with(|c| c.as_ref().map(|c| c.header.replies).unwrap_or_default()))
            last_writer=Signal::derive(move || ctx.view.chat.with(|c| {
                let c = c.as_ref()?;
                match &c.messages.last()?.author {
                    Author::Character { character_id, .. } => character_id.or(c.header.lead()),
                    _ => None,
                }
            }))
            run=Callback::new(move |command| ctx.run(command))
            busy=Signal::derive(move || ctx.view.generation.with(Option::is_some))
            error=ctx.error
        />
    }
}

/// What a chat uses, in its panel: its characters and lorebooks (to
/// change), and the regexes it goes through (set elsewhere).
#[component]
pub fn DetailsPanel() -> impl IntoView {
    let Some(t) = use_context::<ChatTools>() else { return ().into_any() };
    let links = links();
    let regexes = move || {
        let list = t.ctx.regexes.get();
        if list.is_empty() {
            return view! { <p class="muted small">"None."</p> }.into_any();
        }
        view! {
            <ul class="lore-picked chat-regexes">
                {list.into_iter().map(|u| {
                    let id = u.script.id;
                    view! {
                        <li class="lore-pick" class:off=!u.enabled>
                            <Icon icon=Ic::Regex />
                            <a class="grow clamp" href=links.to(&format!("/regexes/{id}"))>
                                {u.script.name.clone()}
                                <span class="muted small">{format!(" · {}", regex_summary(&u.script))}</span>
                            </a>
                            {(!u.enabled).then(|| view! { <span class="tag">"off"</span> })}
                            <span class="tag">{u.from.label()}</span>
                        </li>
                    }
                }).collect_view()}
            </ul>
        }
        .into_any()
    };
    view! {
        <div class="stack">
            <PageHeader><h1>"Chat details"</h1></PageHeader>
            <section class="card stack">
            <h2>"Characters"</h2>
            <CastSection ctx=t.ctx />
            </section>
            <section class="card stack">
            <h2>"Author's note"</h2>
            <AuthorsNoteSection view=t.ctx.view />
            </section>
            <section class="card stack">
            <h2>"Summaries"</h2>
            <SummariesSection view=t.ctx.view prompt=t.ctx.prompt tokens=t.ctx.tokens run=Callback::new(move |c| t.ctx.run(c)) />
            </section>
            <section class="card stack">
            <h2>"Lorebooks"</h2>
            <LorebookPicker
                selected=t.chat_lorebooks
                locked=t.other_lorebooks
                on_change=move |ids| t.ctx.run(ChatCommand::SetLorebooks { ids })
                switch=LoreSwitch {
                    off: t.lore_off,
                    set: Callback::new(move |(cards, ids)| t.ctx.run(ChatCommand::SetLoreOff { cards, ids })),
                }
            />
            </section>
            <section class="card stack">
            <h2>"Regexes"</h2>
            <p class="muted small">"In the order they run."</p>
            {regexes}
            </section>
        </div>
    }
    .into_any()
}

/// The prompt the chat's next reply is written from, in its panel.
#[component]
pub fn PromptPanel() -> impl IntoView {
    let Some(t) = use_context::<ChatTools>() else { return ().into_any() };
    let id = t.id;
    view! {
        <div class="stack">
            <PageHeader><h1>"Prompt"</h1></PageHeader>
            <PromptInspector chat=Signal::derive(move || Some(id)) refresh=t.refresh untitled=true />
        </div>
    }
    .into_any()
}

fn markdown(text: &str) -> impl IntoView + use<> {
    view! { <div class="text" inner_html=to_html(text, MESSAGES)></div> }
}

/// A reply's reasoning, folded away until it's opened. Whether it's open
/// is kept by `key` (message and swipe), so it stays as it was when the
/// streamed reply becomes the saved one.
#[component]
fn Reasoning(
    ctx: Ctx,
    key: (Uuid, usize),
    #[prop(into)] text: Signal<String>,
    /// How long it took (ms), once that's known.
    #[prop(into)]
    took: Signal<Option<u64>>,
) -> impl IntoView {
    let open = ctx.reasoning_open.with_value(|o| o.contains(&key));
    let title = move || match took.get() {
        // As the message's own time is shown (`MessageStats`).
        #[allow(clippy::cast_precision_loss)]
        Some(ms) => format!("Reasoned for {:.1}s", ms as f64 / 1000.0),
        None => "Reasoning".into(),
    };
    let toggled = move |ev: leptos::ev::Event| {
        let open = event_target::<web_sys::HtmlDetailsElement>(&ev).open();
        ctx.reasoning_open.update_value(|o| {
            if open {
                o.insert(key);
            } else {
                o.remove(&key);
            }
        });
    };
    // Always there, hidden while there's none: what's shown after it in the
    // message is placed by it.
    view! {
        <details class="reasoning" open=open on:toggle=toggled hidden=move || text.with(|t| t.trim().is_empty())>
            <summary>{title}</summary>
            {move || text.with(|t| (!t.trim().is_empty()).then(|| markdown(t)))}
        </details>
    }
}

#[component]
fn StreamingMessage(view: ChatView, ctx: Ctx) -> impl IntoView {
    let name = view
        .generation
        .with_untracked(|g| g.as_ref().map(|g| g.author.name().to_owned()).unwrap_or_default());
    let author = view.generation.with_untracked(|g| g.as_ref().map(|g| g.author.clone()));
    let text =
        Memo::new(move |_| view.generation.with(|g| g.as_ref().map(|g| g.text.clone()).unwrap_or_default()));
    let reasoning = Memo::new(move |_| {
        view.generation.with(|g| g.as_ref().map(|g| g.reasoning.clone()).unwrap_or_default())
    });
    let place = Signal::derive(move || view.chat.with(|c| c.as_ref().map(|c| c.messages.len())));
    let tokens = live_tokens(Signal::derive(move || text.with(|t| (!t.is_empty()).then(|| t.clone()))));
    let took = Signal::derive(move || {
        let started = view.generation.with(|g| g.as_ref().map(|g| g.started_at))?;
        Some(((ctx.now.get() - crate::util::ms_to_js(started)) / 1000.0).max(0.0))
    });
    // Under the avatar, or without one under the message.
    let stats = move || view! { <MessageStats place tokens took level=Signal::stored(None) /> };
    view! {
        <article class="msg char streaming">
            <div class="msg-side">
            {move || author.as_ref().map(|a| ctx.character_pictures(a))}
            {move || ctx.details_beside.get().then(stats)}
            </div>
            <div class="body">
                <header><span class="name">{name}</span></header>
                // A new message takes the generation's id.
                <Reasoning ctx key=(view.generation.with_untracked(|g| g.as_ref().map(|g| g.id)).unwrap_or_default(), 0)
                    text=reasoning took=Signal::derive(move || view.generation.with(|g| g.as_ref().and_then(|g| g.reasoning_ms))) />
                // Reads only `text`: also reading a memo made from it would
                // be a diamond, which can miss its changes.
                {move || text.with(|t| if t.is_empty() {
                    view! { <p class="muted typing">"…"</p> }.into_any()
                } else {
                    markdown(&ctx.shown(t, true, || 0)).into_any()
                })}
                <div class="msg-foot">{move || (!ctx.details_beside.get()).then(stats)}</div>
            </div>
        </article>
    }
}

/// What a message shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// A new swipe, being written.
    NewSwipe,
    /// Its text, with more being written onto it.
    Continued,
    Editing,
    Saved,
}

#[component]
fn MessageRow(message: Message, is_last: Signal<bool>, ctx: Ctx) -> impl IntoView {
    let id = message.id;
    let is_character = message.author.is_character();
    let persona_id = match &message.author {
        Author::User { persona_id, .. } => *persona_id,
        _ => None,
    };
    // Who to show as its author when it's edited: none, for a reply by several.
    let author_character = match &message.author {
        Author::Character { character_id, .. } => {
            character_id.or_else(|| ctx.members.with_untracked(|m| m.first().map(|m| m.id)))
        }
        _ => None,
    };
    let author = message.author.clone();
    let name = message.author.name().to_owned();
    let editing = Memo::new(move |_| ctx.drafts.with(|d| d.contains_key(&id)));
    let swipe = message.current().clone();
    let (active, count, rev) = (message.active, message.swipes.len(), message.rev);
    let hidden = message.hidden;
    // The shown swipe's.
    let files = message.current().attachments.clone();
    // Files being uploaded to attach to it.
    let uploading = RwSignal::new(0_usize);
    let links = links();
    let is_first =
        move || ctx.view.chat.with(|c| c.as_ref().and_then(|c| c.messages.first()).map(|m| m.id)) == Some(id);

    // While a swipe or continue is being written into this message, show it.
    let live = move || ctx.view.generation.get().filter(|g| g.target == Some(id));
    let base_text = swipe.text.clone();
    let base_reasoning = swipe.reasoning.clone();
    let live_base = swipe.text.clone();
    let depth = ctx.depth_of(id);
    let took = swipe.gen_info.as_ref().and_then(|g| g.reasoning_ms);
    // What's shown changes as a whole (so it can slide in) only when this
    // does; the text within updates in place.
    let mode = Memo::new(move |_| match live() {
        Some(g) if g.kind == GenerationKind::Swipe => Shown::NewSwipe,
        Some(_) => Shown::Continued,
        None if editing.get() => Shown::Editing,
        None => Shown::Saved,
    });
    // Shown another swipe just now: it slides in from that side.
    let arrived = ctx
        .swipe_motion
        .try_update_value(|m| m.take_if(|(m, swipe, ..)| *m == id && *swipe == active))
        .flatten()
        .map(|(.., forward, quick)| {
            let from = if forward { "slide-from-right" } else { "slide-from-left" };
            if quick { format!("{from} quick") } else { from.to_owned() }
        });
    // It slides in once: shown again (after an edit), it's just there.
    let arrived = StoredValue::new(arrived);
    // The shown text is worked out before `view!`: what's read inside its
    // blocks isn't tracked by this closure.
    let body = move || match mode.get() {
        Shown::NewSwipe => view! {
            <div class="msg-content slide-from-right">
                // The new swipe goes after the others.
                <Reasoning ctx key=(id, count)
                    text=Signal::derive(move || live().map(|g| g.reasoning).unwrap_or_default())
                    took=Signal::derive(move || live().and_then(|g| g.reasoning_ms)) />
                {move || live().map(|g| if g.text.is_empty() {
                    view! { <p class="muted typing">"…"</p> }.into_any()
                } else {
                    markdown(&ctx.shown(&g.text, true, || 0)).into_any()
                })}
            </div>
        }
        .into_any(),
        // As saved, with what's written added: the same reasoning block (by
        // its key), so it stays open or closed as it was.
        Shown::Continued => {
            let base_text = base_text.clone();
            let base_reasoning = base_reasoning.clone();
            view! {
                <div class="msg-content">
                    <Reasoning ctx key=(id, active)
                        text=Signal::derive(move || {
                            more_reasoning(&base_reasoning, &live().map(|g| g.reasoning).unwrap_or_default())
                        })
                        // While the new reasoning goes on, it's not done.
                        took=Signal::derive(move || match live() {
                            Some(g) if !g.reasoning.trim().is_empty() && g.reasoning_ms.is_none() => None,
                            g => more_reasoning_ms(took, g.and_then(|g| g.reasoning_ms)),
                        }) />
                    {move || live().map(|g| markdown(&ctx.shown(&format!("{}{}", base_text, g.text), true, || 0)))}
                </div>
            }
            .into_any()
        }
        Shown::Editing => view! { <Editor id swipe=active rev ctx /> }.into_any(),
        Shown::Saved => {
            let text = ctx.shown(&swipe.text, is_character, move || depth.get());
            view! {
                <div class=format!("msg-content {}", arrived.try_update_value(Option::take).flatten().unwrap_or_default())>
                    <Reasoning ctx key=(id, active) text=swipe.reasoning.clone() took=took />
                    {markdown(&text)}
                </div>
            }
            .into_any()
        }
    };
    let drag = SwipeDrag::new();
    drag.listen(&ctx);

    let text_for_edit = StoredValue::new(message.text().to_owned());
    let start_edit = move || {
        let text = text_for_edit.get_value();
        let drafts = ctx.drafts;
        ctx.scroll.keep_still(id, move || {
            drafts.update(|d| {
                d.insert(id, text);
            });
        });
    };
    let branch = move || {
        let error = ctx.error;
        let chat_id = ctx.view.id;
        spawn_local(async move {
            match api::branch_chat(chat_id, &BranchChat { message_id: id }).await {
                Ok(chat) => links.go_chat(chat.id),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    // Each action, if it can be done to this message.
    let action = move |a: MessageAction| {
        let (label, icon) = action_look(a);
        match a {
            MessageAction::Edit => Some(MenuItem::new(label, icon, start_edit)),
            MessageAction::Swipes => Some(
                MenuItem::new(label, icon, move || ctx.swipe_list.set(Some(id)))
                    .note(count.to_string(), None),
            ),
            MessageAction::AddAbove => Some(MenuItem::new(label, icon, move || ctx.insert_above(id))),
            MessageAction::Branch => Some(MenuItem::new(label, icon, branch)),
            MessageAction::AddFiles => Some(MenuItem::new(label, icon, move || {
                crate::attachments::pick_files(move |picked| {
                    let (chat, error) = (ctx.view.id, ctx.error);
                    error.set(None);
                    uploading.try_set(picked.len());
                    spawn_local(async move {
                        let attachments = crate::attachments::upload(chat, picked, error).await;
                        uploading.try_set(0);
                        if !attachments.is_empty() {
                            ctx.socket.command(
                                chat,
                                ChatCommand::Attach { message_id: id, swipe: active, attachments },
                                move |r| {
                                    if let Err(e) = r {
                                        error.set(Some(e));
                                    }
                                },
                            );
                        }
                    });
                });
            })),
            MessageAction::Hide => {
                let set = move || ctx.run(ChatCommand::SetHidden { message_id: id, hidden: !hidden });
                Some(if hidden {
                    MenuItem::new("Show in the prompt", Ic::Eye, set)
                } else {
                    MenuItem::new(label, icon, set)
                })
            }
            // Swipes belong to the last message (the one replies swipe).
            MessageAction::DeleteSwipe => (count > 1 && is_last.get_untracked()).then(|| {
                MenuItem::new(label, icon, move || {
                    confirm("Delete the swipe shown? The others stay.", Yes::Danger("Delete"), move || {
                        ctx.run(ChatCommand::DeleteSwipe { message_id: id, swipe: active });
                    });
                })
                .danger()
            }),
            MessageAction::DeleteMessage => Some(
                MenuItem::new(label, icon, move || {
                    let question = if count > 1 {
                        format!("Delete this message, with all {count} of its swipes?")
                    } else {
                        "Delete this message?".to_owned()
                    };
                    confirm(question, Yes::Danger("Delete"), move || {
                        ctx.run(ChatCommand::DeleteMessage { message_id: id });
                    });
                })
                .danger(),
            ),
        }
    };
    // Which are buttons and which are in the menu (the layout's).
    // What messages show, and which actions are buttons (the settings').
    let shown =
        Memo::new(move |_| ctx.settings.with(|s| s.as_ref().map(|s| s.messages.clone()).unwrap_or_default()));
    let shows = move |d: Detail| shown.with(|m| m.shows(d));
    let arranged = Memo::new(move |_| shown.with(|m: &MessageSettings| (m.buttons.clone(), m.menu.clone())));
    let buttons = move || {
        is_last.track();
        arranged
            .get()
            .0
            .into_iter()
            .filter_map(action)
            .map(|item| {
                let MenuItem { label, icon, danger, action, .. } = item;
                view! {
                    <button class="icon" class:danger=danger title=label.clone() aria-label=label
                        on:click=move |_| action.run(())>
                        <Icon icon />
                    </button>
                }
            })
            .collect_view()
    };
    let menu = move || arranged.get_untracked().1.into_iter().filter_map(action).collect::<Vec<_>>();
    let has_menu = move || {
        is_last.track();
        arranged.with(|(_, m)| m.iter().any(|a| action(*a).is_some()))
    };

    let generating = move || ctx.view.generation.with(Option::is_some);
    // Swipes: only on the last message, which is the one replies swipe.
    let swipes = move || {
        let arrows = is_last.get() && !editing.get() && (is_character || count > 1);
        // Elsewhere, just their count, if it's shown: on replies even when
        // there's one; on yours only when there are more.
        if !arrows {
            return ((is_character || count > 1) && !editing.get() && shows(Detail::SwipeCount)).then(|| {
                view! {
                    <div class="swipes">
                        <button class="swipe-count" title="All swipes" on:click=move |_| ctx.swipe_list.set(Some(id))>
                            {format!("{}/{}", active + 1, count)}
                        </button>
                    </div>
                }
                .into_any()
            });
        }
        Some({
            view! {
                <div class="swipes">
                    <button class="icon" title="Previous swipe (Left)" disabled=move || active == 0 || generating()
                        on:click=move |_| { ctx.step_swipe(false, false); }>
                        <Icon icon=Ic::Back />
                    </button>
                    <button class="swipe-count" title="All swipes"
                        on:click=move |_| ctx.swipe_list.set(Some(id))>
                        // A new swipe being written goes at the end; it counts
                        // once its text starts arriving (if none comes, it
                        // isn't kept).
                        {move || match live() {
                            Some(g) if g.kind == GenerationKind::Swipe => {
                                let arrived = !(g.text.is_empty() && g.reasoning.is_empty());
                                format!("{}/{}", count + 1, if arrived { count + 1 } else { count })
                            }
                            _ => format!("{}/{}", active + 1, count),
                        }}
                    </button>
                    <button class="icon" title="Next swipe (Right)" disabled={move || active + 1 >= count || generating()}
                        on:click=move |_| { ctx.step_swipe(true, false); }>
                        <Icon icon=Ic::Forward />
                    </button>
                    {is_character.then(|| view! {
                        <button class="icon" title="Generate a new swipe (Ctrl+Right)" disabled=generating
                            on:click=move |_| ctx.run(ChatCommand::Regenerate)>
                            <Icon icon=Ic::Regenerate />
                        </button>
                        <button class="icon" title="Continue this reply (Shift+Right)" disabled=generating
                            on:click=move |_| ctx.run(ChatCommand::Continue)>
                            <Icon icon=Ic::Continue />
                        </button>
                    })}
                </div>
            }
            .into_any()
        })
    };
    let created = swipe.created_at;
    // Its size, or while a swipe or continue is written into it, that text's.
    let live_text = Signal::derive(move || {
        live()
            .map(|g| if g.kind == GenerationKind::Swipe { g.text } else { format!("{live_base}{}", g.text) })
    });
    let live_count = live_tokens(live_text);
    let stored = ctx.tokens_of(id);
    let tokens = Signal::derive(move || {
        if !shows(Detail::Tokens) {
            None
        } else if live_text.with(Option::is_some) {
            live_count.get()
        } else {
            stored.get()
        }
    });
    let gen_info = swipe.gen_info.clone();
    // Seconds it took, or (while a swipe or continue is written into it) so far.
    let took = Signal::derive(move || match live() {
        _ if !shows(Detail::Timer) => None,
        Some(g) => Some(((ctx.now.get() - crate::util::ms_to_js(g.started_at)) / 1000.0).max(0.0)),
        None => gen_info.as_ref().map(|g| crate::util::ms_to_js(g.elapsed_ms) / 1000.0),
    });
    let gen_info = swipe.gen_info.clone();
    let place = Signal::derive(move || {
        if shows(Detail::Number) {
            ctx.view.chat.with(|c| c.as_ref().and_then(|c| c.index_of(id)))
        } else {
            None
        }
    });
    // Under the avatar, or without one under the message.
    let level = Signal::derive(move || {
        if shows(Detail::SummaryLevel) { ctx.summary_levels.with(|l| l.get(&id).copied()) } else { None }
    });
    let stats = move || view! { <MessageStats place tokens took level /> };
    let time_title = match &swipe.gen_info {
        Some(g) => format!("{} · {} · {}", when(created), g.connection, g.model),
        None => when(created),
    };

    // Who it's from, while editing: the chat's characters, then the
    // persona you're using and the others who wrote in this chat.
    let recent = recent();
    let author_personas = Signal::derive(move || {
        let current = ctx.persona().map(|p| p.id);
        let spoke: HashSet<Uuid> = ctx.view.chat.with(|c| {
            c.as_ref()
                .map(|c| {
                    c.messages
                        .iter()
                        .filter_map(|m| match &m.author {
                            Author::User { persona_id, .. } => *persona_id,
                            _ => None,
                        })
                        .collect()
                })
                .unwrap_or_default()
        });
        let mut personas = ctx.settings.with(|s| s.as_ref().map(|s| s.personas.clone()).unwrap_or_default());
        personas.retain(|p| Some(p.id) == current || spoke.contains(&p.id));
        recent.sort(&mut personas, Used::Persona, |p| p.id, current);
        personas
            .into_iter()
            .map(|p| Pick {
                key: p.id.to_string(),
                title: p.name.clone(),
                detail: Some(if Some(p.id) == current { "current persona" } else { "persona" }.to_owned()),
                lead: Some(Lead::Avatar { name: p.name.clone(), url: api::persona_avatar_url(&p) }),
            })
            .collect::<Vec<_>>()
    });
    let author_characters = Signal::derive(move || ctx.character_picks());
    let first_author: Vec<String> = match &message.author {
        Author::Character { .. } => author_character.map(character_key).into_iter().collect(),
        Author::Cast { members, .. } => members.iter().map(|m| character_key(m.character_id)).collect(),
        Author::User { persona_id, .. } => persona_id.map(|p| p.to_string()).into_iter().collect(),
        Author::System => Vec::new(),
    };
    let first_author = StoredValue::new(first_author);
    let author_keys = Signal::derive(move || {
        ctx.authors.with(|a| a.get(&id).cloned()).unwrap_or_else(|| first_author.get_value())
    });
    let set_author = Callback::new(move |keys: Vec<String>| {
        let same = first_author.with_value(|f| *f == keys);
        ctx.authors.update(|a| {
            if same {
                a.remove(&id);
            } else {
                a.insert(id, keys);
            }
        });
    });
    let header = {
        let name = name.clone();
        move || {
            if editing.get() {
                view! {
                    <AuthorPicker
                        characters=author_characters
                        personas=author_personas
                        chosen=author_keys
                        fallback=name.clone()
                        on_change=set_author
                    />
                    <span class="actions editing">
                        <button class="icon" title="Move up" disabled=is_first
                            on:click=move |_| ctx.move_editing(id, true)>
                            <Icon icon=Ic::Up />
                        </button>
                        <button class="icon" title="Move down" disabled=move || is_last.get()
                            on:click=move |_| ctx.move_editing(id, false)>
                            <Icon icon=Ic::Down />
                        </button>
                        <button class="secondary small" on:click=move |_| ctx.cancel_edit(id)>"Cancel"</button>
                        <button class="small" on:click=move |_| ctx.save_edit(id, active, rev)>"Save"</button>
                    </span>
                }
                .into_any()
            } else {
                view! {
                    <span class="name">{name.clone()}</span>
                    {shows(Detail::Time).then(|| view! {
                        <span class="muted small nowrap" title=time_title.clone()>{move || ago(created)}</span>
                    })}
                    {gen_info.as_ref().map(|g| reply_icons(g, shows(Detail::Provider), shows(Detail::StopReason)))}
                    {hidden.then(|| view! {
                        <span class="msg-hidden muted small nowrap" title="Hidden from the prompt: replies and summaries leave it out">
                            <Icon icon=Ic::EyeOff />"Hidden"
                        </span>
                    })}
                    <span class="actions">
                        {buttons}
                        {move || has_menu().then(|| view! { <Menu items=menu title="More for this message" /> })}
                    </span>
                }
                .into_any()
            }
        }
    };

    view! {
        <article class="msg" class:char=is_character class:user=!is_character class:editing=editing
            class:hidden-msg=hidden data-msg=id.to_string()
            node_ref=drag.article
            on:touchstart=move |ev| drag.down(&ev, is_last.get_untracked() && ctx.swipeable().is_some())
            on:touchend=move |ev| drag.up(&ctx, &ev)
            on:touchcancel=move |_| {
                drag.start.set_value(None);
                drag.settle();
            }
        >
            <div class="msg-side">
            {
                let name = name.clone();
                move || {
                    // Being edited, the author picked so far.
                    if let Some(picked) = ctx.authors.with(|a| a.get(&id).and_then(|keys| ctx.picked_avatars(keys))) {
                        return picked;
                    }
                    if is_character {
                        return ctx.character_pictures(&author);
                    }
                    let url = ctx.settings.with(|s| {
                        let p = s.as_ref()?.personas.iter().find(|p| Some(p.id) == persona_id)?;
                        api::persona_avatar_url(p)
                    });
                    view! { <ShownAvatar name=name.clone() url /> }.into_any()
                }
            }
            {move || ctx.details_beside.get().then(stats)}
            </div>
            <div class="body">
                <header>{header}</header>
                {body}
                // A new swipe being written has none yet.
                {move || (!files.is_empty() && mode.get() != Shown::NewSwipe).then(|| {
                    let remove = move |attachment_id| {
                        ctx.run(ChatCommand::Detach { message_id: id, swipe: active, attachment_id });
                    };
                    view! { <Attachments chat=ctx.view.id files=files.clone() remove /> }
                })}
                {move || (uploading.get() > 0).then(|| view! {
                    <p class="attach-uploading muted small">
                        {match uploading.get() {
                            1 => "Uploading a file…".to_owned(),
                            n => format!("Uploading {n} files…"),
                        }}
                    </p>
                })}
                <div class="msg-foot">
                    {move || (!ctx.details_beside.get()).then(stats)}
                    {swipes}
                </div>
            </div>
        </article>
    }
}

/// A message's text, while it's edited. Save and Cancel are in the
/// message's header.
#[component]
fn Editor(id: Uuid, swipe: usize, rev: u64, ctx: Ctx) -> impl IntoView {
    let text = RwSignal::new(ctx.drafts.with_untracked(|d| d.get(&id).cloned()).unwrap_or_default());
    // Sized to the text (up to most of the screen, then it scrolls inside),
    // growing as you type; focused and scrolled into view when it opens.
    let area = NodeRef::<html::Textarea>::new();
    Effect::new(move |_| {
        let Some(el) = area.get() else { return };
        // `bind:value` may not have filled it in yet: measure the real text.
        el.set_value(&text.get_untracked());
        fit_textarea(&el);
        let focus = web_sys::FocusOptions::new();
        focus.set_prevent_scroll(true);
        let _ = el.focus_with_options(&focus);
        let _ = el.set_selection_range(0, 0);
        // Its message stays put (see `ChatScroll::keep_still`); only if its
        // header, with Save and Cancel, is out of sight (a message just added
        // above another) does the list move, as little as it takes.
        if let Some(header) =
            el.closest("article").ok().flatten().and_then(|a| a.query_selector("header").ok().flatten())
        {
            ctx.scroll.yours_for(300.0);
            let options = web_sys::ScrollIntoViewOptions::new();
            options.set_block(web_sys::ScrollLogicalPosition::Nearest);
            header.scroll_into_view_with_scroll_into_view_options(&options);
        }
    });
    let on_keydown = move |ev: leptos::ev::KeyboardEvent| match ev.key().as_str() {
        "Escape" => ctx.cancel_edit(id),
        "Enter" if ev.ctrl_key() || ev.meta_key() => {
            ev.prevent_default();
            ctx.save_edit(id, swipe, rev);
        }
        _ => {}
    };
    view! {
        <div class="stack tight">
            <textarea
                class="edit"
                aria-label="Message text"
                node_ref=area
                rows=3
                bind:value=text
                on:input=move |ev| {
                    let value = event_target_value(&ev);
                    ctx.drafts.update_untracked(|d| {
                        d.insert(id, value);
                    });
                    if let Some(el) = area.get_untracked() {
                        // Shorter text mustn't pull the list up under you.
                        let top = ctx.scroll.top();
                        fit_textarea(&el);
                        ctx.scroll.hold_at(top);
                    }
                }
                on:keydown=on_keydown
            ></textarea>
            <span class="hint">"Ctrl+Enter saves, Esc cancels"</span>
        </div>
    }
}

/// Every swipe of a message: to read, reorder, show, add or delete.
#[component]
fn SwipeList(id: Uuid, ctx: Ctx) -> impl IntoView {
    let message = Memo::new(move |_| ctx.view.chat.with(|c| c.as_ref().and_then(|c| c.message(id).cloned())));
    // Gone (deleted elsewhere): close.
    Effect::new(move |_| {
        if message.with(Option::is_none) {
            ctx.swipe_list.set(None);
        }
    });
    let close = move || ctx.swipe_list.set(None);
    let depth = ctx.depth_of(id);
    let rows = move || {
        let Some(m) = message.get() else { return ().into_any() };
        let count = m.swipes.len();
        m.swipes
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                let shown = i == m.active;
                // Worked out here: reads inside `view!` blocks aren't tracked.
                let text = ctx.shown(&s.text, m.author.is_character(), move || depth.get());
                view! {
                    <li class="swipe-item" class:shown=shown>
                        <div class="swipe-head">
                            <span class="swipe-title">
                                <strong>{format!("Swipe {}", i + 1)}</strong>
                                {shown.then(|| view! { <span class="tag">"shown"</span> })}
                                <span class="muted small" title=when(s.created_at)>{move || ago(s.created_at)}</span>
                                // Which model wrote it: for comparing models across swipes.
                                {s.gen_info.as_ref().map(|g| view! {
                                    <span class="muted small swipe-model" title=format!("{} · {}", g.connection, g.model)>{g.model.clone()}</span>
                                })}
                            </span>
                            <span class="swipe-actions">
                            <button class="icon" title="Show this swipe" disabled=shown
                                on:click=move |_| ctx.run(ChatCommand::SelectSwipe { message_id: id, swipe: i })>
                                <Icon icon=Ic::Check />
                            </button>
                            <button class="icon" title="Move up" disabled=i == 0
                                on:click=move |_| ctx.run(ChatCommand::MoveSwipe { message_id: id, from: i, to: i - 1 })>
                                <Icon icon=Ic::Up />
                            </button>
                            <button class="icon" title="Move down" disabled=i + 1 == count
                                on:click=move |_| ctx.run(ChatCommand::MoveSwipe { message_id: id, from: i, to: i + 1 })>
                                <Icon icon=Ic::Down />
                            </button>
                            <button class="icon" disabled=count == 1
                                title=if count == 1 { "The only swipe can't be deleted" } else { "Delete this swipe" }
                                on:click=move |_| confirm("Delete this swipe?", Yes::Danger("Delete"), move || {
                                    ctx.run(ChatCommand::DeleteSwipe { message_id: id, swipe: i });
                                })>
                                <Icon icon=Ic::Trash />
                            </button>
                            </span>
                        </div>
                        // Roughly past the height it's cut to: fade it out.
                        <div class="swipe-text" class:long={s.text.len() > 420 || s.text.lines().count() > 6}>
                            {if s.text.trim().is_empty() {
                                view! { <p class="muted">"(empty)"</p> }.into_any()
                            } else {
                                markdown(&text).into_any()
                            }}
                        </div>
                    </li>
                }
            })
            .collect_view()
            .into_any()
    };
    view! {
        <Modal title="Swipes" class="wide" on_close=close>
            <ul class="swipe-items">{rows}</ul>
            <div class="row">
                <button class="secondary" title="Add an empty swipe at the end"
                    on:click=move |_| ctx.run(ChatCommand::AddSwipe { message_id: id })>
                    <Icon icon=Ic::Plus />
                    "New swipe"
                </button>
            </div>
        </Modal>
    }
}

/// What the composer's text becomes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Submit {
    /// Add it and ask for a reply.
    Send,
    /// Only add it.
    Post,
    /// Add it as the character, then have the model carry on writing it.
    PostAndContinue,
    /// Add it and ask this character alone for a reply.
    SendTo(Uuid),
}

#[component]
fn Composer(ctx: Ctx) -> impl IntoView {
    let text = RwSignal::new(String::new());
    let view = ctx.view;
    let run = Callback::new(move |c| ctx.run(c));
    let navigate = StoredValue::new(use_navigate());
    let details = Callback::new(move |()| {
        navigate.get_value()(&format!("/chat/{}/details", view.id), NavigateOptions::default());
    });
    let generating = move || view.generation.with(Option::is_some);
    let textarea = NodeRef::<html::Textarea>::new();
    tab_to_composer(textarea);
    // As tall as the text, also when it's cleared by sending.
    Effect::new(move |_| {
        let text = text.get();
        if let Some(el) = textarea.get() {
            // `bind:value` may not have put it in yet: measure the real text.
            if el.value() != text {
                el.set_value(&text);
            }
            fit_textarea(&el);
        }
    });
    let personas = move || ctx.settings.with(|s| s.as_ref().map(|s| s.personas.clone()).unwrap_or_default());
    let playing = move || ctx.persona().map(|p| p.id);
    let recent = recent();
    // Who you write as, picked as a message's author is: a character, or
    // one of your personas (picking one makes it the chat's persona). The
    // picture beside the box is theirs.
    let writing_as = RwSignal::new(None::<Uuid>);
    // A character taken out of the chat can't be written as.
    let as_character = Memo::new(move |_| writing_as.get().and_then(|id| ctx.member(id)));
    let me = expect_context::<UserInfo>();
    let username = StoredValue::new(me.username.clone());
    let current = move || ctx.persona();
    let display = move |p: &Persona| {
        if p.name.trim().is_empty() { username.get_value() } else { p.name.clone() }
    };
    let avatar = move || {
        if let Some(m) = as_character.get() {
            return view! { <Avatar name=m.name url=m.picture /> };
        }
        let p = current();
        let name = p.as_ref().map_or_else(|| username.get_value(), display);
        let url = p.as_ref().and_then(api::persona_avatar_url);
        view! { <Avatar name url /> }
    };
    let writer_items = Signal::derive(move || {
        let mut items = ctx.character_picks();
        let mut personas = personas();
        // With no personas, you write as yourself.
        if personas.is_empty() {
            items.push(Pick {
                key: "me".into(),
                title: username.get_value(),
                detail: Some("you".into()),
                lead: Some(Lead::Avatar { name: username.get_value(), url: None }),
            });
        }
        let playing = playing();
        recent.sort(&mut personas, Used::Persona, |p| p.id, playing);
        items.extend(personas.into_iter().map(|p| Pick {
            key: p.id.to_string(),
            title: display(&p),
            detail: Some(if Some(p.id) == playing { "current persona" } else { "persona" }.to_owned()),
            lead: Some(Lead::Avatar { name: display(&p), url: api::persona_avatar_url(&p) }),
        }));
        items
    });
    let writer = Signal::derive(move || {
        if let Some(m) = as_character.get() {
            Some(character_key(m.id))
        } else {
            Some(playing().map_or_else(|| "me".to_owned(), |id| id.to_string()))
        }
    });
    let pick_writer = move |key: String| {
        if let Some(id) = key_character(&key) {
            writing_as.set(Some(id));
            return;
        }
        writing_as.set(None);
        if let Ok(id) = Uuid::parse_str(&key)
            && Some(id) != playing()
        {
            ctx.run(ChatCommand::SetPersona { id: Some(id) });
        }
    };

    let submit = move |how: Submit| {
        if generating() || ctx.socket.saves.flushing.get_untracked() {
            return;
        }
        let message = text.get_untracked();
        text.set(String::new());
        let error = ctx.error;
        error.set(None);
        let as_character = as_character.get_untracked().map(|m| m.id);
        let command = match how {
            Submit::Send => ChatCommand::Send { text: message.clone(), as_character, reply_as: None },
            Submit::SendTo(id) => {
                ChatCommand::Send { text: message.clone(), as_character, reply_as: Some(id) }
            }
            Submit::Post | Submit::PostAndContinue => {
                ChatCommand::Post { text: message.clone(), as_character }
            }
        };
        let sending = ctx.scroll.sending;
        sending.set_value(true);
        ctx.socket.command(view.id, command, move |r| {
            // In the list by now, or not coming.
            sending.try_set_value(false);
            match r {
                Ok(()) if how == Submit::PostAndContinue => ctx.run(ChatCommand::Continue),
                Ok(()) => {}
                Err(e) => {
                    // Give the text back so it isn't lost.
                    if text.get_untracked().is_empty() {
                        text.set(message);
                    }
                    error.set(Some(e));
                }
            }
        });
    };
    // Enter and the main button: Send as you, Post as the character (whose
    // reply you're writing); the other ways are in the menu beside it.
    let main = move || if as_character.with(Option::is_some) { Submit::Post } else { Submit::Send };
    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        submit(main());
    };
    let on_keydown = move |ev: leptos::ev::KeyboardEvent| {
        if ev.key() == "Enter" && !ev.shift_key() && !ev.is_composing() && !coarse_pointer() {
            ev.prevent_default();
            submit(main());
        }
        // Out of the box, so the chat's keys work (see `swipe_keys`).
        if ev.key() == "Escape"
            && !ev.is_composing()
            && let Some(el) = textarea.get_untracked()
        {
            let _ = el.blur();
        }
    };
    let more = move || {
        let mut items = if as_character.with_untracked(Option::is_some) {
            vec![
                MenuItem::new("Send", Ic::Send, move || submit(Submit::Send)).note("then the replies", None),
                MenuItem::new("Post and continue", Ic::Continue, move || submit(Submit::PostAndContinue))
                    .note("the model carries on", None),
            ]
        } else {
            vec![MenuItem::new("Post", Ic::Post, move || submit(Submit::Post)).note("no reply", None)]
        };
        // With several characters: a reply from one, muted or not.
        let members = ctx.members.get_untracked();
        if members.len() > 1 {
            items.extend(members.into_iter().map(|m| {
                MenuItem::new(format!("Only {} replies", m.name), Ic::Send, move || {
                    submit(Submit::SendTo(m.id));
                })
            }));
        }
        items
    };

    view! {
        <div class="composer-wrap">
            {move || ctx.error.get().map(|e| view! { <p class="error small">{e}</p> })}
            {move || view.failure.get().map(|e| view! { <p class="error small">{format!("The reply failed: {e}")}</p> })}
            <SummaryStatus view run />
            // Laid out like a posted message: the picture at the top left, then
            // who it's from (and what the reply is written with), then the text.
            <div class="composer-main">
            <span class="composer-avatar">{avatar}</span>
            <div class="composer-body">
            <div class="row tools">
                <Choose
                    class="plain"
                    label="Write as"
                    title="Who you write as: a character, or one of your personas"
                    search="Search"
                    items=writer_items
                    current=writer
                    on_pick=pick_writer
                />
                <span class="grow"></span>
                <ReplyWith
                    next=ctx.next
                    character_id=Signal::derive(move || view.chat.with(|c| c.as_ref().and_then(|c| c.header.lead())))
                    error=ctx.error
                >
                    <PromptMenu view prompt=ctx.prompt run details />
                </ReplyWith>
            </div>
            <form class="composer" on:submit=on_submit>
                <textarea
                    node_ref=textarea
                    bind:value=text
                    rows=1
                    placeholder=move || if let Some(m) = as_character.get() {
                        format!("Write as {}…", m.name)
                    } else {
                        "Write a message…".to_owned()
                    }
                    on:keydown=on_keydown
                ></textarea>
                {move || if generating() {
                    view! { <button type="button" class="danger" on:click=move |_| ctx.stop()>"Stop"</button> }.into_any()
                } else {
                    // Replies wait for open editors to save (see `autosave`).
                    let saving = ctx.socket.saves.flushing;
                    view! {
                        <span class="split-button">
                            <button type="submit" disabled=saving>
                                {move || if saving.get() {
                                    "Saving changes…"
                                } else if as_character.with(Option::is_some) {
                                    "Post"
                                } else {
                                    "Send"
                                }}
                            </button>
                            <Menu items=more title="More ways to send" icon=Ic::Chevron class="split-toggle" disabled=saving />
                        </span>
                    }
                    .into_any()
                }}
            </form>
            </div>
            </div>
        </div>
    }
}

/// How many pixels past the view the floor may hold before it's lowered to
/// it (see `ChatScroll::fit`).
const HOLD_SLACK: f64 = 3.0;

/// A reply being written: its id, kind and target, and whether its text
/// has started arriving.
type Started = (Uuid, GenerationKind, Option<Uuid>, bool);

/// Scrolling for the message list:
///
/// - opening a chat shows the newest message;
/// - new messages are followed only while you're at the bottom, except the
///   one you just sent: that's always brought into view;
/// - a new reply that starts being written is scrolled to the top of the
///   list once (with the message it answers above it, if that's yours and
///   fits), then left alone: streaming never moves the list, and you can
///   scroll freely while it writes. A new swipe doesn't move the list;
/// - a floor under the messages makes that position reachable while the
///   reply is short: the list is never shorter than it takes to scroll there.
///   It's in the list's own layout, so there's no moment at which a reply
///   getting shorter could move the view, not even halfway through that scroll;
/// - the list getting shorter under the view (a message edited shorter, a
///   reply a regex shortens as it streams) doesn't pull the view up: the
///   floor holds the room until you scroll back up.
#[derive(Clone, Copy)]
struct ChatScroll {
    scroller: NodeRef<html::Div>,
    /// Everything in the list, to see it grow: images and fonts loading,
    /// notes opening, a message re-rendering.
    content: NodeRef<html::Div>,
    /// Takes no room beside the messages, only keeps the list from being
    /// shorter than a scroll position needs (see `size_floor`).
    floor: NodeRef<html::Div>,
    /// The scroll position the floor now keeps reachable.
    floor_at: StoredValue<f64>,
    at_bottom: StoredValue<bool>,
    /// Where `to_bottom` last put the list. The scroll event for it comes a
    /// frame later, maybe after the content grew: that one isn't the user
    /// scrolling up, so it mustn't stop the list following.
    pinned: StoredValue<Option<f64>>,
    /// Where the view was put for the reply being written (or last
    /// written), in list coordinates: the floor keeps it reachable.
    anchor: StoredValue<Option<f64>>,
    /// The one smooth scroll to a new reply, while it's going.
    slide: StoredValue<Option<Slide>>,
    /// Whether a message you're sending is on its way to the list.
    sending: StoredValue<bool>,
    /// Where the list was last scrolled to (by you or by this), to tell the
    /// list getting shorter under the view from you scrolling up.
    last_top: StoredValue<f64>,
    /// How tall the list's view last was, to tell it changing size (see
    /// `resized`).
    height: StoredValue<i32>,
    /// The scroll position kept reachable though the list gets shorter under
    /// it (see `keep_still`): wherever the view is, while a reply is
    /// written. Lowered as you scroll back up, so it never shows as blank
    /// space.
    hold: StoredValue<Option<f64>>,
    /// The first message in view and where its top was in the list: if
    /// something above it changes size, it's kept where it was in the view.
    seen: StoredValue<Option<(String, i32)>>,
    /// A message being moved and where its top is on screen: when the order
    /// changes it's put back there, the one it passed moving around it.
    steady: StoredValue<Option<(Uuid, f64)>>,
    /// While a reply is written, and for a moment after it's saved: the
    /// list getting shorter under the view then is held, even at the bottom.
    writing: StoredValue<bool>,
    /// Until when (ms) the list may be moving by your doing: a wheel or a
    /// key just now, or a finger's fling still going. Any other move up that
    /// this didn't make is the list getting shorter under the view, and is
    /// put back.
    yours_until: StoredValue<f64>,
    /// Whether a finger or button is down on the list (dragging it, or its
    /// scrollbar).
    pressed: StoredValue<bool>,
    /// Whether the list scrolled while a finger was down on it (a drag, not
    /// a tap, nor a sideways swipe of a message).
    dragged: StoredValue<bool>,
}

/// The smooth scroll to a new reply (see `ChatScroll::slide_on`).
#[derive(Clone, Copy)]
struct Slide {
    /// Where it started; it ends at the anchor.
    from: f64,
    /// How long it's been going, and the time of its last frame (ms).
    elapsed: f64,
    last: f64,
}

const SLIDE_MS: f64 = 450.0;

/// How long after a reply is done the list stays held as while it's
/// written: it's saved (and its row built again) a moment after.
const WRITING_GRACE_MS: u32 = 600;

impl ChatScroll {
    fn new(view: ChatView) -> Self {
        let this = Self {
            scroller: NodeRef::new(),
            content: NodeRef::new(),
            floor: NodeRef::new(),
            floor_at: StoredValue::new(0.0),
            at_bottom: StoredValue::new(true),
            pinned: StoredValue::new(None),
            anchor: StoredValue::new(None),
            slide: StoredValue::new(None),
            sending: StoredValue::new(false),
            last_top: StoredValue::new(0.0),
            height: StoredValue::new(0),
            hold: StoredValue::new(None),
            seen: StoredValue::new(None),
            steady: StoredValue::new(None),
            writing: StoredValue::new(false),
            yours_until: StoredValue::new(0.0),
            pressed: StoredValue::new(false),
            dragged: StoredValue::new(false),
        };
        // Keys scroll whatever's under them; the list's own events are
        // listened to on it (see `ChatScreen`).
        let keys = window_event_listener(leptos::ev::keydown, move |ev| {
            let scrolls = matches!(
                ev.key().as_str(),
                "ArrowUp" | "ArrowDown" | "PageUp" | "PageDown" | "Home" | "End" | " " | "Tab"
            );
            // Typing in the message box scrolls nothing.
            let writing = ev
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                .is_some_and(|t| t.closest(".composer").ok().flatten().is_some());
            if scrolls && !ev.ctrl_key() && !ev.meta_key() && (!writing || ev.key() == "Tab") {
                this.yours_for(600.0);
            }
        });
        // A button let go of anywhere (a scrollbar dragged off the list).
        let up = window_event_listener(leptos::ev::pointerup, move |ev| {
            if ev.pointer_type() != "touch" && this.pressed.get_value() {
                this.pressed.set_value(false);
            }
        });
        on_cleanup(move || {
            keys.remove();
            up.remove();
        });

        let grace = StoredValue::new_local(None::<gloo_timers::callback::Timeout>);
        Effect::new(move |_| {
            if view.generation.with(Option::is_some) {
                grace.set_value(None);
                if !this.writing.get_value() {
                    this.writing.set_value(true);
                    // From before the list is next laid out.
                    this.hold.set_value(Some(this.last_top.get_value()));
                    this.size_floor();
                }
            } else if this.writing.get_value() {
                grace.set_value(Some(gloo_timers::callback::Timeout::new(WRITING_GRACE_MS, move || {
                    if this.alive() {
                        this.writing.set_value(false);
                        this.fit();
                    }
                })));
            }
        });

        // A message being moved: kept where it is, before the move shows.
        let order = Memo::new(move |_| {
            view.chat.with(|c| c.as_ref().map(|c| c.messages.iter().map(|m| m.id).collect::<Vec<_>>()))
        });
        Effect::new(move |prev: Option<()>| {
            // Read, not only tracked: a memo never read never runs.
            order.with(|_| ());
            if prev.is_some()
                && let Some((id, on_screen)) = this.steady.try_update_value(Option::take).flatten()
            {
                this.later(move |s| s.put(&id.to_string(), on_screen));
            }
        });

        // Opening the chat, and messages being added or removed.
        let shape = Memo::new(move |_| {
            view.chat.with(|c| {
                c.as_ref()
                    .map(|c| (c.messages.len(), c.messages.last().is_some_and(|m| !m.author.is_character())))
            })
        });
        Effect::new(move |prev: Option<Option<(usize, bool)>>| {
            let now = shape.get();
            match (prev.flatten(), now) {
                (None, Some(_)) => this.later(Self::to_bottom),
                (Some((before, _)), Some((count, last_is_user)))
                    if count > before && (last_is_user || this.sending.get_value()) =>
                {
                    // You (or someone) wrote a message: the next reply anchors anew.
                    this.anchor.set_value(None);
                    // Yours is shown wherever you were in the chat.
                    let yours = this.sending.get_value();
                    this.sending.set_value(false);
                    let follow = yours || this.at_bottom.get_value();
                    this.later(move |s| {
                        // Room left under a short reply stays: the message
                        // goes in it, and nothing above moves.
                        s.hold.set_value(Some(s.top()));
                        s.fit();
                        if follow {
                            s.show_last();
                        }
                    });
                }
                (Some(_), Some(_)) => this.later(Self::fit),
                _ => {}
            }
            now
        });

        // A new reply starting: bring it to the top, once, when its first
        // text arrives (until then there's nothing to read, and the provider
        // may still fail). A new swipe stays where it is; the floor only
        // keeps its message's top reachable as it starts again short.
        let started = Memo::new(move |_| {
            view.generation.with(|g| {
                g.as_ref().map(|g| (g.id, g.kind, g.target, !g.text.is_empty() || !g.reasoning.is_empty()))
            })
        });
        Effect::new(move |prev: Option<Option<Started>>| {
            let now = started.get();
            let before = prev.flatten();
            if let Some((id, kind, target, has_text)) = now {
                let same = before.is_some_and(|p| p.0 == id);
                match (kind, target) {
                    (GenerationKind::New, _) if has_text && !(same && before.is_some_and(|p| p.3)) => {
                        this.later(Self::align_reply);
                    }
                    (GenerationKind::Swipe, Some(target)) if !same => {
                        this.later(move |s| s.anchor_to(&format!("[data-msg=\"{target}\"]")));
                    }
                    _ => {}
                }
            }
            now
        });
        // While it streams, only the floor changes, unless the reply got
        // shorter under the view.
        Effect::new(move |_| {
            view.generation.with(|g| g.as_ref().map(|g| g.text.len() + g.reasoning.len()));
            this.later(|s| {
                s.undo_shrink();
                s.fit();
            });
        });

        // The list or what's in it changing size (the keyboard opening, the
        // composer growing, an avatar loading late): stay at the bottom if you
        // were there. This is also what keeps a chat opened at the bottom.
        let observer = StoredValue::new_local(None::<(web_sys::ResizeObserver, Closure<dyn FnMut()>)>);
        Effect::new(move |_| {
            let (Some(el), Some(content)) = (this.scroller.get(), this.content.get()) else { return };
            if observer.with_value(Option::is_some) {
                return;
            }
            // Away from the bottom, what's in view stays put: something above
            // it changing size (a new lead's notes, a picture loading) mustn't
            // move it.
            let callback = Closure::<dyn FnMut()>::new(move || {
                if !this.alive() {
                    return;
                }
                if this.resized() {
                    return;
                }
                // A reply getting shorter as it streams.
                if this.holds() {
                    this.undo_shrink();
                }
                this.fit();
                if this.at_bottom.get_value() && this.anchor.get_value().is_none() {
                    this.to_bottom();
                } else {
                    this.keep_seen();
                }
            });
            if let Ok(ro) = web_sys::ResizeObserver::new(callback.as_ref().unchecked_ref()) {
                ro.observe(&el);
                ro.observe(&content);
                observer.set_value(Some((ro, callback)));
            }
        });
        on_cleanup(move || {
            if let Some(Some((ro, _))) = observer.try_update_value(Option::take) {
                ro.disconnect();
            }
        });
        this
    }

    /// Whether the chat is still there (a frame or a resize can come after
    /// it's closed).
    fn alive(self) -> bool {
        self.hold.try_get_value().is_some()
    }

    /// Run `f` once the DOM has been updated (before the next paint), if
    /// the chat is still there then.
    fn later(self, f: impl FnOnce(Self) + 'static) {
        request_animation_frame(move || {
            if self.alive() {
                f(self);
            }
        });
    }

    /// The list may move by your doing for the next `ms`.
    fn yours_for(self, ms: f64) {
        self.slide.try_set_value(None);
        let until = js_sys::Date::now() + ms;
        self.yours_until.try_update_value(|u| *u = u.max(until));
    }

    /// A finger down on the list, or let go: after a drag (not a tap), its
    /// fling goes on a while.
    fn touch(self, down: bool) {
        self.pressed.set_value(down);
        if down {
            self.dragged.set_value(false);
        } else if self.dragged.get_value() {
            self.yours_for(2500.0);
        }
    }

    /// Whether the list is moving by your doing now.
    fn by_you(self) -> bool {
        self.pressed.get_value() || js_sys::Date::now() < self.yours_until.get_value()
    }

    fn on_scroll(self) {
        if self.pressed.get_value() {
            self.dragged.set_value(true);
        }
        // The message box getting smaller moves the view up too.
        if self.resized() {
            return;
        }
        // Moved up, and not by you, nor by this: the list got shorter under
        // the view, and the browser moved the view up before anything here
        // could make room. While a reply is written, what was taken out may
        // be back by now; else it's at its new end.
        if let Some(el) = self.scroller.get_untracked() {
            let (top, last) = (scroll_top(&el), self.last_top.get_value());
            let shrunk = self.writing.get_value() || at_end(&el);
            if top < last && shrunk && !self.is_pinned(top) && !self.by_you() && self.holds() {
                self.put_back(last);
                return;
            }
        }
        if self.hold.get_value().is_some() {
            self.fit();
        }
        self.note_seen();
        if let Some(el) = self.scroller.get_untracked() {
            // Wherever it got to, even where this put it last.
            let top = scroll_top(&el);
            let stayed = same(top, self.last_top.get_value());
            self.last_top.set_value(top);
            // Moved and put back within a frame (measuring an editor): being
            // near the end now, of a list got shorter, is no choice of yours.
            if self.is_pinned(top) || stayed {
                return;
            }
            self.pinned.set_value(None);
            self.at_bottom.set_value(near_end(&el));
        }
    }

    /// Whether `top` is where this last put the list.
    fn is_pinned(self, top: f64) -> bool {
        self.pinned.get_value().is_some_and(|p| same(p, top))
    }

    /// Scroll to `top` at once, as this's doing and not yours.
    fn jump(self, el: &web_sys::HtmlElement, top: f64) {
        set_scroll_top(el, top);
        let top = scroll_top(el);
        self.pinned.set_value(Some(top));
        self.last_top.set_value(top);
        if self.writing.get_value() {
            self.hold.set_value(Some(top));
            self.size_floor();
        }
    }

    fn to_bottom(self) {
        if let Some(el) = self.scroller.get_untracked() {
            self.jump(&el, f64::from(el.scroll_height()));
            self.at_bottom.set_value(true);
        }
    }

    /// If the list's view changed height (the message box growing or getting
    /// smaller) while it was scrolled to its end, keep it there, also when it
    /// keeps a reply's place. Not while a reply is written: nothing moves the
    /// list then. Whether it did.
    fn resized(self) -> bool {
        let Some(el) = self.scroller.get_untracked() else { return false };
        let (before, now) = (self.height.get_value(), el.client_height());
        if before == now {
            return false;
        }
        self.height.set_value(now);
        // The furthest it could be scrolled before. Not `at_bottom`: a reply
        // may have grown past the view since that was noted.
        let end = (self.messages_end(&el) - f64::from(before)).max(self.floor_at.get_value());
        if before == 0 || self.writing.get_value() || end - self.last_top.get_value() > 1.0 {
            return false;
        }
        self.to_bottom();
        self.note_seen();
        self.fit();
        true
    }

    /// Bring the last message's end into view: the list's end, unless a reply
    /// is already being written below it (that's `align_reply`'s to show).
    fn show_last(self) {
        let Some(el) = self.scroller.get_untracked() else { return };
        let last = self.find(".msg.streaming").and_then(|_| {
            let list = el.query_selector_all("[data-msg]").ok()?;
            list.item(list.length().checked_sub(1)?)?.dyn_into::<web_sys::HtmlElement>().ok()
        });
        let Some(last) = last else {
            self.to_bottom();
            return;
        };
        let end = last.offset_top() + last.offset_height() + 8 - el.client_height();
        self.jump(&el, f64::from(end).max(scroll_top(&el)));
        self.at_bottom.set_value(true);
    }

    /// The message element matching `selector`.
    fn find(self, selector: &str) -> Option<web_sys::HtmlElement> {
        let el = self.scroller.get_untracked()?;
        el.query_selector(selector).ok().flatten()?.dyn_into::<web_sys::HtmlElement>().ok()
    }

    /// Scroll the reply being written to the top of the view, or, if the
    /// message before it is yours, that one, as long as the reply still gets
    /// `REPLY_SHARE` of the view (else only that one's end shows above it).
    /// The floor keeps that place reachable.
    fn align_reply(self) {
        /// The least of the view a new reply gets.
        const REPLY_SHARE: f64 = 0.6;
        let Some(el) = self.scroller.get_untracked() else { return };
        let Some(reply) = self.find(".msg.streaming") else { return };
        let reply_top = reply.offset_top() - 8;
        let yours = el
            .query_selector_all("[data-msg]")
            .ok()
            .and_then(|list| list.item(list.length().checked_sub(1)?))
            .and_then(|m| m.dyn_into::<web_sys::HtmlElement>().ok())
            .filter(|m| m.class_list().contains("user") && m.offset_top() < reply.offset_top());
        let top = match yours {
            Some(m) => {
                #[allow(clippy::cast_possible_truncation)]
                let least = (f64::from(el.client_height()) * (1.0 - REPLY_SHARE)) as i32;
                (m.offset_top() - 8).max(reply_top - least)
            }
            None => reply_top,
        }
        .max(0);
        self.anchor.set_value(Some(f64::from(top)));
        self.fit();
        let still = window()
            .match_media("(prefers-reduced-motion: reduce)")
            .ok()
            .flatten()
            .is_some_and(|m| m.matches());
        if still {
            self.jump(&el, f64::from(top));
            return;
        }
        self.slide.set_value(Some(Slide { from: scroll_top(&el), elapsed: 0.0, last: frame_time() }));
        self.later(Self::slide_on);
    }

    /// The next frame of the slide to a new reply, until it's there or you
    /// scroll. The browser's own smooth scroll won't do: it runs apart from
    /// the page, and loses its place when the list changes size under it.
    fn slide_on(self) {
        let (Some(slide), Some(anchor), Some(el)) =
            (self.slide.get_value(), self.anchor.get_value(), self.scroller.get_untracked())
        else {
            self.slide.set_value(None);
            return;
        };
        if self.pressed.get_value() {
            self.slide.set_value(None);
            return;
        }
        let now = frame_time();
        // After a frame that took long it goes on from where it was, rather
        // than leaping ahead.
        let elapsed = slide.elapsed + (now - slide.last).clamp(0.0, 34.0);
        let done = (elapsed / SLIDE_MS).min(1.0);
        // Slow at both ends.
        let eased = if done < 0.5 { 4.0 * done.powi(3) } else { 1.0 - (2.0 - 2.0 * done).powi(3) / 2.0 };
        self.jump(&el, slide.from + (anchor - slide.from) * eased);
        self.at_bottom.set_value(near_end(&el));
        self.note_seen();
        if done < 1.0 {
            self.slide.set_value(Some(Slide { elapsed, last: now, ..slide }));
            self.later(Self::slide_on);
        } else {
            self.slide.set_value(None);
        }
    }

    /// Keep the top of the element matching `selector` reachable at the top
    /// of the view, without scrolling.
    fn anchor_to(self, selector: &str) {
        let Some(target) = self.find(selector) else { return };
        // The swipe it had is gone: the list stays where it was.
        self.undo_shrink();
        self.anchor.set_value(Some(f64::from((target.offset_top() - 8).max(0))));
        self.fit();
    }

    /// Whether the list getting shorter under the view is held: while a
    /// reply is written (and just after), or when the list isn't following
    /// its bottom (there, the bottom is where it stays).
    fn holds(self) -> bool {
        self.writing.get_value() || !(self.at_bottom.get_value() && self.anchor.get_value().is_none())
    }

    /// The list's scroll position now.
    fn top(self) -> f64 {
        self.scroller.get_untracked().map_or(0.0, |el| scroll_top(&el))
    }

    /// If the list got shorter under the view, so it's at its end above
    /// where it was scrolled to (`last_top`), put it back there, the floor
    /// holding the room.
    fn undo_shrink(self) {
        self.hold_at(self.last_top.get_value());
    }

    /// Back to `top` if the list got shorter and pulled the view above it
    /// (it's at its end now): the floor holds the room that takes.
    fn hold_at(self, top: f64) {
        let Some(el) = self.scroller.get_untracked() else { return };
        if scroll_top(&el) < top && !same(scroll_top(&el), top) && at_end(&el) {
            self.put_back(top);
        }
    }

    /// Scroll back to `top`, the floor holding any room below the messages
    /// that takes.
    fn put_back(self, top: f64) {
        let Some(el) = self.scroller.get_untracked() else { return };
        self.hold.set_value(Some(top));
        self.size_floor();
        self.jump(&el, top);
        self.note_seen();
    }

    /// Keep message `id` where it is on screen through the next change to
    /// the order of messages (it's being moved).
    fn hold_still(self, id: Uuid) {
        let Some(el) = self.scroller.get_untracked() else { return };
        let msg = el.query_selector(&format!("[data-msg=\"{id}\"]")).ok().flatten();
        let Some(msg) = msg.and_then(|m| m.dyn_into::<web_sys::HtmlElement>().ok()) else { return };
        self.steady.set_value(Some((id, f64::from(msg.offset_top()) - scroll_top(&el))));
    }

    /// Make a change to one message's size (its editor opening or closing) without
    /// moving it on screen: its top stays where it was, and the list doesn't
    /// follow the bottom (being at the bottom while it was shorter was no
    /// choice of yours). Only if the list would then end above the view does
    /// the floor hold the difference.
    fn keep_still(self, id: Uuid, change: impl FnOnce()) {
        let selector = format!("[data-msg=\"{id}\"]");
        let find = move |el: &web_sys::HtmlElement| {
            el.query_selector(&selector)
                .ok()
                .flatten()
                .and_then(|m| m.dyn_into::<web_sys::HtmlElement>().ok())
        };
        let Some((el, msg)) = self.scroller.get_untracked().and_then(|el| find(&el).map(|m| (el, m))) else {
            change();
            return;
        };
        // Where the message's top is in the view.
        let on_screen = f64::from(msg.offset_top()) - scroll_top(&el);
        change();
        self.later(move |s| s.put(&id.to_string(), on_screen));
    }

    /// Scroll so message `id`'s top is `on_screen` down the view, the floor
    /// holding any room that needs below the messages.
    fn put(self, id: &str, on_screen: f64) {
        let Some(el) = self.scroller.get_untracked() else { return };
        let msg = el.query_selector(&format!("[data-msg=\"{id}\"]")).ok().flatten();
        let Some(msg) = msg.and_then(|m| m.dyn_into::<web_sys::HtmlElement>().ok()) else { return };
        let top = f64::from(msg.offset_top()) - on_screen;
        if same(top, scroll_top(&el)) {
            self.still_at_bottom(&el);
            return;
        }
        self.hold.set_value(Some(top));
        self.size_floor();
        self.jump(&el, top);
        self.still_at_bottom(&el);
        self.note_seen();
        self.fit();
    }

    /// After a change that kept the view still: the list follows its end only
    /// if it did before and is still there.
    fn still_at_bottom(self, el: &web_sys::HtmlElement) {
        self.at_bottom.update_value(|b| *b = *b && near_end(el));
    }

    /// Note the first message in view, and where it is in the list.
    fn note_seen(self) {
        let Some(el) = self.scroller.get_untracked() else { return };
        let top = scroll_top(&el);
        let Ok(list) = el.query_selector_all("[data-msg]") else { return };
        let seen = (0..list.length())
            .filter_map(|i| list.item(i)?.dyn_into::<web_sys::HtmlElement>().ok())
            .find(|m| f64::from(m.offset_top() + m.offset_height()) > top)
            .and_then(|m| Some((m.get_attribute("data-msg")?, m.offset_top())));
        self.seen.set_value(seen);
    }

    /// If what's above the message in view changed size, scroll by as much,
    /// so it stays where it was.
    fn keep_seen(self) {
        let (Some((id, was)), Some(el)) = (self.seen.get_value(), self.scroller.get_untracked()) else {
            return;
        };
        let msg = el.query_selector(&format!("[data-msg=\"{id}\"]")).ok().flatten();
        let Some(msg) = msg.and_then(|m| m.dyn_into::<web_sys::HtmlElement>().ok()) else { return };
        let moved = msg.offset_top() - was;
        if moved == 0 {
            return;
        }
        // The reply's place, below that, moved with it.
        let by = f64::from(moved);
        self.anchor.update_value(|a| {
            if let Some(a) = a.as_mut().filter(|a| f64::from(was) <= **a + 8.0) {
                *a = (*a + by).max(0.0);
            }
        });
        // And so does a slide to it.
        self.slide.update_value(|s| {
            if let Some(s) = s {
                s.from += by;
            }
        });
        self.put(&id, f64::from(was) - scroll_top(&el));
    }

    /// Size the floor so the anchored reply can sit at the top of the list,
    /// letting go of any `hold` the view no longer needs. While a reply is
    /// written, the view is held wherever it is.
    fn fit(self) {
        let Some(el) = self.scroller.get_untracked() else { return };
        let top = scroll_top(&el);
        let hold = if self.writing.get_value() {
            Some(top)
        } else {
            self.hold
                .get_value()
                .map(|h| if h > top + HOLD_SLACK { top } else { h })
                // Not once the messages reach that far by themselves.
                .filter(|h| self.messages_end(&el) < h + f64::from(el.client_height()))
        };
        self.hold.set_value(hold);
        self.size_floor();
    }

    /// How tall the list would be without the floor.
    fn messages_end(self, el: &web_sys::HtmlElement) -> f64 {
        let Some(content) = self.content.get_untracked() else { return 0.0 };
        let padding = window()
            .get_computed_style(el)
            .ok()
            .flatten()
            .and_then(|s| s.get_property_value("padding-bottom").ok())
            .and_then(|p| p.trim_end_matches("px").parse::<f64>().ok())
            .unwrap_or(0.0);
        f64::from(content.offset_top() + content.offset_height()) + padding
    }

    /// Put the floor a view's height below the furthest position to keep
    /// reachable. The view's height is the stylesheet's `100%`, so it's right
    /// also as the list itself changes size (the message box growing).
    fn size_floor(self) {
        let Some(floor) = self.floor.get_untracked() else { return };
        let at = self.anchor.get_value().unwrap_or(0.0).max(self.hold.get_value().unwrap_or(0.0));
        if (at - self.floor_at.get_value()).abs() > 0.01 {
            self.floor_at.set_value(at);
            let _ = web_sys::HtmlElement::style(&floor).set_property("--at", &format!("{at}px"));
        }
    }
}

/// The time of the frame being made (ms): the same all through it.
fn frame_time() -> f64 {
    let get = |of: &wasm_bindgen::JsValue, key: &str| js_sys::Reflect::get(of, &key.into()).ok();
    get(&document(), "timeline")
        .and_then(|t| get(&t, "currentTime"))
        .and_then(|t| t.as_f64())
        .unwrap_or_else(js_sys::Date::now)
}

/// Whether two scroll positions are the same, give or take what browsers
/// round them by.
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.5
}

/// How far a list is from being scrolled to its end.
fn left_below(el: &web_sys::HtmlElement) -> f64 {
    f64::from(el.scroll_height() - el.client_height()) - scroll_top(el)
}

fn at_end(el: &web_sys::HtmlElement) -> bool {
    left_below(el) <= 1.0
}

/// Near enough to the end to follow what's added there.
fn near_end(el: &web_sys::HtmlElement) -> bool {
    left_below(el) < 80.0
}
