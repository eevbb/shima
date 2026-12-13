//! Wire types shared between `shima-server` and `shima-ui`.
//!
//! Everything here must compile for both native and `wasm32-unknown-unknown`,
//! so keep it to plain serde types with no IO.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Bumped whenever the WebSocket or REST shapes change incompatibly.
pub const PROTOCOL_VERSION: u32 = 1;

pub type UserId = Uuid;

/// Public view of a user account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInfo {
    pub id: UserId,
    pub username: String,
    pub is_admin: bool,
}

pub mod auth {
    use super::*;

    /// `GET /api/auth/status`
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct AuthStatus {
        /// No accounts exist yet; the first admin must be created.
        pub setup_required: bool,
        /// Whether this client may perform setup (only loopback clients can).
        pub setup_allowed: bool,
        /// The logged-in user, if the request carried a valid session.
        pub user: Option<UserInfo>,
        pub server_version: String,
    }

    /// Body of `POST /api/auth/setup` and `POST /api/auth/login`.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct Credentials {
        pub username: String,
        pub password: String,
    }

    /// Error body returned by any failing API call.
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct ApiError {
        pub error: String,
    }
}

pub mod ws {
    use super::*;

    /// Messages sent by the browser over `/api/ws`.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    pub enum ClientMsg {
        Ping { nonce: u64 },
    }

    /// Messages sent by the server over `/api/ws`.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    pub enum ServerMsg {
        /// First message on every connection.
        Hello {
            protocol_version: u32,
            server_version: String,
            user: UserInfo,
            /// Unique per WebSocket connection; lets clients tell their own echoes apart.
            connection_id: Uuid,
        },
        Pong {
            nonce: u64,
        },
        Error {
            message: String,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::ws::*;

    #[test]
    fn ws_messages_use_tagged_json() {
        let json = serde_json::to_string(&ClientMsg::Ping { nonce: 7 }).unwrap();
        assert_eq!(json, r#"{"type":"ping","nonce":7}"#);
        let back: ClientMsg = serde_json::from_str(&json).unwrap();
        assert_eq!(back, ClientMsg::Ping { nonce: 7 });
    }
}
