//! The chat model and its operation log.
//!
//! A chat is stored as a header plus an append-only list of [`ChatEvent`]s.
//! The server and every client hold a [`Chat`] built by applying the same
//! events with [`Chat::apply`], so all views of a chat stay identical: the
//! server assigns sequence numbers, clients apply what they receive in order.

use std::collections::BTreeSet;
use std::ops::Range;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::connections::{ProviderKind, Usage};
use crate::{Role, UserId};

pub type ChatId = Uuid;
pub type MessageId = Uuid;
pub type CharacterId = Uuid;

/// Who wrote a message. Names are recorded as they were when the message was
/// written, so renaming a character or user doesn't rewrite history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Author {
    User {
        user_id: UserId,
        name: String,
        /// The persona the user wrote as.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        persona_id: Option<Uuid>,
    },
    Character {
        character_id: Option<CharacterId>,
        name: String,
    },
    /// Several characters, in one reply written for all of them.
    Cast {
        members: Vec<CastAuthor>,
        /// Their names joined ("Aki and Ren").
        name: String,
    },
    System,
}

/// One of the characters a reply is by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastAuthor {
    pub character_id: CharacterId,
    pub name: String,
}

impl Author {
    /// A reply by these characters together.
    pub fn cast(members: Vec<CastAuthor>) -> Self {
        let name = join_names(members.iter().map(|m| m.name.as_str()));
        Author::Cast { members, name }
    }

    pub fn name(&self) -> &str {
        match self {
            Author::User { name, .. } | Author::Character { name, .. } | Author::Cast { name, .. } => name,
            Author::System => "System",
        }
    }

    /// By a character, or several.
    pub fn is_character(&self) -> bool {
        matches!(self, Author::Character { .. } | Author::Cast { .. })
    }

    /// Rename a character in it; answers whether that changed anything.
    pub fn rename(&mut self, character_id: CharacterId, new: &str) -> bool {
        match self {
            Author::Character { character_id: Some(id), name } if *id == character_id && name != new => {
                new.clone_into(name);
                true
            }
            Author::Cast { members, name } => {
                let mut changed = false;
                for m in members.iter_mut().filter(|m| m.character_id == character_id && m.name != new) {
                    new.clone_into(&mut m.name);
                    changed = true;
                }
                if changed {
                    *name = join_names(members.iter().map(|m| m.name.as_str()));
                }
                changed
            }
            _ => false,
        }
    }
}

/// How a swipe was generated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenInfo {
    pub connection: String,
    pub model: String,
    /// The connection's provider (unknown for replies from before it was kept).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderKind>,
    /// As the provider gave it.
    #[serde(default)]
    pub finish_reason: Option<String>,
    /// Stopped by a user before it finished.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    #[serde(default)]
    pub usage: Usage,
    #[serde(default)]
    pub elapsed_ms: u64,
    /// How long the reasoning took (ms), if there was any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_ms: Option<u64>,
}

impl GenInfo {
    /// Why the reply ended, whichever provider wrote it. `None` if unknown.
    pub fn stop_reason(&self) -> Option<StopReason> {
        if self.stopped {
            return Some(StopReason::Stopped);
        }
        let raw = self.finish_reason.as_deref()?;
        Some(match raw.to_ascii_lowercase().as_str() {
            "stop" | "end_turn" | "eos" => StopReason::Finished,
            "stop_sequence" => StopReason::StopSequence,
            "length" | "max_tokens" | "model_context_window_exceeded" => StopReason::Length,
            "content_filter" | "refusal" | "safety" | "recitation" | "blocklist" | "prohibited_content"
            | "spii" | "image_safety" => StopReason::Filtered,
            _ => StopReason::Other,
        })
    }
}

/// Why a reply ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// The model was done.
    Finished,
    /// It wrote a stop sequence.
    StopSequence,
    /// It reached the reply length.
    Length,
    /// The provider's safety filter stopped it.
    Filtered,
    /// A user stopped it.
    Stopped,
    /// Something else: see the raw finish reason.
    Other,
}

/// One alternative text of a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Swipe {
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning: String,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gen_info: Option<GenInfo>,
    /// Files shown with this swipe. Never sent to the model.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
}

impl Swipe {
    pub fn new(text: impl Into<String>, created_at: u64) -> Self {
        Self {
            text: text.into(),
            reasoning: String::new(),
            created_at,
            gen_info: None,
            attachments: Vec::new(),
        }
    }
}

/// A reply's reasoning with more added by continuing it: the new reasoning
/// starts a paragraph of its own.
pub fn more_reasoning(before: &str, more: &str) -> String {
    match (before.trim(), more.trim()) {
        ("", more) => more.to_owned(),
        (before, "") => before.to_owned(),
        (before, more) => format!("{before}\n\n{more}"),
    }
}

/// How long a continued reply's reasoning took: the time before, and the
/// new reasoning's, if there's any.
pub fn more_reasoning_ms(before: Option<u64>, more: Option<u64>) -> Option<u64> {
    match (before, more) {
        (Some(a), Some(b)) => Some(a + b),
        (a, b) => a.or(b),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: MessageId,
    pub author: Author,
    /// Never empty.
    pub swipes: Vec<Swipe>,
    /// Index of the swipe being shown (and sent to the model).
    pub active: usize,
    pub created_at: u64,
    /// `seq` of the last event that changed this message's swipes (which
    /// one is shown aside: that changes no text). Edits carry the rev they
    /// were based on, so stale edits can be rejected.
    #[serde(default)]
    pub rev: u64,
    /// Left out of the prompt (and of what lorebooks scan and summaries
    /// cover), but kept in the chat.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
}

impl Message {
    pub fn new(id: MessageId, author: Author, swipe: Swipe) -> Self {
        let created_at = swipe.created_at;
        Self { id, author, swipes: vec![swipe], active: 0, created_at, rev: 0, hidden: false }
    }

    pub fn current(&self) -> &Swipe {
        &self.swipes[self.active.min(self.swipes.len() - 1)]
    }

    pub fn text(&self) -> &str {
        &self.current().text
    }
}

/// A file shown with a message: a picture, video or sound shown as such,
/// anything else as a file to download. Kept with the chat, by its
/// content's SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    /// The SHA-256 of the file's bytes, in lowercase hex.
    pub id: String,
    /// Its name when it was added: `cat.png`.
    pub name: String,
    pub size: u64,
    pub kind: AttachmentKind,
    /// A picture's width and height as shown, when its file says: room
    /// is kept for it before it loads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimensions: Option<(u32, u32)>,
}

/// How an attachment is shown: decided from its bytes, never its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    Picture,
    Video,
    Audio,
    File,
}

/// Whether `id` can be an attachment's id: 64 lowercase hex digits.
pub fn is_attachment_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// What a stretch of messages said, sent in their place once they no
/// longer fit in the prompt. Each covers its own stretch; a later one never
/// rewrites it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub id: Uuid,
    /// The first and last messages it covers.
    pub from: MessageId,
    pub to: MessageId,
    /// Never empty.
    pub versions: Vec<SummaryVersion>,
    /// Index of the version in use.
    pub active: usize,
    /// For one condensed from others: those, oldest first. They're kept,
    /// but not sent or listed on their own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Uuid>,
}

impl Summary {
    pub fn current(&self) -> &SummaryVersion {
        &self.versions[self.active.min(self.versions.len() - 1)]
    }

    pub fn text(&self) -> &str {
        &self.current().text
    }

    /// Whether the version in use was cut off at the longest a summary may
    /// be.
    pub fn cut_off(&self) -> bool {
        self.current().gen_info.as_ref().and_then(GenInfo::stop_reason) == Some(StopReason::Length)
    }
}

/// One text of a summary: written, rewritten or edited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SummaryVersion {
    pub text: String,
    /// What it was written from (see [`Chat::summary_fingerprint`]): when
    /// that changes, it's out of date.
    pub fingerprint: u64,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gen_info: Option<GenInfo>,
    /// Written by hand.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
}

/// How a summary stands against the messages it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryState {
    /// Written from the messages as they are.
    Current,
    /// The messages changed since.
    Stale,
    /// Its messages are gone, or out of order: it covers nothing.
    Lost,
}

