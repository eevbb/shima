//! Importing a SillyTavern user data folder: its characters, chats, group
//! chats, personas and lorebooks.
//!
//! `POST /api/import/sillytavern` starts one; the folder's files are sent
//! to `PUT .../{id}/files?path=...` one at a time; `POST .../{id}/plan`
//! reads them and says what the import will do (files attached to chat
//! messages, in `user/images/` and `user/files/`, are sent only once
//! `GET .../{id}/wanted` lists them, after the chats); `POST .../{id}/run` does
//! it, and `GET .../{id}` says how far along it is.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The kinds of file an import reads, by their path in the user data
/// folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// `settings.json`: personas, and which lorebooks are used where.
    Settings,
    /// `characters/*.png`.
    Card,
    /// `chats/{card file}/*.jsonl`.
    Chat,
    /// `groups/*.json`.
    Group,
    /// `group chats/*.jsonl`.
    GroupChat,
    /// `worlds/*.json`.
    Lorebook,
    /// `User Avatars/*`: personas' pictures.
    PersonaPicture,
    /// `user/images/**` and `user/files/*`: files that may be attached to messages.
    Attachment,
}

impl FileKind {
    /// What a file in the folder is, if the import reads it: `path` is
    /// relative to the folder, with `/` between folders.
    pub fn of(path: &str) -> Option<Self> {
        let parts: Vec<&str> = path.split('/').collect();
        if parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
            return None;
        }
        let ends = |name: &str, exts: &[&str]| {
            let lower = name.to_ascii_lowercase();
            exts.iter().any(|e| lower.ends_with(e))
        };
        Some(match parts[..] {
            ["settings.json"] => Self::Settings,
            ["characters", f] if ends(f, &[".png"]) => Self::Card,
            ["chats", _, f] if ends(f, &[".jsonl"]) => Self::Chat,
            ["groups", f] if ends(f, &[".json"]) => Self::Group,
            ["group chats", f] if ends(f, &[".jsonl"]) => Self::GroupChat,
            ["worlds", f] if ends(f, &[".json"]) => Self::Lorebook,
            ["User Avatars", f] if ends(f, &[".png", ".jpg", ".jpeg", ".webp", ".gif", ".avif"]) => {
                Self::PersonaPicture
            }
            ["user", "images", _, ..] | ["user", "files", _] => Self::Attachment,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportStarted {
    pub id: Uuid,
}

/// The kind of thing something left out is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Chat,
    Character,
    Persona,
    Lorebook,
    Group,
}

/// Something of SillyTavern's that won't come over as it was, and where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOut {
    /// "Author's notes".
    pub what: String,
    /// What happens instead: "not supported".
    pub instead: String,
    pub place: Place,
    /// The names of the chats, characters... it's in.
    pub places: Vec<String>,
}

/// A file that can't be imported, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unreadable {
    /// As in the folder: `chats/Aki/Aki - 2024-01-02@15h00m00s.jsonl`.
    pub path: String,
    /// Why, in words other files can share: "Not valid JSON".
    pub reason: String,
    /// What about this file: the error, the card it needs...
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Unreadable {
    pub fn new(path: impl Into<String>, reason: impl Into<String>, detail: Option<String>) -> Self {
        Self { path: path.into(), reason: reason.into(), detail }
    }
}

/// What an import will do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPlan {
    /// New characters.
    pub characters: usize,
    /// Characters already here, by name: these are used, not imported.
    pub reused_characters: Vec<String>,
    pub personas: usize,
    pub reused_personas: Vec<String>,
    pub lorebooks: usize,
    pub reused_lorebooks: Vec<String>,
    /// Lorebooks to use in every chat.
    pub global_lorebooks: Vec<String>,
    pub chats: usize,
    pub group_chats: usize,
    /// Chats imported before: skipped.
    pub already_imported: Vec<String>,
    /// Chats without messages: skipped.
    #[serde(default)]
    pub empty_chats: Vec<String>,
    pub left_out: Vec<LeftOut>,
    pub unreadable: Vec<Unreadable>,
}

impl ImportPlan {
    /// Whether there's anything to import.
    pub fn is_empty(&self) -> bool {
        self.characters + self.personas + self.lorebooks + self.chats + self.group_chats == 0
    }
}

/// How far along an import is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportProgress {
    pub done: usize,
    pub total: usize,
    pub finished: bool,
    /// What couldn't be imported after all.
    pub failed: Vec<Unreadable>,
}
