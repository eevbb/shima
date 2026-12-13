//! A chat: the live message list and the composer.

use leptos::html;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_navigate, use_params_map};
use shima_protocol::chat::{BranchChat, ChatCommand, Generation, GenerationKind, Message};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::chats::{Avatar, character_avatar};
use crate::inspector::PromptInspector;
use crate::lorebooks::LorebookPicker;
use crate::markdown::to_html;
use crate::socket::{ChatView, Socket};
use crate::util::{ago, coarse_pointer, confirm};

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
    let avatar = Signal::derive(move || {
        let character_id = view.chat.with(|c| c.as_ref().and_then(|c| c.header.character_id));
        characters.get().and_then(Result::ok).and_then(|list| character_avatar(&list, character_id))
    });
    let error = RwSignal::new(None::<String>);
    let ctx = Ctx { socket, view, avatar, error };
    let inspecting = RwSignal::new(false);
    let choosing_lore = RwSignal::new(false);
    let chat_lorebooks = Signal::derive(move || {
        view.chat.with(|c| c.as_ref().map(|c| c.header.lorebooks.clone()).unwrap_or_default())
    });
    // Rebuild the preview when the chat changes.
    let refresh = Signal::derive(move || view.chat.with(|c| c.as_ref().map_or(0, |c| c.seq)));

    // Keep the newest message in view, unless the user scrolled up to read.
    let scroller = NodeRef::<html::Div>::new();
    let stick = StoredValue::new(true);
    let on_scroll = move |_| {
        if let Some(el) = scroller.get_untracked() {
            stick.set_value(el.scroll_height() - el.scroll_top() - el.client_height() < 80);
        }
    };
    Effect::new(move |_| {
        view.chat.track();
        view.generation.track();
        if stick.get_value() {
            request_animation_frame(move || {
                if let Some(el) = scroller.get_untracked() {
                    el.set_scroll_top(el.scroll_height());
                }
            });
        }
    });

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
    let rows = move || {
        view.chat.with(|c| {
            let Some(c) = c else { return Vec::new() };
            let last = c.messages.len().saturating_sub(1);
            c.messages.iter().enumerate().map(|(i, m)| (m.clone(), i == last)).collect::<Vec<_>>()
        })
    };
    let streaming_new = move || {
        view.generation.get().filter(|g| g.kind == GenerationKind::New).map(|g| {
            view! { <StreamingMessage generation=g avatar /> }
        })
    };

    view! {
        <div class="chat">
            <header class="chat-head">
                <a class="icon" href="/" title="All chats">"‹"</a>
                {move || view! { <Avatar name=title() url=avatar.get() /> }}
                <button class="title-button grow clamp" title="Rename" on:click=rename>{title}</button>
                <button
                    class="secondary small"
                    class:active=choosing_lore
                    title="Lorebooks for this chat"
                    on:click=move |_| choosing_lore.update(|v| *v = !*v)
                >
                    {move || match chat_lorebooks.with(Vec::len) {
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
                        <strong class="grow">"Lorebooks in this chat"</strong>
                        <button class="icon" title="Close" on:click=move |_| choosing_lore.set(false)>"✕"</button>
                    </div>
                    <p class="hint">"Added to the character's own and your global ones (Settings)."</p>
                    <LorebookPicker
                        selected=chat_lorebooks
                        on_change=move |ids| ctx.run(ChatCommand::SetLorebooks { ids })
                    />
                </div>
            })}
            {move || view.closed.get().map(|reason| view! { <p class="error center">{reason}</p> })}
            <div class="messages" node_ref=scroller on:scroll=on_scroll>
                {move || view.chat.with(|c| c.is_none()).then(|| view! { <p class="muted center">"Loading…"</p> })}
                <For
                    each=rows
                    key=|(m, last)| (m.id, m.rev, *last)
                    children=move |(message, is_last)| view! { <MessageRow message is_last ctx /> }
                />
                {streaming_new}
            </div>
            <Composer ctx />
            {move || inspecting.get().then(|| view! {
                <div class="inspector-panel">
                    <button class="icon close" title="Close" on:click=move |_| inspecting.set(false)>"✕"</button>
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
fn StreamingMessage(generation: Generation, avatar: Signal<Option<String>>) -> impl IntoView {
    let name = generation.author.name().to_owned();
    let writing = generation.text.is_empty();
    view! {
        <article class="msg char streaming">
            {
                let name = name.clone();
                move || view! { <Avatar name=name.clone() url=avatar.get() /> }
            }
            <div class="body">
                <header><span class="name">{name}</span></header>
                {reasoning_block(generation.reasoning.clone(), writing)}
                {if writing {
                    view! { <p class="muted typing">"…"</p> }.into_any()
                } else {
                    markdown(&generation.text).into_any()
                }}
            </div>
        </article>
    }
}

#[component]
fn MessageRow(message: Message, is_last: bool, ctx: Ctx) -> impl IntoView {
    let id = message.id;
    let is_character = message.author.is_character();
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
    let swipes = (is_character && (count > 1 || is_last)).then(|| {
        view! {
            <div class="swipes">
                <button class="icon" title="Previous version" disabled=move || active == 0 || generating() on:click=prev>
                    "‹"
                </button>
                <span class="muted small">{format!("{}/{}", active + 1, count)}</span>
                <button
                    class="icon"
                    title=if active + 1 < count { "Next version" } else { "Write another version" }
                    disabled=move || generating() || (active + 1 >= count && !is_last)
                    on:click=next
                >
                    "›"
                </button>
            </div>
        }
    });
    let time_title = swipe.gen_info.as_ref().map(|g| format!("{} · {}", g.connection, g.model));

    view! {
        <article class="msg" class:char=is_character class:user=!is_character>
            {
                let name = name.clone();
                move || {
                    let url = if is_character { ctx.avatar.get() } else { None };
                    view! { <Avatar name=name.clone() url /> }
                }
            }
            <div class="body">
                <header>
                    <span class="name">{name}</span>
                    <span class="muted small" title=time_title>{ago(swipe.created_at)}</span>
                    <span class="actions">
                        <button class="icon" title="Edit" on:click=start_edit>"✎"</button>
                        <button class="icon" title="Branch from here" on:click=branch>"⑂"</button>
                        <button class="icon" title="Delete" on:click=delete>"✕"</button>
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
    let save = move |_| {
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
    view! {
        <div class="stack">
            <textarea class="edit" bind:value=text rows=6></textarea>
            <div class="row">
                <button on:click=save>"Save"</button>
                <button class="secondary" on:click=move |_| editing.set(None)>"Cancel"</button>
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
                <button
                    class="secondary small"
                    disabled=generating
                    on:click=move |_| ctx.run(ChatCommand::Regenerate)
                    title="Write another version of the last reply"
                >
                    "↻ Regenerate"
                </button>
                <button
                    class="secondary small"
                    disabled=move || generating() || !last_is_character()
                    on:click=move |_| ctx.run(ChatCommand::Continue)
                    title="Make the last reply longer"
                >
                    "→ Continue"
                </button>
            </div>
            <form class="composer" on:submit=on_submit>
                <textarea
                    node_ref=textarea
                    bind:value=text
                    rows=2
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
