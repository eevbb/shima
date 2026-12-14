//! A chat: the live message list and the composer.

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_navigate, use_params_map};
use shima_protocol::UserInfo;
use shima_protocol::chat::{Author, BranchChat, ChatCommand, GenerationKind, Message};
use shima_protocol::settings::{Persona, UserSettings};
use shima_protocol::ws::Resource;
use uuid::Uuid;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

use crate::api;
use crate::chats::{Avatar, character_avatar};
use crate::inspector::PromptInspector;
use crate::lorebooks::{Locked, LockedBook, LorebookPicker};
use crate::markdown::to_html;
use crate::socket::{ChatView, Socket};
use crate::ui::{Choose, Ic, Icon, Lead, Pick};
use crate::util::{ago, coarse_pointer, confirm, fit_textarea};

#[component]
pub fn ChatPage() -> impl IntoView {
    let params = use_params_map();
    let id = Memo::new(move |_| params.read().get("id").and_then(|s| Uuid::parse_str(&s).ok()));
    move || match id.get() {
        Some(id) => view! { <ChatScreen id /> }.into_any(),
        None => view! { <p class="muted center">"No such chat."</p> }.into_any(),
    }
}

/// Everything a message row needs besides the message.
#[derive(Clone, Copy)]
struct Ctx {
    socket: Socket,
    view: ChatView,
    avatar: Signal<Option<String>>,
    /// For the user's personas.
    settings: Memo<Option<UserSettings>>,
    error: RwSignal<Option<String>>,
}

impl Ctx {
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
    let characters = LocalResource::new(move || {
        socket.version(Resource::Characters);
        api::list_characters()
    });
    let character_id = Memo::new(move |_| view.chat.with(|c| c.as_ref().and_then(|c| c.header.character_id)));
    // A memo, so a refreshed character list doesn't re-create every avatar image.
    let avatar = Memo::new(move |_| {
        characters.get().and_then(Result::ok).and_then(|list| character_avatar(&list, character_id.get()))
    });
    let avatar = Signal::from(avatar);
    let character = LocalResource::new(move || {
        socket.version(Resource::Characters);
        let id = character_id.get();
        async move {
            match id {
                Some(id) => api::character(id).await.ok(),
                None => None,
            }
        }
    });
    let character = Memo::new(move |_| character.get().flatten());
    let creator_notes = move || character.with(|c| c.as_ref().map(|c| c.fields.creator_notes.clone()));
    let settings = LocalResource::new(move || {
        socket.version(Resource::Settings);
        api::settings()
    });
    let settings = Memo::new(move |_| settings.get().and_then(Result::ok));
    let error = RwSignal::new(None::<String>);
    let ctx = Ctx { socket, view, avatar, settings, error };
    let inspecting = RwSignal::new(false);
    let choosing_lore = RwSignal::new(false);
    let chat_lorebooks = Signal::derive(move || {
        view.chat.with(|c| c.as_ref().map(|c| c.header.lorebooks.clone()).unwrap_or_default())
    });
    // Lorebooks the chat uses from elsewhere, broadest first: yours, then
    // the character's (its card's own, then linked ones).
    let other_lorebooks = Signal::derive(move || {
        let mut books: Vec<Locked> = settings
            .with(|s| s.as_ref().map(|s| s.lorebook_ids.clone()).unwrap_or_default())
            .into_iter()
            .map(|id| Locked { book: LockedBook::Library(id), from: "global" })
            .collect();
        character.with(|c| {
            let Some(c) = c else { return };
            if c.lorebook_entries > 0 {
                let name = format!("{}'s card lorebook", c.summary.name);
                books.push(Locked {
                    book: LockedBook::Card { name, entries: c.lorebook_entries },
                    from: "character",
                });
            }
            for id in &c.lorebooks {
                if !books.iter().any(|b| b.book == LockedBook::Library(*id)) {
                    books.push(Locked { book: LockedBook::Library(*id), from: "character" });
                }
            }
        });
        books
    });
    let lore_count = move || {
        let mut n = other_lorebooks.with(Vec::len);
        for id in chat_lorebooks.get() {
            if !other_lorebooks.with(|o| o.iter().any(|b| b.book == LockedBook::Library(id))) {
                n += 1;
            }
        }
        n
    };
    // Rebuild the preview when the chat changes.
    let refresh = Signal::derive(move || view.chat.with(|c| c.as_ref().map_or(0, |c| c.seq)));