/// A summary standing on its own, and the messages (by index) it covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SummarySpan<'a> {
    pub range: (usize, usize),
    pub summary: &'a Summary,
}

impl SummarySpan<'_> {
    pub fn range(&self) -> Range<usize> {
        self.range.0..self.range.1
    }
}

/// A stable hash (FNV-1a), the same on every build and platform.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }

    /// With its length, so "ab" + "c" and "a" + "bc" differ.
    fn str(&mut self, s: &str) {
        self.bytes(&(s.len() as u64).to_le_bytes());
        self.bytes(s.as_bytes());
    }

    fn id(&mut self, id: Uuid) {
        self.bytes(id.as_bytes());
    }
}

/// How the characters of a chat with several reply to a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplyMode {
    /// Each in a reply of its own, one after another.
    #[default]
    EachCharacter,
    /// All in one reply, written for all of them at once.
    AllInOne,
}

impl ReplyMode {
    #[allow(clippy::trivially_copy_pass_by_ref)]
    fn is_default(&self) -> bool {
        *self == ReplyMode::EachCharacter
    }
}

/// One of a chat's characters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastMember {
    pub character_id: CharacterId,
    /// Replies only when asked to.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    /// The chance, in percent, that it replies to a message.
    #[serde(default = "full_chance", skip_serializing_if = "is_full_chance")]
    pub chance: u8,
    /// The picture shown for it in this chat instead of its own: one of
    /// the chat's files (see `Attachment::id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
}

fn full_chance() -> u8 {
    100
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_full_chance(chance: &u8) -> bool {
    *chance == 100
}

impl CastMember {
    pub fn new(character_id: CharacterId) -> Self {
        Self { character_id, muted: false, chance: full_chance(), avatar: None }
    }
}

/// A chat's author's note: text of its own put into every prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthorsNote {
    /// A macro template. Nothing is sent while it's blank.
    pub text: String,
    pub place: NotePlace,
    /// For [`NotePlace::InChat`]: how many messages from the end (0 = after
    /// the last message). Kept while it's elsewhere.
    pub depth: u32,
    pub role: Role,
}

impl AuthorsNote {
    pub const MAX_DEPTH: u32 = 999;

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for AuthorsNote {
    /// As SillyTavern starts one.
    fn default() -> Self {
        Self { text: String::new(), place: NotePlace::InChat, depth: 4, role: Role::System }
    }
}

/// Where an author's note goes in the prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotePlace {
    /// At the very beginning.
    BeforePrompt,
    /// Right before the chat history.
    AfterPrompt,
    /// Among the chat's messages, at a depth.
    InChat,
}

/// The fixed part of a chat, written when it's created and changed only by
/// its events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "HeaderWire")]
pub struct ChatHeader {
    pub id: ChatId,
    pub owner: UserId,
    /// The chat's characters, in the order they reply. The first one leads:
    /// its greetings start the chat and its choices are the chat's defaults.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cast: Vec<CastMember>,
    /// How several characters reply.
    #[serde(default, skip_serializing_if = "ReplyMode::is_default")]
    pub replies: ReplyMode,
    pub title: String,
    pub created_at: u64,
    /// The chat this one was branched from, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branched_from: Option<ChatId>,
    /// Standalone lorebooks attached to this chat.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lorebooks: Vec<Uuid>,
    /// The persona the owner plays as here; `None` = their default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona_id: Option<Uuid>,
    /// The characters whose card lorebook is left out of this chat.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub cards_lorebook_off: BTreeSet<CharacterId>,
    /// Lorebooks from elsewhere (yours, the characters') left out of this
    /// chat.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lorebooks_off: Vec<Uuid>,
    /// Summaries of its messages, in the order they were written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub summaries: Vec<Summary>,
    #[serde(default, skip_serializing_if = "AuthorsNote::is_default")]
    pub authors_note: AuthorsNote,
    /// Where it was imported from, so importing again can skip it:
    /// `sillytavern:chats/Aki/Aki - 2024-01-02@15h00m00s.jsonl`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_from: Option<String>,
}

impl ChatHeader {
    /// A header with nothing set but these.
    pub fn new(id: ChatId, owner: UserId, cast: Vec<CastMember>, title: String, created_at: u64) -> Self {
        Self {
            id,
            owner,
            cast,
            replies: ReplyMode::EachCharacter,
            title,
            created_at,
            branched_from: None,
            lorebooks: Vec::new(),
            persona_id: None,
            cards_lorebook_off: BTreeSet::new(),
            lorebooks_off: Vec::new(),
            summaries: Vec::new(),
            authors_note: AuthorsNote::default(),
            imported_from: None,
        }
    }

    /// The character that leads the chat.
    pub fn lead(&self) -> Option<CharacterId> {
        self.cast.first().map(|m| m.character_id)
    }

    pub fn in_cast(&self, id: CharacterId) -> bool {
        self.cast.iter().any(|m| m.character_id == id)
    }
}

/// A header as stored, including how it was before chats had a cast.
#[derive(Deserialize)]
struct HeaderWire {
    id: ChatId,
    owner: UserId,
    #[serde(default)]
    cast: Vec<CastMember>,
    /// Before casts: the chat's one character.
    #[serde(default)]
    character_id: Option<CharacterId>,
    #[serde(default)]
    replies: ReplyMode,
    title: String,
    created_at: u64,
    #[serde(default)]
    branched_from: Option<ChatId>,
    #[serde(default)]
    lorebooks: Vec<Uuid>,
    #[serde(default)]
    persona_id: Option<Uuid>,
    #[serde(default)]
    cards_lorebook_off: BTreeSet<CharacterId>,
    /// Before casts: the one character's card lorebook was left out.
    #[serde(default)]
    card_lorebook_off: bool,
    #[serde(default)]
    lorebooks_off: Vec<Uuid>,
    #[serde(default)]
    summaries: Vec<Summary>,
    #[serde(default)]
    authors_note: AuthorsNote,
    #[serde(default)]
    imported_from: Option<String>,
}

impl From<HeaderWire> for ChatHeader {
    fn from(w: HeaderWire) -> Self {
        let mut cast = w.cast;
        if cast.is_empty() {
            cast.extend(w.character_id.map(CastMember::new));
        }
        let mut cards_lorebook_off = w.cards_lorebook_off;
        if w.card_lorebook_off {
            cards_lorebook_off.extend(cast.first().map(|m| m.character_id));
        }
        Self {
            id: w.id,
            owner: w.owner,
            cast,
            replies: w.replies,
            title: w.title,
            created_at: w.created_at,
            branched_from: w.branched_from,
            lorebooks: w.lorebooks,
            persona_id: w.persona_id,
            cards_lorebook_off,
            lorebooks_off: w.lorebooks_off,
            summaries: w.summaries,
            authors_note: w.authors_note,
            imported_from: w.imported_from,
        }
    }
}

/// What a chat's next reply will be written with
/// (`GET /api/chats/{id}/next-reply`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextReply {
    /// `None`: no connection is chosen (and there isn't just one).
    pub connection_id: Option<Uuid>,
    pub preset_id: Uuid,
    pub preset_from: PresetSource,
}

/// Why a chat uses the preset it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresetSource {
    /// The character's own choice (on its page).
    Character,
    /// The one chosen in Settings.
    Settings,
    /// None is chosen: the first by name.
    First,
}

