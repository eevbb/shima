//! Wire types shared between `shima-server` and `shima-ui`.
//!
//! Everything here must compile for both native and `wasm32-unknown-unknown`,
//! so keep it to plain serde types with no IO.

#![cfg_attr(test, allow(clippy::unwrap_used))]

pub mod chat;
pub mod import;
pub mod layouts;
pub mod logs;
pub mod messages;
pub mod pictures;
pub mod presets;
pub mod regexes;
pub mod themes;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Bumped whenever the WebSocket or REST shapes change incompatibly.
pub const PROTOCOL_VERSION: u32 = 3;

pub type UserId = Uuid;

/// Author role of a prompt message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    #[default]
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

/// Public view of a user account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserInfo {
    pub id: UserId,
    pub username: String,
    pub is_admin: bool,
}

pub mod auth {
    use super::{Deserialize, Serialize, UserInfo};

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
    //! AI provider connections. Credentials (API keys / proxy passwords) live
    //! in a keyring of named keys that connections point to. They're
    //! write-only: the server never sends a key back, only a hint of it.

    use super::{Deserialize, Serialize, Uuid};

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

        /// Whether requests to this provider carry `param`. The adapters and
        /// the preset editor both go by this.
        pub fn supports(self, param: SamplingParam) -> bool {
            use SamplingParam::{FrequencyPenalty, PresencePenalty, Stop, Temperature, TopK, TopP};
            match param {
                Temperature | TopP | Stop => true,
                TopK => matches!(self, Self::Anthropic | Self::Gemini | Self::OpenRouter | Self::Custom),
                FrequencyPenalty | PresencePenalty => self != Self::Anthropic,
            }
        }

        /// Whether requests to this provider carry the preset's reasoning
        /// choice (models that can't take it ignore or reject it).
        pub fn supports_reasoning(self) -> bool {
            self != Self::Mistral
        }
    }

    /// The optional sampling settings of a preset.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SamplingParam {
        Temperature,
        TopP,
        TopK,
        FrequencyPenalty,
        PresencePenalty,
        Stop,
    }

    impl SamplingParam {
        pub const ALL: [SamplingParam; 6] = [
            Self::Temperature,
            Self::TopP,
            Self::TopK,
            Self::FrequencyPenalty,
            Self::PresencePenalty,
            Self::Stop,
        ];

        /// Sent to every provider.
        pub fn shared(self) -> bool {
            ProviderKind::ALL.iter().all(|p| p.supports(self))
        }

        /// The values `provider` accepts, for settings that have a range.
        /// Values outside it are brought within before sending.
        pub fn range(self, provider: ProviderKind) -> Option<(f64, f64)> {
            match self {
                Self::Temperature => Some(match provider {
                    ProviderKind::Anthropic => (0.0, 1.0),
                    ProviderKind::Mistral => (0.0, 1.5),
                    _ => (0.0, 2.0),
                }),
                Self::TopP => Some((0.0, 1.0)),
                Self::FrequencyPenalty | Self::PresencePenalty => Some((-2.0, 2.0)),
                Self::TopK | Self::Stop => None,
            }
        }

        /// The widest range across providers, for showing settings
        /// regardless of the provider.
        pub fn widest_range(self) -> Option<(f64, f64)> {
            ProviderKind::ALL
                .iter()
                .filter_map(|p| self.range(*p))
                .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        }
    }

    /// How the credential is attached to requests.
    #[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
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
        /// The keyring key it uses, if any (and it still exists).
        pub key_id: Option<Uuid>,
    }

    /// A key in the keyring, as the browser sees it (`GET /api/keys`).
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct KeyInfo {
        pub id: Uuid,
        pub name: String,
        /// Enough of the key to tell keys apart, e.g. `sk-…3f9a`.
        pub hint: String,
        /// The connections using it.
        pub used_by: Vec<Uuid>,
    }

    /// Body of `POST /api/keys` (`value` required) and `PUT /api/keys/{id}`
    /// (`value` replaces the key if given).
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct KeyInput {
        pub name: String,
        #[serde(default)]
        pub value: Option<String>,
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
        /// A key from the keyring.
        #[serde(default)]
        pub key_id: Option<Uuid>,
    }

    /// Body of `POST /api/connections/probe-models`: list models for settings
    /// that may not be saved yet.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    pub struct ProbeModels {
        pub input: ConnectionInput,
        /// Ask the provider again instead of using the list fetched before.
        #[serde(default)]
        pub refresh: bool,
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