    let scroll = ChatScroll::new(view);
    let title = move || view.chat.with(|c| c.as_ref().map(|c| c.header.title.clone()).unwrap_or_default());
    let rename = move |_| {
        let current = title();
        if let Ok(Some(new)) = window().prompt_with_message_and_default("Chat title", &current)
            && !new.trim().is_empty()
            && new != current
        {
            ctx.run(ChatCommand::Rename { title: new });
        }
    };

    // Messages, re-rendered individually when their revision changes.
    let rows = move || view.chat.with(|c| c.as_ref().map(|c| c.messages.clone()).unwrap_or_default());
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
                    <div class="text" inner_html=to_html(&n)></div>
                </details>
            }
        })
    };

    view! {
        <div class="chat">
            <header class="chat-head">
                <a class="icon" href="/" title="All chats"><Icon icon=Ic::Back /></a>
                {move || view! { <Avatar name=title() url=avatar.get() /> }}
                <button class="title-button grow clamp" title="Rename" on:click=rename>{title}</button>
                <button
                    class="secondary small"
                    class:active=choosing_lore
                    title="Lorebooks this chat uses"
                    on:click=move |_| choosing_lore.update(|v| *v = !*v)
                >
                    {move || match lore_count() {
                        0 => "Lore".to_owned(),
                        n => format!("Lore · {n}"),
                    }}
                </button>
                <button
                    class="secondary small"
                    class:active=inspecting
                    title="See the prompt the next reply will be written from"
                    on:click=move |_| inspecting.update(|v| *v = !*v)
                >
                    "Prompt"
                </button>
            </header>
            {move || choosing_lore.get().then(|| view! {
                <div class="card lore-panel stack">
                    <div class="row">
                        <strong class="grow">"Lorebooks this chat uses"</strong>
                        <button class="icon" title="Close" on:click=move |_| choosing_lore.set(false)><Icon icon=Ic::Close /></button>
                    </div>
                    <LorebookPicker
                        selected=chat_lorebooks
                        locked=other_lorebooks
                        on_change=move |ids| ctx.run(ChatCommand::SetLorebooks { ids })
                    />
                </div>
            })}
            {move || view.closed.get().map(|reason| view! { <p class="error center">{reason}</p> })}
            <div class="messages" node_ref=scroll.scroller on:scroll=move |_| scroll.on_scroll()>
                <div node_ref=scroll.content>
                {move || view.chat.with(|c| c.is_none()).then(|| view! { <p class="muted center">"Loading…"</p> })}
                {notes}
                <For
                    each=rows
                    key=|m| (m.id, m.rev)
                    children=move |message| {
                        let id = message.id;
                        let is_last = Signal::derive(move || last_id.get() == Some(id));
                        view! { <MessageRow message is_last ctx /> }
                    }
                />
                {move || streaming_id.get().map(|_| view! { <StreamingMessage view avatar /> })}
                <div class="chat-spacer" node_ref=scroll.spacer></div>
                </div>
            </div>
            <Composer ctx />
            {move || inspecting.get().then(|| view! {
                <div class="inspector-panel">
                    <button class="icon close" title="Close" on:click=move |_| inspecting.set(false)><Icon icon=Ic::Close /></button>
                    <PromptInspector chat=Signal::derive(move || Some(id)) refresh=refresh />
                </div>
            })}
        </div>
    }
}

fn markdown(text: &str) -> impl IntoView + use<> {
    view! { <div class="text" inner_html=to_html(text)></div> }
}

fn reasoning_block(reasoning: String, open: bool) -> impl IntoView {
    (!reasoning.trim().is_empty()).then(|| {
        view! {
            <details class="reasoning" open=open>
                <summary>"Reasoning"</summary>
                {markdown(&reasoning)}
            </details>
        }
    })
}