/// One change to a chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ChatOp {
    /// Append a message at the end.
    MessageAdded {
        message: Message,
    },
    /// Add a swipe to a message and show it.
    SwipeAdded {
        message_id: MessageId,
        swipe: Swipe,
    },
    /// Replace the text of one swipe (edit, or "continue" appending to it).
    SwipeEdited {
        message_id: MessageId,
        swipe: usize,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gen_info: Option<GenInfo>,
    },
    SwipeSelected {
        message_id: MessageId,
        swipe: usize,
    },
    /// Remove one swipe (a message keeps at least one).
    SwipeDeleted {
        message_id: MessageId,
        swipe: usize,
    },
    MessageDeleted {
        message_id: MessageId,
    },
    /// Put a message right before another.
    MessageInserted {
        message: Message,
        before: MessageId,
    },
    /// Move a message to position `to` (counted after taking it out).
    MessageMoved {
        message_id: MessageId,
        to: usize,
    },
    /// A message was hidden from the prompt, or shown in it again.
    HiddenSet {
        message_id: MessageId,
        hidden: bool,
    },
    /// Files were added to a swipe, after those it has.
    AttachmentsAdded {
        message_id: MessageId,
        swipe: usize,
        attachments: Vec<Attachment>,
    },
    /// A file was taken off a swipe.
    AttachmentRemoved {
        message_id: MessageId,
        swipe: usize,
        attachment_id: String,
    },
    /// Change who wrote a message.
    AuthorSet {
        message_id: MessageId,
        author: Author,
    },
    /// Move a swipe to position `to`; the shown one stays shown.
    SwipeMoved {
        message_id: MessageId,
        from: usize,
        to: usize,
    },
    Renamed {
        title: String,
    },
    /// The chat's attached lorebooks changed.
    LorebooksSet {
        ids: Vec<Uuid>,
    },
    /// The chat's persona changed.
    PersonaSet {
        id: Option<Uuid>,
    },
    AuthorsNoteSet {
        note: AuthorsNote,
    },
    /// Before casts: which lorebooks from elsewhere the chat leaves out
    /// changed, `card` being the lead's card lorebook.
    LoreOffSet {
        card: bool,
        ids: Vec<Uuid>,
    },
    /// Which lorebooks from elsewhere the chat leaves out changed.
    LorebooksOffSet {
        cards: BTreeSet<CharacterId>,
        ids: Vec<Uuid>,
    },
    /// The cast changed.
    CastSet {
        cast: Vec<CastMember>,
    },
    ReplyModeSet {
        mode: ReplyMode,
    },
    /// A character was renamed: its messages show the new name.
    CharacterRenamed {
        character_id: CharacterId,
        name: String,
    },
    /// A summary was written (or condensed from others, its parts).
    SummaryAdded {
        summary: Summary,
    },
    /// A summary was rewritten or edited: the new text is used.
    SummaryVersionAdded {
        id: Uuid,
        version: SummaryVersion,
    },
    SummaryVersionSelected {
        id: Uuid,
        index: usize,
    },
    /// A summary is gone. If it was condensed from others, they stand on
    /// their own again.
    SummaryDeleted {
        id: Uuid,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatEvent {
    /// 1, 2, 3, ... with no gaps.
    pub seq: u64,
    /// Unix time in milliseconds.
    pub at: u64,
    /// The user whose action caused this event.
    #[serde(default)]
    pub by: Option<UserId>,
    #[serde(flatten)]
    pub op: ChatOp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chat {
    #[serde(flatten)]
    pub header: ChatHeader,
    pub messages: Vec<Message>,
    /// `seq` of the last applied event (0 for a new chat).
    pub seq: u64,
    /// Time of the last applied event, or creation.
    pub updated_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ApplyError {
    #[error("event {got} is out of order (expected {expected})")]
    OutOfOrder { expected: u64, got: u64 },
    #[error("no such message")]
    NoSuchMessage,
    #[error("no such swipe")]
    NoSuchSwipe,
    #[error("the message has no such file")]
    NoSuchAttachment,
    #[error("a message must keep at least one swipe")]
    LastSwipe,
    #[error("a message must have at least one swipe")]
    EmptyMessage,
    #[error("a message with that id already exists")]
    DuplicateMessage,
    #[error("that position is outside the chat")]
    OutOfRange,
    #[error("no such summary")]
    NoSuchSummary,
    #[error("no such version of the summary")]
    NoSuchVersion,
    #[error("a summary with that id already exists")]
    DuplicateSummary,
}

impl Chat {
    pub fn new(header: ChatHeader) -> Self {
        let updated_at = header.created_at;
        Self { header, messages: Vec::new(), seq: 0, updated_at }
    }

    pub fn id(&self) -> ChatId {
        self.header.id
    }

    pub fn message(&self, id: MessageId) -> Option<&Message> {
        self.messages.iter().find(|m| m.id == id)
    }

    pub fn index_of(&self, id: MessageId) -> Option<usize> {
        self.messages.iter().position(|m| m.id == id)
    }

    /// Check that `op` would apply, without changing anything.
    pub fn check(&self, op: &ChatOp) -> Result<(), ApplyError> {
        let mut probe = self.clone();
        probe.apply_op(op.clone(), 0)
    }

    /// Apply the next event. Events must arrive in `seq` order; an event
    /// that fails leaves the chat unchanged.
    pub fn apply(&mut self, event: ChatEvent) -> Result<(), ApplyError> {
        let expected = self.seq + 1;
        if event.seq != expected {
            return Err(ApplyError::OutOfOrder { expected, got: event.seq });
        }
        // A rename tidies old messages; the chat didn't move on.
        let moves_on = !matches!(event.op, ChatOp::CharacterRenamed { .. });
        self.apply_op(event.op, event.seq)?;
        self.seq = event.seq;
        if moves_on {
            self.updated_at = event.at;
        }
        Ok(())
    }

    fn apply_op(&mut self, op: ChatOp, seq: u64) -> Result<(), ApplyError> {
        match op {
            ChatOp::MessageAdded { mut message } => {
                if message.swipes.is_empty() {
                    return Err(ApplyError::EmptyMessage);
                }
                if self.index_of(message.id).is_some() {
                    return Err(ApplyError::DuplicateMessage);
                }
                message.active = message.active.min(message.swipes.len() - 1);
                message.rev = seq;
                self.messages.push(message);
            }
            ChatOp::SwipeAdded { message_id, swipe } => {
                let m = self.message_mut(message_id)?;
                m.swipes.push(swipe);
                m.active = m.swipes.len() - 1;
                m.rev = seq;
            }
            ChatOp::SwipeEdited { message_id, swipe, text, reasoning, gen_info } => {
                let m = self.message_mut(message_id)?;
                let s = m.swipes.get_mut(swipe).ok_or(ApplyError::NoSuchSwipe)?;
                s.text = text;
                if let Some(reasoning) = reasoning {
                    s.reasoning = reasoning;
                }
                if gen_info.is_some() {
                    s.gen_info = gen_info;
                }
                m.rev = seq;
            }
            ChatOp::SwipeSelected { message_id, swipe } => {
                let m = self.message_mut(message_id)?;
                if swipe >= m.swipes.len() {
                    return Err(ApplyError::NoSuchSwipe);
                }
                // Not a new rev: the swipes' text is as it was.
                m.active = swipe;
            }
            ChatOp::SwipeDeleted { message_id, swipe } => {
                let m = self.message_mut(message_id)?;
                if swipe >= m.swipes.len() {
                    return Err(ApplyError::NoSuchSwipe);
                }
                if m.swipes.len() == 1 {
                    return Err(ApplyError::LastSwipe);
                }
                m.swipes.remove(swipe);
                if m.active > swipe || m.active >= m.swipes.len() {
                    m.active = m.active.saturating_sub(1);
                }
                m.rev = seq;
            }
            ChatOp::MessageDeleted { message_id } => {
                let i = self.index_of(message_id).ok_or(ApplyError::NoSuchMessage)?;
                self.keep_summary_ends(i);
                self.messages.remove(i);
            }
            ChatOp::MessageInserted { mut message, before } => {
                if message.swipes.is_empty() {
                    return Err(ApplyError::EmptyMessage);
                }
                if self.index_of(message.id).is_some() {
                    return Err(ApplyError::DuplicateMessage);
                }
                let i = self.index_of(before).ok_or(ApplyError::NoSuchMessage)?;
                message.active = message.active.min(message.swipes.len() - 1);
                message.rev = seq;
                self.messages.insert(i, message);
            }
            ChatOp::MessageMoved { message_id, to } => {
                let i = self.index_of(message_id).ok_or(ApplyError::NoSuchMessage)?;
                if to >= self.messages.len() {
                    return Err(ApplyError::OutOfRange);
                }
                let mut m = self.messages.remove(i);
                m.rev = seq;
                self.messages.insert(to, m);
            }
            ChatOp::HiddenSet { message_id, hidden } => {
                let m = self.message_mut(message_id)?;
                m.hidden = hidden;
                m.rev = seq;
            }
            ChatOp::AttachmentsAdded { message_id, swipe, attachments } => {
                let m = self.message_mut(message_id)?;
                let s = m.swipes.get_mut(swipe).ok_or(ApplyError::NoSuchSwipe)?;
                for a in attachments {
                    if !s.attachments.iter().any(|b| b.id == a.id) {
                        s.attachments.push(a);
                    }
                }
                m.rev = seq;
            }
            ChatOp::AttachmentRemoved { message_id, swipe, attachment_id } => {
                let m = self.message_mut(message_id)?;
                let s = m.swipes.get_mut(swipe).ok_or(ApplyError::NoSuchSwipe)?;
                let i = s
                    .attachments
                    .iter()
                    .position(|a| a.id == attachment_id)
                    .ok_or(ApplyError::NoSuchAttachment)?;
                s.attachments.remove(i);
                m.rev = seq;
            }
            ChatOp::AuthorSet { message_id, author } => {
                let m = self.message_mut(message_id)?;
                m.author = author;
                m.rev = seq;
            }
            ChatOp::SwipeMoved { message_id, from, to } => {
                let m = self.message_mut(message_id)?;
                if from >= m.swipes.len() || to >= m.swipes.len() {
                    return Err(ApplyError::NoSuchSwipe);
                }
                let shown = m.active;
                let swipe = m.swipes.remove(from);
                m.swipes.insert(to, swipe);
                // Follow the shown swipe to where it went.
                m.active = if shown == from {
                    to
                } else if from < shown && to >= shown {
                    shown - 1
                } else if from > shown && to <= shown {
                    shown + 1
                } else {
                    shown
                };
                m.rev = seq;
            }
            ChatOp::Renamed { title } => self.header.title = title,
            ChatOp::LorebooksSet { ids } => self.header.lorebooks = ids,
            ChatOp::PersonaSet { id } => self.header.persona_id = id,
            ChatOp::AuthorsNoteSet { note } => self.header.authors_note = note,
            ChatOp::LoreOffSet { card, ids } => {
                self.header.cards_lorebook_off = self.header.lead().filter(|_| card).into_iter().collect();
                self.header.lorebooks_off = ids;
            }
            ChatOp::LorebooksOffSet { cards, ids } => {
                self.header.cards_lorebook_off = cards;
                self.header.lorebooks_off = ids;
            }
            ChatOp::CastSet { cast } => {
                // Switches for characters no longer in it go with them.
                self.header.cards_lorebook_off.retain(|id| cast.iter().any(|m| m.character_id == *id));
                self.header.cast = cast;
            }
            ChatOp::CharacterRenamed { character_id, name } => {
                for m in &mut self.messages {
                    if m.author.rename(character_id, &name) {
                        m.rev = seq;
                    }
                }
            }
            ChatOp::ReplyModeSet { mode } => self.header.replies = mode,
            ChatOp::SummaryAdded { summary } => {
                if summary.versions.is_empty() {
                    return Err(ApplyError::NoSuchVersion);
                }
                if self.summary(summary.id).is_some() {
                    return Err(ApplyError::DuplicateSummary);
                }
                if summary.parts.iter().any(|p| self.summary(*p).is_none()) {
                    return Err(ApplyError::NoSuchSummary);
                }
                if self.index_of(summary.from).is_none() || self.index_of(summary.to).is_none() {
                    return Err(ApplyError::NoSuchMessage);
                }
                let mut summary = summary;
                summary.active = summary.active.min(summary.versions.len() - 1);
                self.header.summaries.push(summary);
            }
            ChatOp::SummaryVersionAdded { id, version } => {
                let s = self.summary_mut(id)?;
                s.versions.push(version);
                s.active = s.versions.len() - 1;
            }
            ChatOp::SummaryVersionSelected { id, index } => {
                let s = self.summary_mut(id)?;
                if index >= s.versions.len() {
                    return Err(ApplyError::NoSuchVersion);
                }
                s.active = index;
            }
            ChatOp::SummaryDeleted { id } => {
                let i =
                    self.header.summaries.iter().position(|s| s.id == id).ok_or(ApplyError::NoSuchSummary)?;
                self.header.summaries.remove(i);
                for s in &mut self.header.summaries {
                    s.parts.retain(|p| *p != id);
                }
            }
        }
        Ok(())
    }

    /// Before message `i` goes: a summary that starts or ends with it moves
    /// that end inward, so it still covers the rest (and is out of date).
    fn keep_summary_ends(&mut self, i: usize) {
        let id = self.messages[i].id;
        let next = self.messages.get(i + 1).map(|m| m.id);
        let prev = i.checked_sub(1).map(|p| self.messages[p].id);
        for s in &mut self.header.summaries {
            if s.from == s.to {
                continue;
            }
            if s.from == id {
                s.from = next.unwrap_or(id);
            } else if s.to == id {
                s.to = prev.unwrap_or(id);
            }
        }
    }

    pub fn summary(&self, id: Uuid) -> Option<&Summary> {
        self.header.summaries.iter().find(|s| s.id == id)
    }

    fn summary_mut(&mut self, id: Uuid) -> Result<&mut Summary, ApplyError> {
        self.header.summaries.iter_mut().find(|s| s.id == id).ok_or(ApplyError::NoSuchSummary)
    }

    /// The messages a summary covers, by index: none if its first or last
    /// is gone, or they're out of order.
    pub fn summary_range(&self, s: &Summary) -> Option<Range<usize>> {
        let (from, to) = (self.index_of(s.from)?, self.index_of(s.to)?);
        (from <= to).then_some(from..to + 1)
    }

    /// What a summary would be written from now: its messages (who wrote
    /// them and what they say), or for a condensed one its parts' texts.
    pub fn summary_fingerprint(&self, s: &Summary) -> Option<u64> {
        let mut h = Fnv::new();
        if s.parts.is_empty() {
            for m in &self.messages[self.summary_range(s)?] {
                h.id(m.id);
                h.str(m.author.name());
                h.str(m.text());
                // Only when hidden, so summaries from before there were
                // hidden messages stay current.
                if m.hidden {
                    h.str("hidden");
                }
            }
        } else {
            for part in &s.parts {
                let part = self.summary(*part)?;
                h.id(part.id);
                h.str(part.text());
            }
        }
        Some(h.0)
    }

    pub fn summary_state(&self, s: &Summary) -> SummaryState {
        if self.summary_range(s).is_none() {
            return SummaryState::Lost;
        }
        let parts_current = s
            .parts
            .iter()
            .filter_map(|p| self.summary(*p))
            .all(|p| self.summary_state(p) == SummaryState::Current);
        if parts_current && self.summary_fingerprint(s) == Some(s.current().fingerprint) {
            SummaryState::Current
        } else {
            SummaryState::Stale
        }
    }

    /// Whether a summary was condensed into another.
    pub fn is_part(&self, id: Uuid) -> bool {
        self.header.summaries.iter().any(|s| s.parts.contains(&id))
    }

    /// The summaries that stand on their own and cover messages, in the
    /// order of the messages. One overlapping an earlier one is left out.
    pub fn summary_spans(&self) -> Vec<SummarySpan<'_>> {
        let mut spans: Vec<SummarySpan<'_>> = self
            .header
            .summaries
            .iter()
            .filter(|s| !self.is_part(s.id))
            .filter_map(|s| {
                self.summary_range(s).map(|r| SummarySpan { range: (r.start, r.end), summary: s })
            })
            .collect();
        spans.sort_by_key(|s| s.range);
        let mut end = 0;
        spans.retain(|s| {
            let keep = s.range.0 >= end;
            if keep {
                end = s.range.1;
            }
            keep
        });
        spans
    }

    /// How deep in summaries each message is, by index: 0 if no summary
    /// covers it, 1 if one does, 2 if that one was combined into another,
    /// and so on.
    pub fn summary_levels(&self) -> Vec<usize> {
        let mut levels = vec![0; self.messages.len()];
        for span in self.summary_spans() {
            self.mark_levels(span.summary, 1, &mut levels);
        }
        levels
    }

    /// The summary's messages are at least `level` deep; those of the ones
    /// it was combined from, deeper.
    fn mark_levels(&self, s: &Summary, level: usize, levels: &mut [usize]) {
        // Summaries combined from each other in a loop would never end.
        if level > 64 {
            return;
        }
        if let Some(range) = self.summary_range(s) {
            for l in &mut levels[range] {
                *l = (*l).max(level);
            }
        }
        for part in s.parts.iter().filter_map(|p| self.summary(*p)) {
            self.mark_levels(part, level + 1, levels);
        }
    }

    /// The stretches of the first `end` messages that no summary covers.
    pub fn summary_gaps(&self, end: usize) -> Vec<Range<usize>> {
        let end = end.min(self.messages.len());
        let mut gaps = Vec::new();
        let mut at = 0;
        for span in self.summary_spans() {
            let r = span.range();
            if r.start >= end {
                break;
            }
            if r.start > at {
                gaps.push(at..r.start);
            }
            at = at.max(r.end);
        }
        if at < end {
            gaps.push(at..end);
        }
        gaps
    }

    /// The summaries a branch ending at message `last` keeps: those that
    /// end at it or before.
    pub fn summaries_up_to(&self, last: usize) -> Vec<Summary> {
        self.header
            .summaries
            .iter()
            .filter(|s| self.summary_range(s).is_some_and(|r| r.end <= last + 1))
            .cloned()
            .collect()
    }

    fn message_mut(&mut self, id: MessageId) -> Result<&mut Message, ApplyError> {
        self.messages.iter_mut().find(|m| m.id == id).ok_or(ApplyError::NoSuchMessage)
    }
}

/// Summary of a chat for lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatSummary {
    pub id: ChatId,
    pub owner: UserId,
    pub title: String,
    /// The chat's characters, lead first.
    pub cast: Vec<CastSummary>,
    pub created_at: u64,
    pub updated_at: u64,
    pub message_count: usize,
    /// The start of the last message, for previews.
    pub preview: String,
    /// Where it was imported from (see [`ChatHeader::imported_from`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_from: Option<String>,
}

/// A chat's character, as lists show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastSummary {
    pub character_id: CharacterId,
    /// Filled in from the character as it is now whenever a summary is
    /// sent; stored to show for a character that was deleted.
    #[serde(default)]
    pub name: String,
    /// The version of the character's picture, if it has one (see
    /// `CharacterSummary::updated_at`). Filled in like `name`; never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<u64>,
    /// The picture this chat shows for it instead, one of its files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

impl ChatSummary {
    /// The summary of `chat`, its characters named by `name` (or not, when
    /// it answers `None`).
    pub fn of(chat: &Chat, name: impl Fn(CharacterId) -> Option<String>) -> Self {
        let preview = chat.messages.last().map(|m| m.text().chars().take(140).collect()).unwrap_or_default();
        let cast = chat
            .header
            .cast
            .iter()
            .map(|m| CastSummary {
                character_id: m.character_id,
                name: name(m.character_id).unwrap_or_default(),
                avatar: None,
                picture: m.avatar.clone(),
            })
            .collect();
        Self {
            id: chat.header.id,
            owner: chat.header.owner,
            title: chat.header.title.clone(),
            cast,
            created_at: chat.header.created_at,
            updated_at: chat.updated_at,
            message_count: chat.messages.len(),
            preview,
            imported_from: chat.header.imported_from.clone(),
        }
    }

    pub fn lead(&self) -> Option<&CastSummary> {
        self.cast.first()
    }

    pub fn has(&self, character_id: CharacterId) -> bool {
        self.cast.iter().any(|c| c.character_id == character_id)
    }

    /// The characters' names: "Aki", "Aki and Ren", "Aki, Ren and Mio".
    pub fn names(&self) -> String {
        join_names(self.cast.iter().map(|c| c.name.as_str()))
    }
}

/// Names joined for reading: "Aki", "Aki and Ren", "Aki, Ren and Mio".
pub fn join_names<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.into_iter().collect();
    match names.split_last() {
        None => String::new(),
        Some((last, [])) => (*last).to_owned(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// `POST /api/chats`
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NewChat {
    /// The chat's cast, lead first.
    pub characters: Vec<CharacterId>,
    #[serde(default)]
    pub title: Option<String>,
}

/// `POST /api/chats/{id}/branch`: a new chat with the messages up to and
/// including `message_id`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchChat {
    pub message_id: MessageId,
}

/// An action on a chat, sent over the WebSocket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ChatCommand {
    /// Add a message (if `text` isn't empty) and generate the replies.
    Send {
        text: String,
        /// Write the message as this character instead of as you.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        as_character: Option<CharacterId>,
        /// Only this character replies (even if muted); without it, the
        /// cast decides.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_as: Option<CharacterId>,
    },
    /// Add a message without generating (it may be empty).
    Post {
        text: String,
        /// Write the message as this character instead of as you.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        as_character: Option<CharacterId>,
    },
    /// Generate new character messages at the end.
    Generate {
        /// As for `Send`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_as: Option<CharacterId>,
    },
    /// Generate another swipe for the last message (a character message).
    Regenerate,
    /// Extend the last message's current swipe.
    Continue,
    /// Stop the running generation, keeping what was written so far: with
    /// `shown`, only what the client showed when Stop was pressed (more
    /// may have arrived since).
    Abort {
        #[serde(default)]
        shown: Option<Shown>,
    },
    Edit {
        message_id: MessageId,
        swipe: usize,
        text: String,
        expected_rev: u64,
        /// Who it's from now, if that changes too.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<AuthorChoice>,
    },
    SelectSwipe {
        message_id: MessageId,
        swipe: usize,
    },
    DeleteSwipe {
        message_id: MessageId,
        swipe: usize,
    },
    DeleteMessage {
        message_id: MessageId,
    },
    /// Add files (uploaded with `POST /api/chats/{id}/files`) to a swipe.
    Attach {
        message_id: MessageId,
        swipe: usize,
        attachments: Vec<Attachment>,
    },
    /// Take a file off a swipe, deleting it if no other swipe has it.
    Detach {
        message_id: MessageId,
        swipe: usize,
        attachment_id: String,
    },
    /// Hide a message from the prompt, or show it there again.
    SetHidden {
        message_id: MessageId,
        hidden: bool,
    },
    /// Delete a message and everything after it.
    DeleteFrom {
        message_id: MessageId,
    },
    Rename {
        title: String,
    },
    /// Change the cast: who's in it, in what order, muted, how likely to
    /// reply. Someone must be in it.
    SetCast {
        cast: Vec<CastMember>,
    },
    SetReplyMode {
        mode: ReplyMode,
    },
    /// Add an empty message right before `before`, by the same author.
    InsertBefore {
        before: MessageId,
    },
    /// Move a message one place up (earlier) or down.
    MoveMessage {
        message_id: MessageId,
        up: bool,
    },
    /// Change who wrote a message.
    SetAuthor {
        message_id: MessageId,
        author: AuthorChoice,
    },
    MoveSwipe {
        message_id: MessageId,
        from: usize,
        to: usize,
    },
    /// Add an empty swipe at the end of a message, and show it.
    AddSwipe {
        message_id: MessageId,
    },
    /// Attach these standalone lorebooks to the chat (replacing the list).
    SetLorebooks {
        ids: Vec<Uuid>,
    },
    /// Play as this persona in the chat (`None`: the default one).
    SetPersona {
        id: Option<Uuid>,
    },
    SetAuthorsNote {
        note: AuthorsNote,
    },
    /// Leave lorebooks from elsewhere out of the chat: these characters'
    /// card lorebooks and these lorebooks (yours, the characters'). Replaces
    /// both.
    SetLoreOff {
        cards: BTreeSet<CharacterId>,
        ids: Vec<Uuid>,
    },
    /// Rewrite a summary by hand: a new version, written from the messages
    /// as they are now.
    EditSummary {
        id: Uuid,
        text: String,
    },
    DeleteSummary {
        id: Uuid,
    },
    /// Make the next prompt's summaries whole: cover what's left out,
    /// rewrite those sent that are out of date or cut short, and combine
    /// them until they fit (see `AssembledPrompt::summary_fix`).
    FixSummaries,
    /// Write a summary again, from its messages as they are now.
    RefreshSummary {
        id: Uuid,
    },
    /// Stop writing summaries.
    StopSummarizing,
}

/// A summary being written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summarizing {
    /// The first and last messages it covers.
    pub from: MessageId,
    pub to: MessageId,
    /// The summary it rewrites, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<Uuid>,
    /// Made from other summaries.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub condensing: bool,
    /// How many more are to be written after it.
    #[serde(default)]
    pub left: usize,
    pub started_at: u64,
}