pub mod characters {
    //! The character library.

    use super::{Deserialize, Serialize, Uuid};
    use crate::chat::CharacterId;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct CharacterSummary {
        pub id: CharacterId,
        pub name: String,
        pub creator: String,
        pub tags: Vec<String>,
        pub has_avatar: bool,
        pub created_at: u64,
        pub updated_at: u64,
        /// The start of the creator notes or description, for lists.
        pub preview: String,
    }

    /// The editable text fields of a card. Everything else in the card
    /// (lorebook, extensions, assets) is kept as it is when these change.
    #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct CharacterFields {
        pub name: String,
        pub nickname: String,
        pub description: String,
        pub personality: String,
        pub scenario: String,
        pub first_mes: String,
        pub alternate_greetings: Vec<String>,
        pub mes_example: String,
        pub system_prompt: String,
        pub post_history_instructions: String,
        pub creator_notes: String,
        pub creator: String,
        pub character_version: String,
        pub tags: Vec<String>,
    }

    /// `POST /api/characters/{id}/rename`
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct RenameCharacter {
        pub name: String,
        /// Also change the name on the character's messages in the user's
        /// chats with it.
        #[serde(default)]
        pub in_chats: bool,
    }

    /// The answer to [`RenameCharacter`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub struct CharacterRenamed {
        /// Chats whose messages were changed.
        pub chats: usize,
    }

    /// `GET /api/characters/{id}`
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct CharacterDetail {
        pub summary: CharacterSummary,
        pub fields: CharacterFields,
        /// The card's own lorebook, if it has one.
        #[serde(default)]
        pub card_lorebook: Option<CardLorebook>,
        pub asset_count: usize,
        /// Standalone lorebooks linked to this character.
        #[serde(default)]
        pub lorebooks: Vec<Uuid>,
        /// Regex scripts used in this character's chats.
        #[serde(default)]
        pub regexes: Vec<crate::regexes::RegexUse>,
        #[serde(flatten)]
        pub defaults: CharacterDefaults,
        /// The SHA-256 of its avatar's bytes, if it has one: an editor
        /// keeps it, to go back to it (see `PUT .../avatar/use`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub avatar_id: Option<String>,
    }

    /// Which of a character's avatars to use: one it had before (by
    /// [`CharacterDetail::avatar_id`]), or none.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct UseAvatar {
        pub avatar_id: Option<String>,
    }

    /// A character card's own lorebook, in brief.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct CardLorebook {
        /// As shown: see [`card_lorebook_name`].
        pub name: String,
        #[serde(default)]
        pub description: String,
        pub entries: usize,
    }

    /// What a card's lorebook is called: its own name if it has one, else
    /// after the character.
    pub fn card_lorebook_name(character: &str, own: Option<&str>) -> String {
        own.map(str::trim)
            .filter(|n| !n.is_empty())
            .map_or_else(|| format!("{character}'s card lorebook"), str::to_owned)
    }

    /// What chats with a character use unless they choose otherwise
    /// (`PUT /api/characters/{id}/defaults`).
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct CharacterDefaults {
        /// The persona you play as (else your default one).
        pub persona_id: Option<Uuid>,
        /// The preset prompts are built with (else the one in Settings).
        pub preset_id: Option<Uuid>,
    }

    /// Export formats for `GET /api/characters/{id}/export?format=...`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum ExportFormat {
        Png,
        Charx,
        JsonV3,
        JsonV2,
    }
}

pub mod settings {
    use super::{Deserialize, Serialize, Uuid};

