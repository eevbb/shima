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

pub mod connections {
    //! AI provider connections. Credentials (API keys / proxy passwords) are
    //! write-only: the server never sends them back, only `has_credential`.

    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum ProviderKind {
        OpenAi,
        Anthropic,
        Gemini,
        OpenRouter,
        DeepSeek,
        Mistral,
        XAi,
        Groq,
        /// Any OpenAI-compatible API: local servers (llama.cpp, KoboldCpp,
        /// LM Studio, Ollama...), proxies, or other hosted services.
        Custom,
    }

    /// The HTTP API dialect a provider speaks.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum WireApi {
        OpenAiChat,
        Anthropic,
        Gemini,
    }

    impl ProviderKind {
        pub const ALL: [Self; 9] = [
            Self::OpenAi,
            Self::Anthropic,
            Self::Gemini,
            Self::OpenRouter,
            Self::DeepSeek,
            Self::Mistral,
            Self::XAi,
            Self::Groq,
            Self::Custom,
        ];

        pub fn label(self) -> &'static str {
            match self {
                Self::OpenAi => "OpenAI",
                Self::Anthropic => "Anthropic (Claude)",
                Self::Gemini => "Google Gemini",
                Self::OpenRouter => "OpenRouter",
                Self::DeepSeek => "DeepSeek",
                Self::Mistral => "Mistral",
                Self::XAi => "xAI (Grok)",
                Self::Groq => "Groq",
                Self::Custom => "Custom (OpenAI-compatible)",
            }
        }

        /// `None` for `Custom`, which always needs a base URL.
        pub fn default_base_url(self) -> Option<&'static str> {
            Some(match self {
                Self::OpenAi => "https://api.openai.com/v1",
                Self::Anthropic => "https://api.anthropic.com/v1",
                Self::Gemini => "https://generativelanguage.googleapis.com/v1beta",
                Self::OpenRouter => "https://openrouter.ai/api/v1",
                Self::DeepSeek => "https://api.deepseek.com",
                Self::Mistral => "https://api.mistral.ai/v1",
                Self::XAi => "https://api.x.ai/v1",
                Self::Groq => "https://api.groq.com/openai/v1",
                Self::Custom => return None,
            })
        }

        pub fn wire(self) -> WireApi {
            match self {
                Self::Anthropic => WireApi::Anthropic,
                Self::Gemini => WireApi::Gemini,
                _ => WireApi::OpenAiChat,
            }
        }

        /// How the credential is sent when `AuthHeader::ProviderDefault` is chosen.
        pub fn default_auth_header(self) -> AuthHeader {
            match self {
                Self::Anthropic => AuthHeader::Header { name: "x-api-key".into() },
                Self::Gemini => AuthHeader::Header { name: "x-goog-api-key".into() },
                _ => AuthHeader::Bearer,
            }
        }

        /// Whether the provider is usable without a key (local servers often are).
        pub fn credential_optional(self) -> bool {
            matches!(self, Self::Custom)
        }
    }

    /// How the credential is attached to requests.
    #[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum AuthHeader {
        /// Whatever the provider normally uses.
        #[default]
        ProviderDefault,
        /// `Authorization: Bearer <credential>`
        Bearer,
        /// `<name>: <credential>`
        Header { name: String },
        /// Don't send the credential at all.
        None,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct HeaderPair {
        pub name: String,
        pub value: String,
    }

    /// A saved connection, as the browser sees it.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct ConnectionInfo {
        pub id: Uuid,
        pub name: String,
        pub provider: ProviderKind,
        pub model: String,
        /// Overrides the provider's URL: for reverse proxies and custom servers.
        pub base_url: Option<String>,
        pub auth_header: AuthHeader,
        pub extra_headers: Vec<HeaderPair>,
        /// Anthropic only: the `anthropic-version` header to send.
        pub api_version: Option<String>,
        pub has_credential: bool,
    }

    /// What to do with the stored credential when saving a connection.
    #[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
    #[serde(tag = "action", rename_all = "snake_case")]
    pub enum CredentialUpdate {
        #[default]
        Keep,
        Clear,
        Set {
            value: String,
        },
    }

    /// Body of `POST /api/connections` and `PUT /api/connections/{id}`.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct ConnectionInput {
        pub name: String,
        pub provider: ProviderKind,
        pub model: String,
        pub base_url: Option<String>,
        #[serde(default)]
        pub auth_header: AuthHeader,
        #[serde(default)]
        pub extra_headers: Vec<HeaderPair>,
        #[serde(default)]
        pub api_version: Option<String>,
        #[serde(default)]
        pub credential: CredentialUpdate,
    }

    /// Body of `POST /api/connections/probe-models`: list models for settings
    /// that may not be saved yet. With `connection_id`, a `Keep` credential
    /// means that connection's stored one.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct ProbeModels {
        pub connection_id: Option<Uuid>,
        pub input: ConnectionInput,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct ModelInfo {
        pub id: String,
        pub name: Option<String>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
    pub struct Usage {
        pub input_tokens: Option<u64>,
        pub output_tokens: Option<u64>,
    }

    /// Result of `POST /api/connections/{id}/test`: a tiny real generation.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct TestResult {
        pub reply: String,
        pub reasoning: String,
        pub finish_reason: Option<String>,
        pub usage: Usage,
        pub elapsed_ms: u64,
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
