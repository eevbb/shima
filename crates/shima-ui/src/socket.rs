//! The tab's WebSocket to `/api/ws`, with automatic reconnect.
//!
//! Chats being watched are kept as live [`ChatView`]s: the socket applies the
//! server's events to them, and after a reconnect it catches each one up from
//! the last event it saw.

use std::collections::HashMap;

use gloo_timers::callback::Timeout;
use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::chat::{Chat, ChatCommand, ChatId, Generation, GenerationOutcome, Summarizing};
use shima_protocol::ws::{ChatSync, ClientMsg, Resource, ServerMsg};
use uuid::Uuid;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{Event, MessageEvent, WebSocket};

use crate::autosave::Saves;

#[derive(Debug, Clone, PartialEq)]
pub enum ConnState {
    Connecting,
    /// Holds the server-assigned connection id.
    Connected(String),
    Disconnected {
        retry_in_ms: u32,
    },
}

/// A chat as this tab currently sees it.
#[derive(Clone, Copy)]
pub struct ChatView {
    pub id: ChatId,
    pub chat: RwSignal<Option<Chat>>,
    /// The reply being written right now, if any.
    pub generation: RwSignal<Option<Generation>>,
    /// Why the last generation failed (cleared when another starts).
    pub failure: RwSignal<Option<String>>,
    /// Set when the chat was deleted or can't be opened.
    pub closed: RwSignal<Option<String>>,
    /// Set when the chat was deleted: it's closed, where it's open.
    pub deleted: RwSignal<bool>,
    /// The generation stopped here: what still arrives of it isn't shown,
    /// so it ends as it was when Stop was pressed.
    pub stopped: RwSignal<Option<Uuid>>,
    /// The summary being written, if one is.
    pub summarizing: RwSignal<Option<Summarizing>>,
    /// Why writing summaries last failed (cleared when it starts again).
    pub summary_failure: RwSignal<Option<String>>,
}

impl ChatView {
    fn new(id: ChatId) -> Self {
        Self {
            id,
            chat: RwSignal::new(None),
            generation: RwSignal::new(None),
            failure: RwSignal::new(None),
            closed: RwSignal::new(None),
            deleted: RwSignal::new(false),
            stopped: RwSignal::new(None),
            summarizing: RwSignal::new(None),
            summary_failure: RwSignal::new(None),
        }
    }
}

struct Conn {
    ws: WebSocket,
    // Kept alive as long as the socket uses them.
    _handlers: [Closure<dyn FnMut(Event)>; 2],
}

type ResultCallback = Box<dyn FnOnce(Result<(), String>)>;

#[derive(Clone, Copy)]
pub struct Socket {
    pub state: RwSignal<ConnState>,
    pub rtt_ms: RwSignal<Option<f64>>,
    /// How far the server's clock is ahead of this browser's (ms).
    clock_offset: StoredValue<f64>,
    /// Bumped when a list changes on the server; resources track these.
    /// One signal each: a change to one refetches only what reads it.
    versions: StoredValue<HashMap<Resource, RwSignal<u32>>>,
    /// The socket's own owner, which those signals are made in: not the
    /// first component to read one, which may go before the others.
    owner: StoredValue<Owner>,
    conn: StoredValue<Option<Conn>, LocalStorage>,
    stopped: StoredValue<bool>,
    failures: StoredValue<u32>,
    /// Watched chats, with how many components watch each.
    chats: StoredValue<HashMap<ChatId, (ChatView, u32)>, LocalStorage>,
    pending: StoredValue<HashMap<u64, ResultCallback>, LocalStorage>,
    next_request: StoredValue<u64>,
    /// Editors' saving: replies wait for it.
    pub saves: Saves,
}

fn ws_url() -> String {
    let location = window().location();
    let scheme = if location.protocol().as_deref() == Ok("https:") { "wss" } else { "ws" };
    let host = location.host().unwrap_or_default();
    format!("{scheme}://{host}/api/ws")
}

