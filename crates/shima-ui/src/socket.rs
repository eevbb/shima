//! The tab's WebSocket to `/api/ws`, with automatic reconnect.

use gloo_timers::callback::Timeout;
use leptos::prelude::*;
use shima_protocol::ws::{ClientMsg, ServerMsg};
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{Event, MessageEvent, WebSocket};

#[derive(Debug, Clone, PartialEq)]
pub enum ConnState {
    Connecting,
    /// Holds the server-assigned connection id.
    Connected(String),
    Disconnected {
        retry_in_ms: u32,
    },
}

struct Conn {
    ws: WebSocket,
    // Kept alive as long as the socket uses them.
    _handlers: [Closure<dyn FnMut(Event)>; 2],
}

#[derive(Clone, Copy)]
pub struct Socket {
    pub state: RwSignal<ConnState>,
    pub rtt_ms: RwSignal<Option<f64>>,
    conn: StoredValue<Option<Conn>, LocalStorage>,
    stopped: StoredValue<bool>,
    failures: StoredValue<u32>,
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
            conn: StoredValue::new_local(None),
            stopped: StoredValue::new(false),
            failures: StoredValue::new(0),
        };
        socket.open();
        socket
    }

    fn is_stopped(self) -> bool {
        self.stopped.try_get_value().unwrap_or(true)
    }

    fn open(self) {
        if self.is_stopped() {
            return;
        }
        let ws = match WebSocket::new(&ws_url()) {
            Ok(ws) => ws,
            Err(_) => return self.schedule_reconnect(),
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
        let on_close = Closure::<dyn FnMut(Event)>::new(move |_| self.schedule_reconnect());
        ws.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));
        self.conn.set_value(Some(Conn { ws, _handlers: [on_message, on_close] }));
    }

    fn handle(self, msg: ServerMsg) {
        match msg {
            ServerMsg::Hello { connection_id, .. } => {
                self.failures.set_value(0);
                self.state.set(ConnState::Connected(connection_id.to_string()));
            }
            ServerMsg::Pong { nonce } => {
                self.rtt_ms.set(Some(js_sys::Date::now() - nonce as f64));
            }
            ServerMsg::Error { message } => leptos::logging::warn!("server: {message}"),
        }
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

    pub fn send(self, msg: &ClientMsg) {
        let json = serde_json::to_string(msg).expect("ClientMsg serializes");
        self.conn.with_value(|conn| {
            if let Some(conn) = conn {
                let _ = conn.ws.send_with_str(&json);
            }
        });
    }

    pub fn ping(self) {
        self.send(&ClientMsg::Ping { nonce: js_sys::Date::now() as u64 });
    }

    /// Close for good (on logout / unmount); no reconnects afterwards.
    pub fn close(self) {
        let _ = self.stopped.try_set_value(true);
        if let Some(Some(conn)) = self.conn.try_update_value(|c| c.take()) {
            conn.ws.set_onclose(None);
            let _ = conn.ws.close();
        }
    }
}
