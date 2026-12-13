//! `/api/ws`: one WebSocket per browser tab, the channel for live chat sync.
//! In P0 it only greets and answers pings.

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, header};
use axum::response::Response;
use shima_protocol::UserInfo;
use shima_protocol::ws::{ClientMsg, ServerMsg};
use uuid::Uuid;

use crate::auth::AuthUser;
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

async fn run(mut socket: WebSocket, user: UserInfo, state: AppState) {
    let connection_id = Uuid::new_v4();
    tracing::debug!(%connection_id, user = %user.username, "websocket connected");
    let hello = ServerMsg::Hello {
        protocol_version: shima_protocol::PROTOCOL_VERSION,
        server_version: env!("CARGO_PKG_VERSION").to_owned(),
        user,
        connection_id,
    };
    if !send(&mut socket, &hello).await {
        return;
    }

    let mut shutdown = state.shutdown.clone();
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                let _ = socket.send(Message::Close(None)).await;
                break;
            }
            incoming = socket.recv() => {
                let Some(Ok(msg)) = incoming else { break };
                let reply = match msg {
                    Message::Text(text) => match serde_json::from_str::<ClientMsg>(text.as_str()) {
                        Ok(ClientMsg::Ping { nonce }) => ServerMsg::Pong { nonce },
                        Err(e) => ServerMsg::Error { message: format!("bad message: {e}") },
                    },
                    Message::Close(_) => break,
                    // Binary is unused; ping/pong frames are answered by axum.
                    _ => continue,
                };
                if !send(&mut socket, &reply).await {
                    break;
                }
            }
        }
    }
    tracing::debug!(%connection_id, "websocket closed");
}
