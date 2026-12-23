//! `/api/ws`: one WebSocket per browser tab, the channel for live chat sync.
//!
//! A connection can watch any number of chats. Messages for it (chat events,
//! streamed text, command results) arrive on its outbox from the chats'
//! actors and are forwarded in order.

use std::collections::HashSet;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, header};
use axum::response::Response;
use shima_protocol::UserInfo;
use shima_protocol::ws::{ClientMsg, ServerMsg};
use tokio::sync::{broadcast, mpsc};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::chats::actor::{self, ActorMsg};
use crate::error::{ApiErr, ApiResult};
use crate::state::AppState;

pub async fn upgrade(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    check_origin(&headers)?;
    Ok(ws.on_upgrade(move |socket| run(socket, user, state)))
}

/// Browsers always send `Origin` on WebSocket handshakes; it must match the
/// host the page was served from, so other sites can't open a socket as you.
fn check_origin(headers: &HeaderMap) -> ApiResult<()> {
    let get = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let (Some(origin), Some(host)) = (get(header::ORIGIN), get(header::HOST)) else {
        // Non-browser clients may omit Origin; they still need a session cookie.
        return Ok(());
    };
    let origin_authority = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    if origin_authority.eq_ignore_ascii_case(host) {
        Ok(())
    } else {
        Err(ApiErr::forbidden("cross-origin WebSocket rejected"))
    }
}

async fn send(socket: &mut WebSocket, msg: &ServerMsg) -> bool {
    let json = serde_json::to_string(msg).expect("ServerMsg serializes");
    socket.send(Message::Text(json.into())).await.is_ok()
}

struct Conn {
    id: Uuid,
    user: UserInfo,
    state: AppState,
    outbox: actor::Outbox,
    watching: HashSet<Uuid>,
}

impl Conn {
    fn handle(&mut self, msg: ClientMsg) {
        let state = &self.state;
        match msg {
            ClientMsg::Ping { nonce } => {
                let _ = self.outbox.send(ServerMsg::Pong { nonce, server_time: crate::users::now_ms() });
            }
            ClientMsg::Subscribe { chat_id, since } => {
                self.watching.insert(chat_id);
                let msg = ActorMsg::Subscribe {
                    conn: self.id,
                    user: self.user.clone(),
                    since,
                    outbox: self.outbox.clone(),
                };
                if let Err(msg) = state.chats.send(state, chat_id, msg) {
                    self.watching.remove(&chat_id);
                    actor::reject(chat_id, *msg, "There is no such chat.", false);
                }
            }
            ClientMsg::Unsubscribe { chat_id } => {
                if self.watching.remove(&chat_id) {
                    state.chats.send_if_running(chat_id, ActorMsg::Unsubscribe { conn: self.id });
                }
            }
            ClientMsg::Command { request_id, chat_id, command } => {
                let msg = ActorMsg::Command {
                    user: self.user.clone(),
                    request_id,
                    command,
                    outbox: self.outbox.clone(),
                };
                if let Err(msg) = state.chats.send(state, chat_id, msg) {
                    actor::reject(chat_id, *msg, "There is no such chat.", false);
                }
            }
        }
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        for chat_id in self.watching.drain() {
            self.state.chats.send_if_running(chat_id, ActorMsg::Unsubscribe { conn: self.id });
        }
    }
}

async fn run(mut socket: WebSocket, user: UserInfo, state: AppState) {
    let connection_id = Uuid::new_v4();
    tracing::debug!(%connection_id, user = %user.username, "websocket connected");
    let hello = ServerMsg::Hello {
        protocol_version: shima_protocol::PROTOCOL_VERSION,
        server_version: env!("CARGO_PKG_VERSION").to_owned(),
        user: user.clone(),
        connection_id,
        server_time: crate::users::now_ms(),
    };
    if !send(&mut socket, &hello).await {
        return;
    }

    let (outbox, mut inbox) = mpsc::unbounded_channel();
    let mut changes = state.changes.subscribe();
    let mut to_user = state.to_user.subscribe();
    let mut shutdown = state.shutdown.clone();
    let mut conn = Conn { id: connection_id, user, state, outbox, watching: HashSet::new() };
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                let _ = socket.send(Message::Close(None)).await;
                break;
            }
            Some(msg) = inbox.recv() => {
                if !send(&mut socket, &msg).await {
                    break;
                }
            }
            change = changes.recv() => match change {
                Ok(resource) => {
                    if !send(&mut socket, &ServerMsg::Changed { resource }).await {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
            msg = to_user.recv() => match msg {
                Ok((user_id, msg)) if user_id == conn.user.id => {
                    if !send(&mut socket, &msg).await {
                        break;
                    }
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => break,
            },
            incoming = socket.recv() => {
                let Some(Ok(msg)) = incoming else { break };
                match msg {
                    Message::Text(text) => match serde_json::from_str::<ClientMsg>(text.as_str()) {
                        Ok(msg) => conn.handle(msg),
                        Err(e) => {
                            let _ = conn.outbox.send(ServerMsg::Error { message: format!("bad message: {e}") });
                        }
                    },
                    Message::Close(_) => break,
                    // Binary is unused; ping/pong frames are answered by axum.
                    _ => {}
                }
            }
        }
    }
    tracing::debug!(%connection_id, "websocket closed");
}