impl Socket {
    pub fn connect() -> Self {
        let socket = Self {
            state: RwSignal::new(ConnState::Connecting),
            rtt_ms: RwSignal::new(None),
            clock_offset: StoredValue::new(0.0),
            versions: StoredValue::new(HashMap::new()),
            owner: StoredValue::new(Owner::current().unwrap_or_default()),
            conn: StoredValue::new_local(None),
            stopped: StoredValue::new(false),
            failures: StoredValue::new(0),
            chats: StoredValue::new_local(HashMap::new()),
            pending: StoredValue::new_local(HashMap::new()),
            next_request: StoredValue::new(1),
            saves: Saves::new(),
        };
        socket.open();
        socket
    }

    /// The time now by the server's clock (ms since the epoch), to compare
    /// with times the server sent.
    pub fn server_now(self) -> f64 {
        js_sys::Date::now() + self.clock_offset.try_get_value().unwrap_or(0.0)
    }

    fn is_stopped(self) -> bool {
        self.stopped.try_get_value().unwrap_or(true)
    }

    fn open(self) {
        if self.is_stopped() {
            return;
        }
        let Ok(ws) = WebSocket::new(&ws_url()) else {
            self.schedule_reconnect();
            return;
        };
        self.state.set(ConnState::Connecting);

        let on_message = Closure::<dyn FnMut(Event)>::new(move |ev: Event| {
            let Some(text) = ev.dyn_ref::<MessageEvent>().and_then(|m| m.data().as_string()) else {
                return;
            };
            match serde_json::from_str::<ServerMsg>(&text) {
                Ok(msg) => self.handle(msg),
                Err(e) => leptos::logging::warn!("unreadable server message: {e}"),
            }
        });
        // Don't drop the closures from inside their own callback; the
        // reconnect timer replaces `conn` later, which is safe.
        let on_close = Closure::<dyn FnMut(Event)>::new(move |_| self.on_disconnect());
        ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));
        self.conn.set_value(Some(Conn { ws, _handlers: [on_message, on_close] }));
    }

    fn view_of(self, id: ChatId) -> Option<ChatView> {
        self.chats.try_with_value(|chats| chats.get(&id).map(|(v, _)| *v)).flatten()
    }

    fn handle(self, msg: ServerMsg) {
        match msg {
            ServerMsg::Hello { connection_id, server_time, .. } => {
                if server_time > 0 {
                    self.clock_offset.set_value(crate::util::ms_to_js(server_time) - js_sys::Date::now());
                }
                let reconnected = self.failures.get_value() > 0;
                self.failures.set_value(0);
                self.state.set(ConnState::Connected(connection_id.to_string()));
                // Catch up on everything that may have changed meanwhile.
                for (view, _) in self.chats.with_value(|c| c.values().copied().collect::<Vec<_>>()) {
                    self.subscribe(view);
                }
                if reconnected {
                    for n in self.versions.with_value(|v| v.values().copied().collect::<Vec<_>>()) {
                        n.update(|n| *n += 1);
                    }
                }
            }
            ServerMsg::Pong { nonce, server_time } => {
                let now = js_sys::Date::now();
                let rtt = now - crate::util::ms_to_js(nonce);
                self.rtt_ms.set(Some(rtt));
                if server_time > 0 {
                    // It answered about halfway through the round trip.
                    self.clock_offset.set_value(crate::util::ms_to_js(server_time) - (now - rtt / 2.0));
                }
            }
            ServerMsg::Error { message } => leptos::logging::warn!("server: {message}"),
            ServerMsg::Subscribed { chat_id, sync, generation, summarizing } => {
                let Some(view) = self.view_of(chat_id) else { return };
                match sync {
                    ChatSync::Snapshot { chat } => view.chat.set(Some(*chat)),
                    ChatSync::Events { events } => self.apply(view, events),
                }
                view.generation.set(generation);
                view.summarizing.set(summarizing);
            }
            ServerMsg::SummaryStarted { chat_id, summarizing } => {
                if let Some(view) = self.view_of(chat_id) {
                    view.summary_failure.set(None);
                    view.summarizing.set(Some(summarizing));
                }
            }
            ServerMsg::SummaryEnded { chat_id, error } => {
                if let Some(view) = self.view_of(chat_id) {
                    view.summarizing.set(None);
                    view.summary_failure.set(error);
                }
            }
            ServerMsg::Events { chat_id, events } => {
                if let Some(view) = self.view_of(chat_id) {
                    self.apply(view, events);
                }
            }
            ServerMsg::GenerationStarted { chat_id, generation } => {
                if let Some(view) = self.view_of(chat_id) {
                    view.failure.set(None);
                    view.summary_failure.set(None);
                    view.generation.set(Some(generation));
                }
            }
            ServerMsg::GenerationDelta { chat_id, id, text, reasoning, reasoning_ms } => {
                if let Some(view) = self.view_of(chat_id)
                    && view.stopped.get_untracked() != Some(id)
                {
                    view.generation.update(|g| {
                        if let Some(g) = g.as_mut().filter(|g| g.id == id) {
                            g.text.push_str(&text);
                            g.reasoning.push_str(&reasoning);
                            g.reasoning_ms = g.reasoning_ms.or(reasoning_ms);
                        }
                    });
                }
            }
            ServerMsg::GenerationEnded { chat_id, id, outcome } => {
                if let Some(view) = self.view_of(chat_id) {
                    if view.generation.with_untracked(|g| g.as_ref().is_some_and(|g| g.id == id)) {
                        view.generation.set(None);
                    }
                    if let GenerationOutcome::Failed { message } = outcome {
                        view.failure.set(Some(message));
                    }
                }
            }
            ServerMsg::RepliesEnded { chat_id, id, outcome } => {
                crate::chime::replies_ended(id, &outcome, self.view_of(chat_id).is_some());
            }
            ServerMsg::CommandResult { request_id, error } => {
                if let Some(callback) = self.pending.try_update_value(|p| p.remove(&request_id)).flatten() {
                    callback(error.map_or(Ok(()), Err));
                }
            }
            ServerMsg::Changed { resource } => {
                self.version_of(resource).update(|n| *n += 1);
            }
            ServerMsg::ChatClosed { chat_id, reason, deleted } => {
                if let Some(view) = self.view_of(chat_id) {
                    view.generation.set(None);
                    view.summarizing.set(None);
                    view.closed.set(Some(reason));
                    view.deleted.set(deleted);
                }
            }
        }
    }

    fn apply(self, view: ChatView, events: Vec<shima_protocol::chat::ChatEvent>) {
        use shima_protocol::chat::ChatOp;
        // When the running generation's result arrives, drop the streamed copy in
        // the same update, so the message is swapped in place (no flash or jump).
        let committed = view.generation.with_untracked(|g| {
            g.as_ref().is_some_and(|g| {
                events.iter().any(|e| match &e.op {
                    ChatOp::MessageAdded { message } => message.id == g.id,
                    ChatOp::SwipeAdded { message_id, .. } => Some(*message_id) == g.target,
                    ChatOp::SwipeEdited { message_id, gen_info: Some(_), .. } => {
                        Some(*message_id) == g.target
                    }
                    _ => false,
                })
            })
        });
        if committed {
            view.generation.set(None);
        }
        let mut ok = true;
        view.chat.update(|chat| {
            let Some(chat) = chat else { return };
            for event in events {
                if event.seq <= chat.seq {
                    continue; // already seen
                }
                if let Err(e) = chat.apply(event) {
                    leptos::logging::warn!("chat out of sync ({e}); reloading it");
                    ok = false;
                    break;
                }
            }
        });
        if !ok {
            self.send(&ClientMsg::Subscribe { chat_id: view.id, since: None });
        }
    }

    fn subscribe(self, view: ChatView) {
        let since = view.chat.with_untracked(|c| c.as_ref().map(|c| c.seq));
        self.send(&ClientMsg::Subscribe { chat_id: view.id, since });
    }

    /// Start watching a chat. Call [`Socket::unwatch`] when done.
    pub fn watch(self, id: ChatId) -> ChatView {
        if let Some(view) = self.view_of(id) {
            self.chats.update_value(|c| {
                c.entry(id).and_modify(|(_, n)| *n += 1).or_insert((view, 1));
            });
            return view;
        }
        let view = ChatView::new(id);
        self.chats.update_value(|c| {
            c.insert(id, (view, 1));
        });
        self.subscribe(view);
        view
    }

    pub fn unwatch(self, id: ChatId) {
        let gone = self
            .chats
            .try_update_value(|c| match c.get_mut(&id) {
                Some((_, n)) if *n > 1 => {
                    *n -= 1;
                    false
                }
                Some(_) => c.remove(&id).is_some(),
                None => false,
            })
            .unwrap_or(false);
        if gone {
            self.send(&ClientMsg::Unsubscribe { chat_id: id });
        }
    }

    /// Run a command on a chat; `done` gets the server's answer. One that
    /// writes a reply waits for editors to save first, so the reply uses
    /// every change; it doesn't run if a save fails.
    pub fn command(
        self,
        chat_id: ChatId,
        command: ChatCommand,
        done: impl FnOnce(Result<(), String>) + 'static,
    ) {
        if command.generates() {
            spawn_local(async move {
                match self.saves.flush_all().await {
                    Ok(()) => self.send_command(chat_id, command, done),
                    Err(e) => done(Err(format!("{e} The reply wasn't started."))),
                }
            });
        } else {
            self.send_command(chat_id, command, done);
        }
    }

    fn send_command(
        self,
        chat_id: ChatId,
        command: ChatCommand,
        done: impl FnOnce(Result<(), String>) + 'static,
    ) {
        if !self.is_connected_untracked() {
            done(Err("Not connected to the server; wait a moment and try again.".into()));
            return;
        }
        let request_id = self.next_request.get_value();
        self.next_request.set_value(request_id + 1);
        self.pending.update_value(|p| {
            p.insert(request_id, Box::new(done));
        });
        self.send(&ClientMsg::Command { request_id, chat_id, command });
    }

    /// A number that changes whenever `resource` changes on the server.
    /// Reading it in a resource's fetcher refetches on changes.
    pub fn version(self, resource: Resource) -> u32 {
        self.version_of(resource).get()
    }

    fn version_of(self, resource: Resource) -> RwSignal<u32> {
        if let Some(n) = self.versions.with_value(|v| v.get(&resource).copied()) {
            return n;
        }
        let n = self.owner.with_value(|o| o.with(|| RwSignal::new(0)));
        self.versions.update_value(|v| {
            v.insert(resource, n);
        });
        n
    }

    fn on_disconnect(self) {
        // Commands in flight won't be answered now.
        let pending = self.pending.try_update_value(std::mem::take).unwrap_or_default();
        for (_, callback) in pending {
            callback(Err("The connection to the server was lost.".into()));
        }
        self.schedule_reconnect();
    }

    fn schedule_reconnect(self) {
        if self.is_stopped() {
            return;
        }
        let failures = self.failures.get_value() + 1;
        self.failures.set_value(failures);
        let delay = (250u32 << failures.min(6)).min(10_000);
        self.state.set(ConnState::Disconnected { retry_in_ms: delay });
        Timeout::new(delay, move || self.open()).forget();
    }

    pub fn is_connected(self) -> bool {
        matches!(self.state.get(), ConnState::Connected(_))
    }

    fn is_connected_untracked(self) -> bool {
        matches!(self.state.get_untracked(), ConnState::Connected(_))
    }

    pub fn send(self, msg: &ClientMsg) {
        let json = serde_json::to_string(msg).expect("ClientMsg serializes");
        self.conn.with_value(|conn| {
            if let Some(conn) = conn
                && conn.ws.ready_state() == WebSocket::OPEN
            {
                let _ = conn.ws.send_with_str(&json);
            }
        });
    }

    pub fn ping(self) {
        self.send(&ClientMsg::Ping { nonce: crate::util::js_to_ms(js_sys::Date::now()) });
    }

    /// Close for good (on logout / unmount); no reconnects afterwards.
    pub fn close(self) {
        let _ = self.stopped.try_set_value(true);
        if let Some(Some(conn)) = self.conn.try_update_value(std::option::Option::take) {
            conn.ws.set_onclose(None);
            let _ = conn.ws.close();
        }
    }
}