impl ChatCommand {
    /// Whether it writes a reply (so settings must be saved first).
    pub fn generates(&self) -> bool {
        matches!(self, Self::Send { .. } | Self::Generate { .. } | Self::Regenerate | Self::Continue)
    }
}

/// Who a message can be said to be from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthorChoice {
    /// A character in the chat.
    Character { character_id: CharacterId },
    /// Several characters in the chat, together (one alone is `Character`).
    Cast { character_ids: Vec<CharacterId> },
    /// You, as this persona.
    Persona { id: Uuid },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GenerationKind {
    /// A new message.
    New,
    /// A new swipe of `target`.
    Swipe,
    /// Appending to `target`'s current swipe.
    Continue,
}

/// A generation in progress. Streamed text isn't part of the chat until the
/// generation ends and its result is committed as an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Generation {
    pub id: Uuid,
    pub kind: GenerationKind,
    /// The message being extended or swiped (not set for `New`).
    pub target: Option<MessageId>,
    pub author: Author,
    pub started_at: u64,
    pub by: Option<UserId>,
    /// Everything streamed so far.
    pub text: String,
    pub reasoning: String,
    /// How long the reasoning took (ms), once the reply's text started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_ms: Option<u64>,
}

/// How much of a generation a client has shown: the lengths (in bytes) of
/// its text and reasoning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shown {
    pub text: usize,
    pub reasoning: usize,
}

