//! shima's core data formats and prompt logic.
//!
//! Pure Rust with no IO, so it compiles for both the server and the
//! browser (wasm32).

#![cfg_attr(test, allow(clippy::unwrap_used))]

pub mod card;
mod lenient;
pub mod lorebook;
pub mod macros;
pub mod merge;
pub mod prompt;
pub mod rewrite;
pub mod sillytavern;
pub mod tokens;

/// Author role of a prompt message (defined with the wire types, so the UI
/// can use it without this crate).
pub use shima_protocol::Role;
