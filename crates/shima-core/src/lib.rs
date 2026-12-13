//! shima's core data formats and prompt logic.
//!
//! Pure Rust with no IO, so it compiles for both the server and the
//! browser (wasm32).

pub mod card;
mod lenient;
pub mod lorebook;
pub mod macros;
pub mod prompt;

use serde::{Deserialize, Serialize};

/// Author role of a prompt message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
}

impl Role {
    /// Parse a role name, case-insensitively (`model` and `char` mean assistant).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "system" => Some(Self::System),
            "user" => Some(Self::User),
            "assistant" | "model" | "char" | "bot" => Some(Self::Assistant),
            _ => None,
        }
    }
}