    /// Who the user plays as: the name characters call them (`{{user}}`) and
    /// a description added to the prompt (`{{persona}}`).
    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct Persona {
        pub id: Uuid,
        pub name: String,
        pub description: String,
        /// Changes when the picture changes; 0 = no picture.
        pub avatar: u64,
    }

    /// Per-user preferences.
    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    #[serde(default, from = "StoredSettings")]
    pub struct UserSettings {
        pub personas: Vec<Persona>,
        /// The persona chats use unless they choose another (the first if unset).
        pub persona_id: Option<Uuid>,
        /// The connection used to generate replies.
        pub connection_id: Option<Uuid>,
        /// The connection that writes summaries (the replies' if unset).
        pub summary_connection_id: Option<Uuid>,
        /// The model that writes summaries (the connection's if unset).
        pub summary_model: Option<String>,
        /// The preset used to build prompts (the first one if unset).
        pub preset_id: Option<Uuid>,
        /// Standalone lorebooks used in all of this user's chats.
        pub lorebook_ids: Vec<Uuid>,
        /// Regex scripts used in all of this user's chats.
        pub regexes: Vec<crate::regexes::RegexUse>,
        /// The theme the app is shown in (shima's own colors if unset).
        pub theme_id: Option<Uuid>,
        /// The layout the app is shown in (shima's own if unset).
        pub layout_id: Option<Uuid>,
        /// What messages show, and their actions.
        pub messages: crate::messages::MessageSettings,
        /// How each list page is sorted and paged, by the list's name.
        pub lists: std::collections::BTreeMap<String, ListPrefs>,
        /// A sound when a chat's replies are done.
        pub reply_sound: ReplySound,
    }

