//! Logs: each request to a provider, as sent, and its response, as it
//! came. Kept in memory only, the latest ones.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::connections::ProviderKind;

/// A request and its response, without their text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogSummary {
    pub id: Uuid,
    /// When it was sent (ms since the epoch).
    pub started_at: u64,
    pub what: LogWhat,
    pub connection: String,
    pub provider: Option<ProviderKind>,
    pub model: String,
    /// The response's status, once it's come.
    pub status: Option<u16>,
    /// Whether the response came as a stream of events (else in one
    /// piece), once it's come.
    pub streamed: Option<bool>,
    pub state: LogState,
    /// From sending it to its end.
    pub elapsed_ms: Option<u64>,
    pub sent_bytes: usize,
    pub received_bytes: usize,
}

/// What the request was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LogWhat {
    Reply { chat_id: Uuid },
    ConnectionTest,
    Summary { chat_id: Uuid },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum LogState {
    /// Still being answered.
    Running,
    Done,
    /// Stopped by a user before it ended.
    Stopped,
    Failed {
        error: String,
    },
}

/// A request and its response, in full.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    #[serde(flatten)]
    pub summary: LogSummary,
    /// Where it was sent, without its query.
    pub url: String,
    /// The request's body, as JSON.
    pub request: String,
    /// The response's body as it came: one piece, or every event of its
    /// stream.
    pub response: String,
}

/// A log's response so far, for one being answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogResponse {
    #[serde(flatten)]
    pub summary: LogSummary,
    pub response: String,
}