#[component]
fn StreamingMessage(view: ChatView, avatar: Signal<Option<String>>) -> impl IntoView {
    let name = view
        .generation
        .with_untracked(|g| g.as_ref().map(|g| g.author.name().to_owned()).unwrap_or_default());
    let text =
        Memo::new(move |_| view.generation.with(|g| g.as_ref().map(|g| g.text.clone()).unwrap_or_default()));
    let reasoning = Memo::new(move |_| {
        view.generation.with(|g| g.as_ref().map(|g| g.reasoning.clone()).unwrap_or_default())
    });
    let writing = Memo::new(move |_| text.with(String::is_empty));
    view! {
        <article class="msg char streaming">
            {
                let name = name.clone();
                move || view! { <Avatar name=name.clone() url=avatar.get() /> }
            }
            <div class="body">
                <header><span class="name">{name}</span></header>
                {move || reasoning_block(reasoning.get(), writing.get())}
                {move || if writing.get() {
                    view! { <p class="muted typing">"…"</p> }.into_any()
                } else {
                    text.with(|t| markdown(t)).into_any()
                }}
            </div>
        </article>
    }
}

#[component]
fn MessageRow(message: Message, is_last: Signal<bool>, ctx: Ctx) -> impl IntoView {
    let id = message.id;
    let is_character = message.author.is_character();
    let persona_id = match &message.author {
        Author::User { persona_id, .. } => *persona_id,
        _ => None,
    };
    let name = message.author.name().to_owned();
    let editing = RwSignal::new(None::<String>);
    let swipe = message.current().clone();
    let (active, count, rev) = (message.active, message.swipes.len(), message.rev);
    let navigate = StoredValue::new(use_navigate());

    // While a swipe or continue is being written into this message, show it.
    let live = move || ctx.view.generation.get().filter(|g| g.target == Some(id));
    let base_text = swipe.text.clone();
    let body = move || {
        match live() {
        Some(g) if g.kind == GenerationKind::Swipe => view! {
            {reasoning_block(g.reasoning.clone(), g.text.is_empty())}
            {if g.text.is_empty() { view! { <p class="muted typing">"…"</p> }.into_any() } else { markdown(&g.text).into_any() }}
        }
        .into_any(),
        Some(g) => markdown(&format!("{}{}", base_text, g.text)).into_any(),
        None => match editing.get() {
            Some(_) => view! { <Editor id swipe=active rev editing ctx /> }.into_any(),
            None => view! {
                {reasoning_block(swipe.reasoning.clone(), false)}
                {markdown(&swipe.text)}
            }
            .into_any(),
        },
    }
    };

    let text_for_edit = message.text().to_owned();
    let start_edit = move |_| editing.set(Some(text_for_edit.clone()));
    let delete = move |_| {
        if confirm("Delete this message?") {
            ctx.run(ChatCommand::DeleteMessage { message_id: id });
        }
    };
    let branch = move |_| {
        let error = ctx.error;
        let chat_id = ctx.view.id;
        let navigate = navigate.get_value();
        spawn_local(async move {
            match api::branch_chat(chat_id, &BranchChat { message_id: id }).await {
                Ok(chat) => navigate(&format!("/chat/{}", chat.id), Default::default()),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let generating = move || ctx.view.generation.with(Option::is_some);
    let prev = move |_| ctx.run(ChatCommand::SelectSwipe { message_id: id, swipe: active - 1 });
    let next = move |_| {
        if active + 1 < count {
            ctx.run(ChatCommand::SelectSwipe { message_id: id, swipe: active + 1 });
        } else {
            ctx.run(ChatCommand::Regenerate);
        }
    };
    let swipes = move || {
        (is_character && (count > 1 || is_last.get())).then(|| {
        view! {
            <div class="swipes">
                <button class="icon" title="Previous version" disabled=move || active == 0 || generating() on:click=prev>
                    <Icon icon=Ic::Back />
                </button>
                <span class="muted small">{format!("{}/{}", active + 1, count)}</span>
                <button
                    class="icon"
                    title=if active + 1 < count { "Next version" } else { "Write another version" }
                    disabled=move || generating() || (active + 1 >= count && !is_last.get())
                    on:click=next
                >
                    <Icon icon=Ic::Forward />
                </button>
            </div>
        }
    })
    };
    let time_title = swipe.gen_info.as_ref().map(|g| format!("{} · {}", g.connection, g.model));

    view! {
        <article class="msg" class:char=is_character class:user=!is_character data-msg=id.to_string()>
            {
                let name = name.clone();
                move || {
                    let url = if is_character {
                        ctx.avatar.get()
                    } else {
                        ctx.settings.with(|s| {
                            let p = s.as_ref()?.personas.iter().find(|p| Some(p.id) == persona_id)?;
                            api::persona_avatar_url(p)
                        })
                    };
                    view! { <Avatar name=name.clone() url /> }
                }
            }
            <div class="body">
                <header>
                    <span class="name">{name}</span>
                    <span class="muted small" title=time_title>{ago(swipe.created_at)}</span>
                    <span class="actions">
                        <button class="icon" title="Edit" on:click=start_edit><Icon icon=Ic::Edit /></button>
                        <button class="icon" title="Branch from here" on:click=branch><Icon icon=Ic::Branch /></button>
                        <button class="icon" title="Delete" on:click=delete><Icon icon=Ic::Trash /></button>
                    </span>
                </header>
                {body}
                {swipes}
            </div>
        </article>
    }
}

#[component]
fn Editor(id: Uuid, swipe: usize, rev: u64, editing: RwSignal<Option<String>>, ctx: Ctx) -> impl IntoView {
    let text = RwSignal::new(editing.get_untracked().unwrap_or_default());
    let save = move |()| {
        let error = ctx.error;
        ctx.socket.command(
            ctx.view.id,
            ChatCommand::Edit { message_id: id, swipe, text: text.get_untracked(), expected_rev: rev },
            move |r| match r {
                Ok(()) => {
                    let _ = editing.try_set(None);
                }
                Err(e) => error.set(Some(e)),
            },
        );
    };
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
        let options = web_sys::ScrollIntoViewOptions::new();
        options.set_block(web_sys::ScrollLogicalPosition::Nearest);
        el.scroll_into_view_with_scroll_into_view_options(&options);
    });
    let on_keydown = move |ev: leptos::ev::KeyboardEvent| match ev.key().as_str() {
        "Escape" => editing.set(None),
        "Enter" if ev.ctrl_key() || ev.meta_key() => {
            ev.prevent_default();
            save(());
        }
        _ => {}
    };
    view! {
        <div class="stack">
            <textarea
                class="edit"
                node_ref=area
                rows=3
                bind:value=text
                on:input=move |_| {
                    if let Some(el) = area.get_untracked() {
                        fit_textarea(&el);
                    }
                }
                on:keydown=on_keydown
            ></textarea>
            <div class="row">
                <button on:click=move |_| save(())>"Save"</button>
                <button class="secondary" on:click=move |_| editing.set(None)>"Cancel"</button>
                <span class="hint">"Ctrl+Enter saves, Esc cancels"</span>
            </div>
        </div>
    }
}

#[component]
fn Composer(ctx: Ctx) -> impl IntoView {
    let text = RwSignal::new(String::new());
    let view = ctx.view;
    let generating = move || view.generation.with(Option::is_some);
    let last_is_character = move || {
        view.chat
            .with(|c| c.as_ref().and_then(|c| c.messages.last()).is_some_and(|m| m.author.is_character()))
    };
    let textarea = NodeRef::<html::Textarea>::new();
    // Grows with the text (also when it's cleared after sending).
    Effect::new(move |_| {
        text.track();
        if let Some(el) = textarea.get() {
            fit_textarea(&el);
        }
    });
    let personas = move || ctx.settings.with(|s| s.as_ref().map(|s| s.personas.clone()).unwrap_or_default());
    let playing = move || {
        let chosen = view.chat.with(|c| c.as_ref().and_then(|c| c.header.persona_id));
        ctx.settings.with(|s| s.as_ref().and_then(|s| s.persona(chosen)).map(|p| p.id))
    };
    // Who you write as: the persona's picture beside the box, its name above
    // (a menu to switch, when you have more than one).
    let me = expect_context::<UserInfo>();
    let username = StoredValue::new(me.username.clone());
    let current = move || {
        let chosen = view.chat.with(|c| c.as_ref().and_then(|c| c.header.persona_id));
        ctx.settings.with(|s| s.as_ref().and_then(|s| s.persona(chosen)).cloned())
    };
    let display = move |p: &Persona| {
        if p.name.trim().is_empty() { username.get_value() } else { p.name.clone() }
    };
    let avatar = move || {
        let p = current();
        let name = p.as_ref().map_or_else(|| username.get_value(), display);
        let url = p.as_ref().and_then(api::persona_avatar_url);
        view! { <Avatar name url /> }
    };
    let many = Memo::new(move |_| personas().len() > 1);
    let persona_items = Signal::derive(move || {
        personas()
            .into_iter()
            .map(|p| Pick {
                key: p.id.to_string(),
                title: display(&p),
                detail: Some(p.description.clone()).filter(|d| !d.trim().is_empty()),
                lead: Some(Lead::Avatar { name: display(&p), url: api::persona_avatar_url(&p) }),
            })
            .collect::<Vec<_>>()
    });
    let persona_picker = move || {
        if !many.get() {
            let name = move || current().map_or_else(|| username.get_value(), |p| display(&p));
            return view! { <span class="persona-name">{name}</span> }.into_any();
        }
        view! {
            <Choose
                class="plain"
                label="Persona"
                title="Who you write as in this chat"
                search="Search personas"
                items=persona_items
                current=Signal::derive(move || playing().map(|id| id.to_string()))
                on_pick=move |key| {
                    if let Ok(id) = Uuid::parse_str(&key) {
                        ctx.run(ChatCommand::SetPersona { id: Some(id) });
                    }
                }
            />
        }
        .into_any()
    };

    let send = move || {
        if generating() {
            return;
        }
        let message = text.get_untracked();
        text.set(String::new());
        let error = ctx.error;
        error.set(None);
        ctx.socket.command(view.id, ChatCommand::Send { text: message.clone() }, move |r| {
            if let Err(e) = r {
                // Give the text back so it isn't lost.
                if text.get_untracked().is_empty() {
                    text.set(message);
                }
                error.set(Some(e));
            }
        });
    };
    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        send();
    };
    let on_keydown = move |ev: leptos::ev::KeyboardEvent| {
        if ev.key() == "Enter" && !ev.shift_key() && !ev.is_composing() && !coarse_pointer() {
            ev.prevent_default();
            send();
        }
    };

    view! {
        <div class="composer-wrap">
            {move || ctx.error.get().map(|e| view! { <p class="error small">{e}</p> })}
            {move || view.failure.get().map(|e| view! { <p class="error small">{format!("The reply failed: {e}")}</p> })}
            <div class="row tools">
                {persona_picker}
                <span class="grow"></span>
                <button
                    class="secondary small"
                    disabled=generating
                    on:click=move |_| ctx.run(ChatCommand::Regenerate)
                    title="Regenerate: write another version of the last reply"
                    aria-label="Regenerate"
                >
                    <Icon icon=Ic::Refresh />
                    <span class="label">"Regenerate"</span>
                </button>
                <button
                    class="secondary small"
                    disabled=move || generating() || !last_is_character()
                    on:click=move |_| ctx.run(ChatCommand::Continue)
                    title="Continue: make the last reply longer"
                    aria-label="Continue"
                >
                    <Icon icon=Ic::Continue />
                    <span class="label">"Continue"</span>
                </button>
            </div>
            <form class="composer" on:submit=on_submit>
                <span class="composer-avatar">{avatar}</span>
                <textarea
                    node_ref=textarea
                    bind:value=text
                    rows=1
                    placeholder="Write a message…"
                    on:keydown=on_keydown
                ></textarea>
                {move || if generating() {
                    view! { <button type="button" class="danger" on:click=move |_| ctx.run(ChatCommand::Abort)>"Stop"</button> }.into_any()
                } else {
                    view! { <button type="submit">"Send"</button> }.into_any()
                }}
            </form>
        </div>
    }
}

/// Scrolling for the message list:
///
/// - opening a chat shows the newest message;
/// - new messages are followed only while you're at the bottom;
/// - a reply that starts being written is scrolled to the top of the list
///   once, then left alone: streaming never moves the list, and you can
///   scroll freely while it writes;
/// - a spacer after the last message makes that position reachable while the
///   reply is short, and shrinks as it grows, so the list never jumps.
#[derive(Clone, Copy)]
struct ChatScroll {
    scroller: NodeRef<html::Div>,
    /// Everything in the list, to see it grow: images and fonts loading,
    /// notes opening, a message re-rendering.
    content: NodeRef<html::Div>,
    spacer: NodeRef<html::Div>,
    at_bottom: StoredValue<bool>,
    /// Where `to_bottom` last put the list. The scroll event for it comes a
    /// frame later, maybe after the content grew: that one isn't the user
    /// scrolling up, so it mustn't stop the list following.
    pinned: StoredValue<Option<i32>>,
    /// Top of the reply being written (or last written), in list coordinates.
    anchor: StoredValue<Option<i32>>,
}

impl ChatScroll {
    fn new(view: ChatView) -> Self {
        let this = Self {
            scroller: NodeRef::new(),
            content: NodeRef::new(),
            spacer: NodeRef::new(),
            at_bottom: StoredValue::new(true),
            pinned: StoredValue::new(None),
            anchor: StoredValue::new(None),
        };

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
                (None, Some(_)) => after_render(move || this.to_bottom()),
                (Some((before, _)), Some((count, last_is_user))) if count > before && last_is_user => {
                    // You (or someone) wrote a message: the next reply anchors anew.
                    this.anchor.set_value(None);
                    let follow = this.at_bottom.get_value();
                    after_render(move || {
                        this.fit();
                        if follow {
                            this.to_bottom();
                        }
                    });
                }
                (Some(_), Some(_)) => after_render(move || this.fit()),
                _ => {}
            }
            now
        });

        // A reply starting: bring it to the top, once, when its first text
        // arrives (until then there's nothing to read, and the provider may
        // still fail).
        let started = Memo::new(move |_| {
            view.generation.with(|g| {
                g.as_ref()
                    .filter(|g| !g.text.is_empty() || !g.reasoning.is_empty())
                    .map(|g| (g.id, g.kind, g.target))
            })
        });
        Effect::new(move |prev: Option<Option<(Uuid, GenerationKind, Option<Uuid>)>>| {
            let now = started.get();
            if let Some((id, kind, target)) = now
                && prev.flatten().map(|p| p.0) != Some(id)
            {
                let selector = match (kind, target) {
                    (GenerationKind::New, _) => Some(".msg.streaming".to_owned()),
                    (GenerationKind::Swipe, Some(target)) => Some(format!("[data-msg=\"{target}\"]")),
                    _ => None,
                };
                if let Some(selector) = selector {
                    after_render(move || this.align(&selector));
                }
            }
            now
        });
        // While it streams, only the spacer changes.
        Effect::new(move |_| {
            view.generation.with(|g| g.as_ref().map(|g| g.text.len() + g.reasoning.len()));
            after_render(move || this.fit());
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
            let callback = Closure::<dyn FnMut()>::new(move || {
                this.fit();
                if this.at_bottom.get_value() && this.anchor.get_value().is_none() {
                    this.to_bottom();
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

    fn on_scroll(self) {
        if let Some(el) = self.scroller.get_untracked() {
            if self.pinned.get_value() == Some(el.scroll_top()) {
                return;
            }
            self.pinned.set_value(None);
            self.at_bottom.set_value(el.scroll_height() - el.scroll_top() - el.client_height() < 80);
        }
    }

    fn to_bottom(self) {
        if let Some(el) = self.scroller.get_untracked() {
            el.set_scroll_top(el.scroll_height());
            self.pinned.set_value(Some(el.scroll_top()));
            self.at_bottom.set_value(true);
        }
    }

    /// Scroll the element matching `selector` to the top, and anchor the spacer to it.
    fn align(self, selector: &str) {
        let Some(el) = self.scroller.get_untracked() else { return };
        let Some(target) = el.query_selector(selector).ok().flatten() else { return };
        let Ok(target) = target.dyn_into::<web_sys::HtmlElement>() else { return };
        let top = target.offset_top();
        self.anchor.set_value(Some(top));
        self.fit();
        let options = web_sys::ScrollToOptions::new();
        options.set_top(f64::from((top - 8).max(0)));
        options.set_behavior(web_sys::ScrollBehavior::Smooth);
        el.scroll_to_with_scroll_to_options(&options);
    }

    /// Size the spacer so the anchored reply can sit at the top of the list.
    fn fit(self) {
        let (Some(el), Some(spacer)) = (self.scroller.get_untracked(), self.spacer.get_untracked()) else {
            return;
        };
        let height = match self.anchor.get_value() {
            Some(top) => (el.client_height() - (spacer.offset_top() - top)).max(0),
            None => 0,
        };
        let _ = web_sys::HtmlElement::style(&spacer).set_property("height", &format!("{height}px"));
    }
}

/// Run `f` once the DOM has been updated (before the next paint).
fn after_render(f: impl FnOnce() + 'static) {
    request_animation_frame(f);
}
