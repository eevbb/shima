//! Regex scripts: find-and-replace rules for chat messages, applied to
//! what's shown, what's sent, or the messages themselves.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Whose messages a script changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Affects {
    #[default]
    Both,
    /// The user's messages (written as a persona).
    User,
    Character,
}

impl Affects {
    pub const ALL: [Affects; 3] = [Self::Both, Self::User, Self::Character];

    pub fn label(self) -> &'static str {
        match self {
            Self::Both => "Everyone's messages",
            Self::User => "Your messages",
            Self::Character => "Character's messages",
        }
    }

    pub fn includes(self, character: bool) -> bool {
        match self {
            Self::Both => true,
            Self::User => !character,
            Self::Character => character,
        }
    }
}

/// Whether a script changes how messages are shown or sent, or the
/// messages themselves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegexKind {
    /// The message stays as written; only how it's shown and/or sent changes.
    #[default]
    Ephemeral,
    /// The message itself is rewritten when it's added to the chat (and,
    /// with `on_edit`, whenever it's edited).
    Overwrite,
}

/// What a script changes. The choices of both kinds are kept, so switching
/// kinds and back loses nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct RegexMode {
    pub kind: RegexKind,
    /// Ephemeral: what's shown in the chat changes.
    pub display: bool,
    /// Ephemeral: what's sent to the model changes.
    pub prompt: bool,
    /// Overwrite: edited messages are rewritten too.
    pub on_edit: bool,
}

impl Default for RegexMode {
    fn default() -> Self {
        Self { kind: RegexKind::Ephemeral, display: true, prompt: false, on_edit: false }
    }
}

impl RegexMode {
    pub fn ephemeral(display: bool, prompt: bool) -> Self {
        Self { kind: RegexKind::Ephemeral, display, prompt, ..Self::default() }
    }

    pub fn overwrite(on_edit: bool) -> Self {
        Self { kind: RegexKind::Overwrite, on_edit, ..Self::default() }
    }

    /// A script that changes nothing: ephemeral, but neither shown nor sent.
    pub fn is_idle(self) -> bool {
        self.kind == RegexKind::Ephemeral && !self.display && !self.prompt
    }
}

/// A regex's flags, as JavaScript has them (`g`, `i`, `m`, `s`).
#[allow(clippy::struct_excessive_bools)] // independent flags
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct RegexFlags {
    /// Replace every match, not just the first.
    pub all: bool,
    pub ignore_case: bool,
    /// `^` and `$` match at each line, not just the ends of the text.
    pub multiline: bool,
    /// `.` matches line breaks too.
    pub dot_all: bool,
}

impl Default for RegexFlags {
    fn default() -> Self {
        Self { all: true, ignore_case: false, multiline: false, dot_all: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegexScript {
    pub id: Uuid,
    pub name: String,
    /// The pattern, without slashes or flags.
    pub pattern: String,
    #[serde(default)]
    pub flags: RegexFlags,
    /// `$1`, `$<name>` and `{{match}}` insert what matched; macros such as
    /// `{{char}}` are filled in.
    #[serde(default)]
    pub replacement: String,
    /// Removed from what matched before it's inserted.
    #[serde(default)]
    pub trim: Vec<String>,
    #[serde(default)]
    pub affects: Affects,
    #[serde(default)]
    pub mode: RegexMode,
    /// Only messages this many from the end or more (0 is the latest).
    #[serde(default)]
    pub min_depth: Option<u32>,
    /// Only messages this many from the end or fewer.
    #[serde(default)]
    pub max_depth: Option<u32>,
    /// Fill in macros (`{{char}}`, `{{user}}`) in the pattern, matching
    /// their values as plain text.
    #[serde(default)]
    pub macros_in_pattern: bool,
    #[serde(default)]
    pub updated_at: u64,
}

impl RegexScript {
    pub fn new(name: &str) -> Self {
        Self {
            id: Uuid::nil(),
            name: name.to_owned(),
            pattern: String::new(),
            flags: RegexFlags::default(),
            replacement: String::new(),
            trim: Vec::new(),
            affects: Affects::Both,
            mode: RegexMode::default(),
            min_depth: None,
            max_depth: None,
            macros_in_pattern: false,
            updated_at: 0,
        }
    }

    /// Whether it applies to a message `depth` from the end.
    pub fn at_depth(&self, depth: usize) -> bool {
        let depth = u32::try_from(depth).unwrap_or(u32::MAX);
        self.min_depth.is_none_or(|min| depth >= min) && self.max_depth.is_none_or(|max| depth <= max)
    }
}

/// A script used somewhere (everywhere, a preset, a character), and
/// whether it's switched on there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RegexUse {
    pub id: Uuid,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

/// `GET /api/chats/{id}/regexes`: the scripts a chat uses.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatRegexes {
    /// The ones that change how its messages are shown, switched on, in the
    /// order they run.
    pub scripts: Vec<RegexScript>,
    /// Every one it uses, switched off too, in the order they run: global,
    /// then the preset's, then the character's.
    #[serde(default)]
    pub used: Vec<UsedRegex>,
}

/// A script a chat uses, and where from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsedRegex {
    pub script: RegexScript,
    pub from: RegexFrom,
    pub enabled: bool,
}

/// Where a chat's script comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegexFrom {
    Global,
    Preset,
    Character,
}

impl RegexFrom {
    pub fn label(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Preset => "preset",
            Self::Character => "character",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_read_as_first_stored() {
        let read = |json: &str| serde_json::from_str::<RegexMode>(json).unwrap();
        assert_eq!(
            read(r#"{"kind":"ephemeral","display":false,"prompt":true}"#),
            RegexMode::ephemeral(false, true)
        );
        assert_eq!(read(r#"{"kind":"overwrite","on_edit":true}"#), RegexMode::overwrite(true));
    }
}