impl Generation {
    /// How much of it is shown now.
    pub fn shown(&self) -> Shown {
        Shown { text: self.text.len(), reasoning: self.reasoning.len() }
    }

    /// Cut it back to what was shown. (What's shown is always where it
    /// started: pieces only add on.)
    pub fn keep(&mut self, shown: Shown) {
        let cut = |s: &mut String, len: usize| {
            if len < s.len() && s.is_char_boundary(len) {
                s.truncate(len);
            }
        };
        cut(&mut self.text, shown.text);
        cut(&mut self.reasoning, shown.reasoning);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum GenerationOutcome {
    /// Finished; its result was committed.
    Done,
    /// Stopped by a user; any partial text was committed.
    Aborted,
    /// Failed; nothing was committed.
    Failed { message: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continued_reasoning_starts_a_paragraph() {
        assert_eq!(more_reasoning("First.", "Then."), "First.\n\nThen.");
        assert_eq!(more_reasoning("First.\n", ""), "First.");
        assert_eq!(more_reasoning("", " Then."), "Then.");
        assert_eq!(more_reasoning_ms(Some(1000), Some(500)), Some(1500));
        assert_eq!(more_reasoning_ms(None, Some(500)), Some(500));
        assert_eq!(more_reasoning_ms(Some(1000), None), Some(1000));
    }

    #[test]
    fn stop_reasons_from_every_provider() {
        let info = |reason: Option<&str>, stopped| GenInfo {
            connection: String::new(),
            model: String::new(),
            provider: None,
            finish_reason: reason.map(str::to_owned),
            stopped,
            usage: Usage::default(),
            elapsed_ms: 0,
            reasoning_ms: None,
        };
        let reason = |r: &str| info(Some(r), false).stop_reason();
        for r in ["stop", "end_turn", "STOP"] {
            assert_eq!(reason(r), Some(StopReason::Finished), "{r}");
        }
        for r in ["length", "max_tokens", "MAX_TOKENS"] {
            assert_eq!(reason(r), Some(StopReason::Length), "{r}");
        }
        for r in ["content_filter", "refusal", "SAFETY"] {
            assert_eq!(reason(r), Some(StopReason::Filtered), "{r}");
        }
        assert_eq!(reason("stop_sequence"), Some(StopReason::StopSequence));
        assert_eq!(reason("tool_calls"), Some(StopReason::Other));
        assert_eq!(info(None, false).stop_reason(), None);
        assert_eq!(info(Some("stop"), true).stop_reason(), Some(StopReason::Stopped));
    }

    #[test]
    fn a_stopped_generation_keeps_what_was_shown() {
        let mut g = Generation {
            id: Uuid::nil(),
            kind: GenerationKind::New,
            target: None,
            author: Author::System,
            started_at: 0,
            by: None,
            text: "Héllo".into(),
            reasoning: "Hm".into(),
            reasoning_ms: None,
        };
        let shown = g.shown();
        g.text.push_str(" there");
        g.keep(shown);
        assert_eq!((g.text.as_str(), g.reasoning.as_str()), ("Héllo", "Hm"));
        // Not in the middle of a character.
        g.keep(Shown { text: 2, reasoning: 9 });
        assert_eq!(g.text, "Héllo");
        g.keep(Shown { text: 1, reasoning: 0 });
        assert_eq!((g.text.as_str(), g.reasoning.as_str()), ("H", ""));
        // Without `shown`, as clients sent it before.
        let old: ChatCommand = serde_json::from_str(r#"{"action":"abort"}"#).unwrap();
        assert_eq!(old, ChatCommand::Abort { shown: None });
    }

    fn chat() -> Chat {
        Chat::new(ChatHeader::new(Uuid::from_u128(1), Uuid::from_u128(2), Vec::new(), "t".into(), 0))
    }

    #[test]
    fn a_header_from_before_casts_has_a_cast_of_one() {
        let aki = Uuid::from_u128(7);
        let old = format!(
            r#"{{"id":"{}","owner":"{}","character_id":"{aki}","title":"t","created_at":0,"card_lorebook_off":true}}"#,
            Uuid::from_u128(1),
            Uuid::from_u128(2)
        );
        let header: ChatHeader = serde_json::from_str(&old).unwrap();
        assert_eq!(header.cast, vec![CastMember::new(aki)]);
        assert_eq!(header.cards_lorebook_off, BTreeSet::from([aki]));
        // And as part of a chat, and written back the new way.
        let in_chat = format!(r#"{},"messages":[],"seq":0,"updated_at":0}}"#, &old[..old.len() - 1]);
        let chat: Chat = serde_json::from_str(&in_chat).unwrap();
        assert_eq!(chat.header, header);
        let again: ChatHeader = serde_json::from_str(&serde_json::to_string(&header).unwrap()).unwrap();
        assert_eq!(again, header);
        let written = serde_json::to_value(&header).unwrap();
        assert!(written.get("character_id").is_none() && written.get("card_lorebook_off").is_none());

        // An old event about the card lorebook means the lead's.
        let mut c = Chat::new(header);
        c.apply(ChatEvent {
            seq: 1,
            at: 0,
            by: None,
            op: ChatOp::LoreOffSet { card: false, ids: Vec::new() },
        })
        .unwrap();
        assert!(c.header.cards_lorebook_off.is_empty());
        c.apply(ChatEvent {
            seq: 2,
            at: 0,
            by: None,
            op: ChatOp::LoreOffSet { card: true, ids: Vec::new() },
        })
        .unwrap();
        assert_eq!(c.header.cards_lorebook_off, BTreeSet::from([aki]));
    }

    #[test]
    fn names_are_joined_for_reading() {
        assert_eq!(join_names([]), "");
        assert_eq!(join_names(["Aki"]), "Aki");
        assert_eq!(join_names(["Aki", "Ren"]), "Aki and Ren");
        assert_eq!(join_names(["Aki", "Ren", "Mio"]), "Aki, Ren and Mio");
    }

    fn ev(seq: u64, op: ChatOp) -> ChatEvent {
        ChatEvent { seq, at: seq * 10, by: None, op }
    }

    fn msg(id: u128, text: &str) -> Message {
        Message::new(Uuid::from_u128(id), Author::System, Swipe::new(text, 0))
    }

    #[test]
    fn renaming_a_character_renames_its_messages_only() {
        let mut c = chat();
        let (alice, bob) = (Uuid::from_u128(5), Uuid::from_u128(6));
        let by = |id, name: &str| Author::Character { character_id: Some(id), name: name.into() };
        let both = Author::cast(vec![
            CastAuthor { character_id: alice, name: "Alice".into() },
            CastAuthor { character_id: bob, name: "Bob".into() },
        ]);
        assert_eq!(both.name(), "Alice and Bob");
        for (seq, (id, author)) in
            [(10, by(alice, "Alice")), (11, by(bob, "Bob")), (12, Author::System), (13, both)]
                .into_iter()
                .enumerate()
        {
            let message = Message::new(Uuid::from_u128(id), author, Swipe::new("hi", 0));
            c.apply(ev(seq as u64 + 1, ChatOp::MessageAdded { message })).unwrap();
        }
        let before = c.updated_at;
        c.apply(ev(5, ChatOp::CharacterRenamed { character_id: alice, name: "Alicia".into() })).unwrap();
        let names: Vec<_> = c.messages.iter().map(|m| (m.author.name().to_owned(), m.rev)).collect();
        assert_eq!(
            names,
            [("Alicia".into(), 5), ("Bob".into(), 2), ("System".into(), 3), ("Alicia and Bob".into(), 5)]
        );
        // Tidying old messages doesn't make the chat recent.
        assert_eq!(c.updated_at, before);
        assert_eq!(c.seq, 5);
    }

    #[test]
    fn attachments_are_added_once_and_removed() {
        let mut c = chat();
        let m = Uuid::from_u128(10);
        let file = |n: char, kind| Attachment {
            id: n.to_string().repeat(64),
            name: format!("{n}.png"),
            size: 3,
            kind,
            dimensions: None,
        };
        c.apply(ev(1, ChatOp::MessageAdded { message: msg(10, "a") })).unwrap();
        c.apply(ev(2, ChatOp::SwipeAdded { message_id: m, swipe: Swipe::new("b", 0) })).unwrap();
        let (a, b) = (file('a', AttachmentKind::Picture), file('b', AttachmentKind::File));
        let add = |swipe, attachments| ChatOp::AttachmentsAdded { message_id: m, swipe, attachments };
        c.apply(ev(3, add(1, vec![a.clone()]))).unwrap();
        c.apply(ev(4, add(1, vec![a.clone(), b.clone()]))).unwrap();
        assert_eq!(c.messages[0].swipes[1].attachments, [a.clone(), b.clone()]);
        assert!(c.messages[0].swipes[0].attachments.is_empty(), "each swipe has its own");
        assert_eq!(c.messages[0].rev, 4);
        assert_eq!(c.apply(ev(5, add(2, vec![a.clone()]))), Err(ApplyError::NoSuchSwipe));
        let remove =
            |swipe, id: &str| ChatOp::AttachmentRemoved { message_id: m, swipe, attachment_id: id.into() };
        c.apply(ev(5, remove(1, &a.id))).unwrap();
        assert_eq!(c.messages[0].swipes[1].attachments, [b]);
        assert_eq!(c.apply(ev(6, remove(1, &a.id))), Err(ApplyError::NoSuchAttachment));
        // Swipes saved before attachments read as having none.
        let old: Swipe = serde_json::from_str(r#"{"text":"x","created_at":0}"#).unwrap();
        assert!(old.attachments.is_empty());
        assert!(!serde_json::to_string(&old).unwrap().contains("attachments"));
        assert!(is_attachment_id(&"0f".repeat(32)));
        assert!(!is_attachment_id(&"0F".repeat(32)));
        assert!(!is_attachment_id("../a"));
    }

    #[test]
    fn applies_in_order_and_tracks_revs() {
        let mut c = chat();
        let m = Uuid::from_u128(10);
        c.apply(ev(1, ChatOp::MessageAdded { message: msg(10, "a") })).unwrap();
        c.apply(ev(2, ChatOp::MessageAdded { message: msg(11, "b") })).unwrap();
        c.apply(ev(3, ChatOp::SwipeAdded { message_id: m, swipe: Swipe::new("a2", 0) })).unwrap();
        assert_eq!(c.seq, 3);
        assert_eq!(c.updated_at, 30);
        assert_eq!(c.messages[0].active, 1);
        assert_eq!(c.messages[0].text(), "a2");
        assert_eq!(c.messages[0].rev, 3);
        assert_eq!(c.messages[1].rev, 2);
        c.apply(ev(4, ChatOp::SwipeSelected { message_id: m, swipe: 0 })).unwrap();
        assert_eq!((c.messages[0].active, c.messages[0].rev), (0, 3));

        let err = c.apply(ev(6, ChatOp::Renamed { title: "x".into() })).unwrap_err();
        assert_eq!(err, ApplyError::OutOfOrder { expected: 5, got: 6 });
    }

    #[test]
    fn failed_events_change_nothing() {
        let mut c = chat();
        c.apply(ev(1, ChatOp::MessageAdded { message: msg(10, "a") })).unwrap();
        let before = c.clone();
        let m = Uuid::from_u128(10);
        assert_eq!(
            c.apply(ev(2, ChatOp::SwipeDeleted { message_id: m, swipe: 0 })),
            Err(ApplyError::LastSwipe)
        );
        assert_eq!(
            c.apply(ev(2, ChatOp::SwipeSelected { message_id: m, swipe: 3 })),
            Err(ApplyError::NoSuchSwipe)
        );
        assert_eq!(
            c.apply(ev(2, ChatOp::MessageAdded { message: msg(10, "dup") })),
            Err(ApplyError::DuplicateMessage)
        );
        assert_eq!(c, before);
    }

    #[test]
    fn deleting_swipes_keeps_a_sensible_active_swipe() {
        let mut c = chat();
        let m = Uuid::from_u128(10);
        c.apply(ev(1, ChatOp::MessageAdded { message: msg(10, "0") })).unwrap();
        c.apply(ev(2, ChatOp::SwipeAdded { message_id: m, swipe: Swipe::new("1", 0) })).unwrap();
        c.apply(ev(3, ChatOp::SwipeAdded { message_id: m, swipe: Swipe::new("2", 0) })).unwrap();
        // Showing "2"; deleting it shows "1".
        c.apply(ev(4, ChatOp::SwipeDeleted { message_id: m, swipe: 2 })).unwrap();
        assert_eq!(c.messages[0].text(), "1");
        // Deleting an earlier swipe keeps showing the same text.
        c.apply(ev(5, ChatOp::SwipeDeleted { message_id: m, swipe: 0 })).unwrap();
        assert_eq!(c.messages[0].text(), "1");
        assert_eq!(c.messages[0].active, 0);
    }

    #[test]
    fn insert_move_and_reorder() {
        let mut c = chat();
        let (a, b) = (Uuid::from_u128(10), Uuid::from_u128(11));
        c.apply(ev(1, ChatOp::MessageAdded { message: msg(10, "a") })).unwrap();
        c.apply(ev(2, ChatOp::MessageAdded { message: msg(11, "b") })).unwrap();
        c.apply(ev(3, ChatOp::MessageInserted { message: msg(12, "new"), before: b })).unwrap();
        let texts = |c: &Chat| c.messages.iter().map(|m| m.text().to_owned()).collect::<Vec<_>>();
        assert_eq!(texts(&c), ["a", "new", "b"]);
        c.apply(ev(4, ChatOp::MessageMoved { message_id: a, to: 2 })).unwrap();
        assert_eq!(texts(&c), ["new", "b", "a"]);
        assert_eq!(
            c.apply(ev(5, ChatOp::MessageMoved { message_id: a, to: 3 })),
            Err(ApplyError::OutOfRange)
        );

        for (seq, text) in [(5, "a1"), (6, "a2")] {
            c.apply(ev(seq, ChatOp::SwipeAdded { message_id: a, swipe: Swipe::new(text, 0) })).unwrap();
        }
        c.apply(ev(7, ChatOp::SwipeSelected { message_id: a, swipe: 1 })).unwrap();
        // Showing "a1"; moving "a2" first keeps showing "a1".
        c.apply(ev(8, ChatOp::SwipeMoved { message_id: a, from: 2, to: 0 })).unwrap();
        let m = c.message(a).unwrap();
        assert_eq!(m.swipes.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["a2", "a", "a1"]);
        assert_eq!(m.text(), "a1");
        c.apply(ev(9, ChatOp::SwipeMoved { message_id: a, from: 2, to: 1 })).unwrap();
        assert_eq!(c.message(a).unwrap().text(), "a1");
        assert_eq!(c.message(a).unwrap().active, 1);
    }

    /// A chat of messages 10..20, and a summary of `from..=to` written now.
    fn with_messages() -> Chat {
        let mut c = chat();
        for (seq, id) in (10..20).enumerate() {
            c.apply(ev(seq as u64 + 1, ChatOp::MessageAdded { message: msg(id, &format!("m{id}")) }))
                .unwrap();
        }
        c
    }

    fn summary_of(c: &Chat, id: u128, from: u128, to: u128, parts: &[u128]) -> Summary {
        let mut s = Summary {
            id: Uuid::from_u128(id),
            from: Uuid::from_u128(from),
            to: Uuid::from_u128(to),
            versions: Vec::new(),
            active: 0,
            parts: parts.iter().map(|p| Uuid::from_u128(*p)).collect(),
        };
        let fingerprint = c.summary_fingerprint(&s).unwrap();
        s.versions.push(SummaryVersion {
            text: format!("s{id}"),
            fingerprint,
            created_at: 0,
            gen_info: None,
            edited: false,
        });
        s
    }

    fn add(c: &mut Chat, op: ChatOp) {
        c.apply(ev(c.seq + 1, op)).unwrap();
    }

    #[test]
    fn summaries_go_stale_when_their_messages_change() {
        let mut c = with_messages();
        let s = summary_of(&c, 1, 11, 13, &[]);
        add(&mut c, ChatOp::SummaryAdded { summary: s });
        let id = Uuid::from_u128(1);
        let state = |c: &Chat| c.summary_state(c.summary(id).unwrap());
        assert_eq!(state(&c), SummaryState::Current);
        assert_eq!(c.summary_range(c.summary(id).unwrap()), Some(1..4));

        // Messages outside it don't matter.
        add(
            &mut c,
            ChatOp::SwipeEdited {
                message_id: Uuid::from_u128(15),
                swipe: 0,
                text: "x".into(),
                reasoning: None,
                gen_info: None,
            },
        );
        assert_eq!(state(&c), SummaryState::Current);
        // Another swipe shown inside it does; showing the old one again undoes it.
        let m = Uuid::from_u128(12);
        add(&mut c, ChatOp::SwipeAdded { message_id: m, swipe: Swipe::new("other", 0) });
        assert_eq!(state(&c), SummaryState::Stale);
        add(&mut c, ChatOp::SwipeSelected { message_id: m, swipe: 0 });
        assert_eq!(state(&c), SummaryState::Current);

        // An edit by hand is a version written from the messages as they are.
        add(&mut c, ChatOp::SwipeSelected { message_id: m, swipe: 1 });
        let fingerprint = c.summary_fingerprint(c.summary(id).unwrap()).unwrap();
        let version =
            SummaryVersion { text: "new".into(), fingerprint, created_at: 0, gen_info: None, edited: true };
        add(&mut c, ChatOp::SummaryVersionAdded { id, version });
        assert_eq!((c.summary(id).unwrap().text(), state(&c)), ("new", SummaryState::Current));
        add(&mut c, ChatOp::SummaryVersionSelected { id, index: 0 });
        assert_eq!((c.summary(id).unwrap().text(), state(&c)), ("s1", SummaryState::Stale));
        assert_eq!(
            c.apply(ev(c.seq + 1, ChatOp::SummaryVersionSelected { id, index: 2 })),
            Err(ApplyError::NoSuchVersion)
        );

        // Deleting its first message moves its start on.
        add(&mut c, ChatOp::MessageDeleted { message_id: Uuid::from_u128(11) });
        assert_eq!(c.summary(id).unwrap().from, Uuid::from_u128(12));
        assert_eq!(c.summary_range(c.summary(id).unwrap()), Some(1..3));
        // Moving its last before its first loses it.
        add(&mut c, ChatOp::MessageMoved { message_id: Uuid::from_u128(13), to: 0 });
        assert_eq!(state(&c), SummaryState::Lost);
        assert!(c.summary_spans().is_empty());
    }

    #[test]
    fn gaps_spans_and_condensed_summaries() {
        let mut c = with_messages();
        let (a, b) = (summary_of(&c, 1, 10, 12, &[]), summary_of(&c, 2, 15, 16, &[]));
        add(&mut c, ChatOp::SummaryAdded { summary: b });
        add(&mut c, ChatOp::SummaryAdded { summary: a });
        let spans = |c: &Chat| {
            c.summary_spans().iter().map(|s| (s.range(), s.summary.text().to_owned())).collect::<Vec<_>>()
        };
        assert_eq!(spans(&c), [(0..3, "s1".into()), (5..7, "s2".into())]);
        assert_eq!(c.summary_gaps(9), [3..5, 7..9]);
        assert_eq!(c.summary_gaps(4), vec![3..4]);

        // Condensed: one span in place of its parts, which stay.
        assert_eq!(c.summary_levels()[..8], [1, 1, 1, 0, 0, 1, 1, 0]);
        let condensed = summary_of(&c, 3, 10, 16, &[1, 2]);
        add(&mut c, ChatOp::SummaryAdded { summary: condensed });
        assert_eq!(spans(&c), [(0..7, "s3".into())]);
        // Its parts' messages are a level deeper; those between them aren't.
        assert_eq!(c.summary_levels()[..8], [2, 2, 2, 1, 1, 2, 2, 0]);
        assert!(c.is_part(Uuid::from_u128(1)));
        assert_eq!(c.summary_state(c.summary(Uuid::from_u128(3)).unwrap()), SummaryState::Current);
        // A part going stale makes it stale.
        add(
            &mut c,
            ChatOp::SwipeEdited {
                message_id: Uuid::from_u128(11),
                swipe: 0,
                text: "x".into(),
                reasoning: None,
                gen_info: None,
            },
        );
        assert_eq!(c.summary_state(c.summary(Uuid::from_u128(3)).unwrap()), SummaryState::Stale);
        // A branch keeps those that end in it.
        let kept: Vec<_> = c.summaries_up_to(5).iter().map(|s| s.id.as_u128()).collect();
        assert_eq!(kept, [1]);
        // Deleting it brings its parts back.
        add(&mut c, ChatOp::SummaryDeleted { id: Uuid::from_u128(3) });
        assert_eq!(spans(&c).len(), 2);

        // Chats from before summaries have none.
        let json = serde_json::to_string(&c.header).unwrap();
        let mut old: serde_json::Value = serde_json::from_str(&json).unwrap();
        old.as_object_mut().unwrap().remove("summaries");
        let header: ChatHeader = serde_json::from_value(old).unwrap();
        assert!(header.summaries.is_empty());
        let again: ChatHeader = serde_json::from_str(&json).unwrap();
        assert_eq!(again, c.header);
    }

    #[test]
    fn events_round_trip_as_flat_json() {
        let e = ev(1, ChatOp::Renamed { title: "x".into() });
        let json = serde_json::to_string(&e).unwrap();
        assert_eq!(json, r#"{"seq":1,"at":10,"by":null,"op":"renamed","title":"x"}"#);
        assert_eq!(serde_json::from_str::<ChatEvent>(&json).unwrap(), e);
    }
}