    /// A sound when a chat's replies are done.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct ReplySound {
        pub when: SoundWhen,
        /// In percent.
        pub volume: u8,
    }

    impl Default for ReplySound {
        fn default() -> Self {
            Self { when: SoundWhen::Off, volume: 60 }
        }
    }

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum SoundWhen {
        #[default]
        Off,
        /// Unless a tab in front shows the chat.
        Away,
        Always,
    }

    /// How a list page is sorted and paged; its own default when unset.
    #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct ListPrefs {
        /// The name of the sort chosen.
        #[serde(skip_serializing_if = "Option::is_none")]
        pub sort: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub per_page: Option<u32>,
    }

    impl UserSettings {
        /// The persona a chat uses: its own choice if it still exists, else
        /// the default, else the first.
        pub fn persona(&self, chosen: Option<Uuid>) -> Option<&Persona> {
            let find = |id: Option<Uuid>| id.and_then(|id| self.personas.iter().find(|p| p.id == id));
            find(chosen).or_else(|| find(self.persona_id)).or(self.personas.first())
        }
    }

    /// Settings as stored, including fields from older versions.
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct StoredSettings {
        personas: Vec<Persona>,
        persona_id: Option<Uuid>,
        connection_id: Option<Uuid>,
        summary_connection_id: Option<Uuid>,
        summary_model: Option<String>,
        preset_id: Option<Uuid>,
        lorebook_ids: Vec<Uuid>,
        regexes: Vec<crate::regexes::RegexUse>,
        theme_id: Option<Uuid>,
        layout_id: Option<Uuid>,
        messages: crate::messages::MessageSettings,
        lists: std::collections::BTreeMap<String, ListPrefs>,
        reply_sound: ReplySound,
        /// Before personas: one name and description.
        display_name: String,
        persona: String,
    }

    /// The id given to a persona made from the old single name/description.
    pub const MIGRATED_PERSONA: Uuid = Uuid::from_u128(1);

    impl From<StoredSettings> for UserSettings {
        fn from(s: StoredSettings) -> Self {
            let mut personas = s.personas;
            if personas.is_empty() && !(s.display_name.trim().is_empty() && s.persona.trim().is_empty()) {
                personas.push(Persona {
                    id: MIGRATED_PERSONA,
                    name: s.display_name.trim().to_owned(),
                    description: s.persona,
                    avatar: 0,
                });
            }
            Self {
                personas,
                persona_id: s.persona_id,
                connection_id: s.connection_id,
                summary_connection_id: s.summary_connection_id,
                summary_model: s.summary_model.filter(|m| !m.trim().is_empty()),
                preset_id: s.preset_id,
                lorebook_ids: s.lorebook_ids,
                regexes: s.regexes,
                theme_id: s.theme_id,
                layout_id: s.layout_id,
                messages: s.messages.normalized(),
                lists: s.lists,
                reply_sound: s.reply_sound,
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn old_name_and_persona_become_a_persona() {
            let s: UserSettings =
                serde_json::from_str(r#"{"display_name": "Mo", "persona": "A traveler."}"#).unwrap();
            assert_eq!(s.personas.len(), 1);
            assert_eq!(
                (s.personas[0].name.as_str(), s.personas[0].description.as_str()),
                ("Mo", "A traveler.")
            );
            assert_eq!(s.persona(None).map(|p| p.id), Some(MIGRATED_PERSONA));
            let s: UserSettings = serde_json::from_str("{}").unwrap();
            assert!(s.personas.is_empty() && s.persona(None).is_none());
        }

        #[test]
        fn a_chats_choice_falls_back_to_the_default() {
            let p = |n: u128| Persona { id: Uuid::from_u128(n), ..Persona::default() };
            let s = UserSettings {
                personas: vec![p(1), p(2), p(3)],
                persona_id: Some(Uuid::from_u128(2)),
                ..UserSettings::default()
            };
            assert_eq!(s.persona(Some(Uuid::from_u128(3))).unwrap().id.as_u128(), 3);
            assert_eq!(s.persona(Some(Uuid::from_u128(9))).unwrap().id.as_u128(), 2);
            assert_eq!(s.persona(None).unwrap().id.as_u128(), 2);
        }
    }
}

pub mod usage {
    //! When each of a user's things was last used, so lists can show the
    //! latest first (`GET /api/usage`).
    use std::collections::HashMap;

    use super::{Deserialize, Serialize, Uuid};

    /// The kinds of things whose use is kept.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Used {
        Persona,
        Preset,
        Connection,
        Lorebook,
        Key,
        Regex,
    }

    impl Used {
        pub const ALL: [Used; 6] =
            [Used::Persona, Used::Preset, Used::Connection, Used::Lorebook, Used::Key, Used::Regex];
    }

    /// Milliseconds since the epoch, by kind and id; what was never used
    /// isn't there.
    #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(default)]
    pub struct LastUsed {
        pub personas: HashMap<Uuid, u64>,
        pub presets: HashMap<Uuid, u64>,
        pub connections: HashMap<Uuid, u64>,
        pub lorebooks: HashMap<Uuid, u64>,
        pub keys: HashMap<Uuid, u64>,
        pub regexes: HashMap<Uuid, u64>,
    }

    impl LastUsed {
        pub fn of(&self, kind: Used) -> &HashMap<Uuid, u64> {
            match kind {
                Used::Persona => &self.personas,
                Used::Preset => &self.presets,
                Used::Connection => &self.connections,
                Used::Lorebook => &self.lorebooks,
                Used::Key => &self.keys,
                Used::Regex => &self.regexes,
            }
        }

        pub fn of_mut(&mut self, kind: Used) -> &mut HashMap<Uuid, u64> {
            match kind {
                Used::Persona => &mut self.personas,
                Used::Preset => &mut self.presets,
                Used::Connection => &mut self.connections,
                Used::Lorebook => &mut self.lorebooks,
                Used::Key => &mut self.keys,
                Used::Regex => &mut self.regexes,
            }
        }

        /// When `id` was last used (0: never).
        pub fn at(&self, kind: Used, id: Uuid) -> u64 {
            self.of(kind).get(&id).copied().unwrap_or(0)
        }
    }
}

pub mod lorebooks {
    //! Standalone lorebooks (the books themselves are `shima_core::lorebook::Lorebook`).

    use super::{Deserialize, Serialize, Uuid};

    /// `GET /api/lorebooks`
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct LorebookSummary {
        pub id: Uuid,
        pub name: String,
        pub description: String,
        pub entries: usize,
        pub updated_at: u64,
    }
}

pub mod ws {
    use super::{Deserialize, Serialize, UserInfo, Uuid};
    use crate::chat::{Chat, ChatCommand, ChatEvent, ChatId, Generation, GenerationOutcome};

    /// Messages sent by the browser over `/api/ws`.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    pub enum ClientMsg {
        Ping {
            nonce: u64,
        },
        /// Start receiving a chat's events. With `since`, the server sends only
        /// the events after that seq if it still can, else a full snapshot.
        Subscribe {
            chat_id: ChatId,
            #[serde(default)]
            since: Option<u64>,
        },
        Unsubscribe {
            chat_id: ChatId,
        },
        Command {
            request_id: u64,
            chat_id: ChatId,
            command: ChatCommand,
        },
    }

    /// How a subscription catches up.
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    pub enum ChatSync {
        Snapshot {
            chat: Box<Chat>,
        },
        /// The events after the client's `since`, possibly none.
        Events {
            events: Vec<ChatEvent>,
        },
    }

    /// What changed, for lists other tabs should refresh.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Resource {
        Characters,
        Chats,
        Connections,
        Settings,
        Presets,
        Lorebooks,
        Regexes,
        Themes,
        Layouts,
        /// When things were last used (`usage::LastUsed`).
        Usage,
        /// Requests to providers and their responses (`logs`).
        Logs,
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
            /// The server's clock (ms since the epoch), which the times it
            /// sends are by: the browser's may be off.
            #[serde(default)]
            server_time: u64,
        },
        Pong {
            nonce: u64,
            /// The server's clock when it answered (ms since the epoch).
            #[serde(default)]
            server_time: u64,
        },
        Error {
            message: String,
        },
        Subscribed {
            chat_id: ChatId,
            sync: ChatSync,
            generation: Option<Generation>,
            /// The summary being written, if one is.
            #[serde(default)]
            summarizing: Option<crate::chat::Summarizing>,
        },
        Events {
            chat_id: ChatId,
            events: Vec<ChatEvent>,
        },
        GenerationStarted {
            chat_id: ChatId,
            generation: Generation,
        },
        /// More streamed text, to append.
        GenerationDelta {
            chat_id: ChatId,
            id: Uuid,
            text: String,
            reasoning: String,
            /// How long the reasoning took (ms), once the reply's text starts.
            #[serde(default, skip_serializing_if = "Option::is_none")]
            reasoning_ms: Option<u64>,
        },
        /// Sent after the generation's result (if any) was sent as an event.
        GenerationEnded {
            chat_id: ChatId,
            id: Uuid,
            outcome: GenerationOutcome,
        },
        /// The replies asked for in a chat are all written, or stopped
        /// short (one failed or was stopped). Sent to every tab of the
        /// chat's owner, watching the chat or not, so they can let them know.
        /// `id` is the last reply's generation, the same in each tab.
        RepliesEnded {
            chat_id: ChatId,
            id: Uuid,
            outcome: GenerationOutcome,
        },
        /// A summary is being written (one of several, maybe).
        SummaryStarted {
            chat_id: ChatId,
            summarizing: crate::chat::Summarizing,
        },
        /// No summary is being written any more: done, stopped, or failed
        /// with `error`.
        SummaryEnded {
            chat_id: ChatId,
            #[serde(default)]
            error: Option<String>,
        },
        /// The answer to a `Command`.
        CommandResult {
            request_id: u64,
            error: Option<String>,
        },
        Changed {
            resource: Resource,
        },
        /// The chat was deleted or can't be opened; the subscription is gone.
        ChatClosed {
            chat_id: ChatId,
            reason: String,
            /// It was deleted: pages showing it close it.
            #[serde(default)]
            deleted: bool,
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
