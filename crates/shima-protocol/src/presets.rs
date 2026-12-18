//! Completion presets: an ordered list of prompt blocks plus sampling
//! settings. The prompt is built by walking the enabled blocks in order.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::Role;

/// What a block contributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    /// Free text.
    Custom,
    /// The main instruction. A card's own system prompt replaces it (when
    /// the preset allows), with `{{original}}` standing for this block.
    MainPrompt,
    Description,
    Personality,
    Scenario,
    /// The user's persona.
    Persona,
    /// One message per `<START>` dialogue, as `{{example}}`.
    ExampleDialogue,
    /// Where the chat goes. Its content and role are unused.
    ChatHistory,
    /// Sent after the history. A card's post-history instructions replace
    /// it (when the preset allows), with `{{original}}` standing for this block.
    PostHistory,
    /// Lorebook entries placed before the character (`{{lore}}`).
    LoreBefore,
    /// Lorebook entries placed after the character (`{{lore}}`).
    LoreAfter,
    /// Sent only in a chat with several characters, to keep the reply to
    /// the one replying.
    GroupNudge,
    /// Summaries of earlier messages, standing in for those left out of
    /// the history (`{{summary}}`).
    Summary,
}

impl BlockKind {
    pub const MARKERS: [BlockKind; 12] = [
        BlockKind::MainPrompt,
        BlockKind::LoreBefore,
        BlockKind::Description,
        BlockKind::Personality,
        BlockKind::Scenario,
        BlockKind::Persona,
        BlockKind::LoreAfter,
        BlockKind::ExampleDialogue,
        BlockKind::Summary,
        BlockKind::ChatHistory,
        BlockKind::PostHistory,
        BlockKind::GroupNudge,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BlockKind::Custom => "Custom",
            BlockKind::MainPrompt => "Main prompt",
            BlockKind::Description => "Character description",
            BlockKind::Personality => "Character personality",
            BlockKind::Scenario => "Scenario",
            BlockKind::Persona => "User persona",
            BlockKind::ExampleDialogue => "Example dialogue",
            BlockKind::ChatHistory => "Chat history",
            BlockKind::PostHistory => "Post-history instructions",
            BlockKind::LoreBefore => "Lorebook (before character)",
            BlockKind::LoreAfter => "Lorebook (after character)",
            BlockKind::GroupNudge => "Group nudge",
            BlockKind::Summary => "Summaries",
        }
    }

    /// The template a new block of this kind starts with.
    pub fn default_content(self) -> &'static str {
        match self {
            BlockKind::Custom | BlockKind::ChatHistory | BlockKind::PostHistory => "",
            BlockKind::MainPrompt => {
                "Write {{char}}'s next reply in a fictional chat between {{char}} and {{user}}. Stay in \
                 character, and write one reply only."
            }
            BlockKind::Description => "{{char}}'s description:\n{{description}}",
            BlockKind::Personality => "{{char}}'s personality:\n{{personality}}",
            BlockKind::Scenario => "Scenario:\n{{scenario}}",
            BlockKind::Persona => "{{user}}'s persona:\n{{persona}}",
            BlockKind::ExampleDialogue => "Example dialogue:\n{{example}}",
            BlockKind::LoreBefore | BlockKind::LoreAfter => "{{lore}}",
            BlockKind::GroupNudge => "[Write the next reply only as {{char}}.]",
            BlockKind::Summary => "[Story summary:\n{{summary}}]",
        }
    }

    /// Kinds that may appear once per preset.
    pub fn is_unique(self) -> bool {
        self != BlockKind::Custom
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptBlock {
    pub id: Uuid,
    pub name: String,
    pub kind: BlockKind,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub role: Role,
    /// A macro template: `{{char}}`, `{{description}}`, `{{lore}}`...
    #[serde(default)]
    pub content: String,
    /// Insert inside the chat history instead, this many messages from the
    /// end (0 = after the last message). Not for the history block itself.
    #[serde(default)]
    pub depth: Option<u32>,
    /// Main prompt and post-history blocks: let a character card's own
    /// system prompt / post-history instructions replace this block's text.
    #[serde(default = "yes")]
    pub allow_card_override: bool,
}

fn yes() -> bool {
    true
}

impl PromptBlock {
    pub fn new(kind: BlockKind) -> Self {
        Self {
            id: Uuid::nil(),
            name: kind.label().to_owned(),
            kind,
            enabled: true,
            role: Role::System,
            content: kind.default_content().to_owned(),
            depth: None,
            allow_card_override: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SamplingSettings {
    /// Total budget for prompt and reply, in tokens.
    pub context_tokens: u32,
    /// The longest reply, in tokens.
    pub max_tokens: u32,
    /// `None` leaves each setting to the provider.
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    pub top_k: Option<u32>,
    pub frequency_penalty: Option<f64>,
    pub presence_penalty: Option<f64>,
    pub stop: Vec<String>,
}

impl Default for SamplingSettings {
    fn default() -> Self {
        Self {
            context_tokens: 32_768,
            max_tokens: 1024,
            temperature: None,
            top_p: None,
            top_k: None,
            frequency_penalty: None,
            presence_penalty: None,
            stop: Vec::new(),
        }
    }
}

/// When each chat message in the prompt starts with its author's name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", from = "NamesWire")]
pub enum NamesInPrompt {
    #[default]
    Never,
    /// In chats with several characters.
    Groups,
    Always,
}

impl NamesInPrompt {
    pub const ALL: [NamesInPrompt; 3] = [Self::Never, Self::Groups, Self::Always];

    pub fn label(self) -> &'static str {
        match self {
            Self::Never => "Never",
            Self::Groups => "With several characters",
            Self::Always => "Always",
        }
    }

    /// Whether names are sent, in a chat with this many characters.
    pub fn applies(self, characters: usize) -> bool {
        match self {
            Self::Never => false,
            Self::Groups => characters > 1,
            Self::Always => true,
        }
    }
}

/// As saved: before groups, a switch.
#[derive(Deserialize)]
#[serde(untagged)]
enum NamesWire {
    Switch(bool),
    Mode(NamesMode),
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum NamesMode {
    Never,
    Groups,
    Always,
}

impl From<NamesWire> for NamesInPrompt {
    fn from(wire: NamesWire) -> Self {
        match wire {
            NamesWire::Switch(true) | NamesWire::Mode(NamesMode::Always) => Self::Always,
            NamesWire::Switch(false) | NamesWire::Mode(NamesMode::Never) => Self::Never,
            NamesWire::Mode(NamesMode::Groups) => Self::Groups,
        }
    }
}

/// How much a model thinks before it replies.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reasoning {
    /// Send nothing: the model does what it does by default.
    #[default]
    Default,
    Off,
    Low,
    Medium,
    High,
    Max,
}

impl Reasoning {
    pub const ALL: [Reasoning; 6] =
        [Self::Default, Self::Off, Self::Low, Self::Medium, Self::High, Self::Max];

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Model's default",
            Self::Off => "Off",
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::Max => "Max",
        }
    }
}

/// How replies are requested and how the chat is sent.
#[allow(clippy::struct_excessive_bools)] // independent switches, each its own setting
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReplySettings {
    /// Show the reply as it's written, rather than all at once.
    pub stream: bool,
    /// When each chat message in the prompt starts with `Name: `.
    pub names_in_prompt: NamesInPrompt,
    /// Remove `{{char}}:` from the start of replies.
    pub strip_char_name: bool,
    /// Send consecutive system messages as one.
    pub squash_system: bool,
    pub reasoning: Reasoning,
    /// Ask for the model's thoughts, and keep them with the reply.
    pub show_reasoning: bool,
}

impl Default for ReplySettings {
    fn default() -> Self {
        Self {
            stream: true,
            names_in_prompt: NamesInPrompt::Never,
            strip_char_name: true,
            squash_system: false,
            reasoning: Reasoning::Default,
            show_reasoning: true,
        }
    }
}

/// Defaults for lorebook scanning (a lorebook's own settings win).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoreSettings {
    /// How many recent messages are scanned for keys.
    pub scan_depth: u32,
    /// The most lorebook text added to a prompt, in tokens.
    pub token_budget: u32,
    /// Whether activated entries can activate others.
    pub recursive: bool,
    /// How many rounds of that.
    pub max_recursion: u32,
}

impl Default for LoreSettings {
    fn default() -> Self {
        Self { scan_depth: 4, token_budget: 2048, recursive: false, max_recursion: 3 }
    }
}

/// How a chat's earlier messages are summarized, and used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SummarySettings {
    /// What the summarizer is asked; `{{words}}`, `{{char}}`, `{{user}}`
    /// and `{{group}}` are filled in.
    pub prompt: String,
    /// About how long a summary should be.
    pub words: u32,
    /// Summarize on its own, after a reply, once messages that no summary
    /// covers would be left out of the prompt.
    pub auto: bool,
    pub covered: Covered,
    /// The share of the history's room (in percent) that's always kept
    /// word for word: what's summarized stops short of it.
    pub keep_recent: u8,
    /// The share of the context (in percent) summaries may take before the
    /// oldest are condensed into one.
    pub budget: u8,
}

pub const DEFAULT_SUMMARY_PROMPT: &str = "Summarize this part of a story in about {{words}} words. Keep what \
    will matter later: events, decisions, promises, how relationships changed, injuries, belongings, places, \
    and anything left unresolved. Name who did what. Write in the past tense, and write only the summary.";

impl Default for SummarySettings {
    fn default() -> Self {
        Self {
            prompt: DEFAULT_SUMMARY_PROMPT.to_owned(),
            words: 250,
            auto: true,
            covered: Covered::Verbatim,
            keep_recent: 50,
            budget: 20,
        }
    }
}

/// What goes in the prompt for messages a summary covers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Covered {
    /// The messages themselves while they fit; their summary once they don't.
    #[default]
    Verbatim,
    /// Always the summary: a steadier, smaller prompt.
    Summary,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "StoredPreset")]
pub struct Preset {
    pub id: Uuid,
    pub name: String,
    pub blocks: Vec<PromptBlock>,
    #[serde(default)]
    pub sampling: SamplingSettings,
    #[serde(default)]
    pub lore: LoreSettings,
    #[serde(default)]
    pub reply: ReplySettings,
    #[serde(default)]
    pub summaries: SummarySettings,
    /// Regex scripts used with this preset.
    #[serde(default)]
    pub regexes: Vec<crate::regexes::RegexUse>,
    #[serde(default)]
    pub updated_at: u64,
}

/// A preset as stored, including fields from older versions.
#[derive(Deserialize)]
struct StoredPreset {
    id: Uuid,
    name: String,
    blocks: Vec<PromptBlock>,
    #[serde(default)]
    sampling: SamplingSettings,
    #[serde(default)]
    lore: LoreSettings,
    #[serde(default)]
    reply: ReplySettings,
    #[serde(default)]
    summaries: SummarySettings,
    #[serde(default)]
    regexes: Vec<crate::regexes::RegexUse>,
    #[serde(default)]
    updated_at: u64,
    /// Before card overrides were per block: one switch for both.
    #[serde(default)]
    use_card_prompts: Option<bool>,
}

impl From<StoredPreset> for Preset {
    fn from(p: StoredPreset) -> Self {
        let mut blocks = p.blocks;
        if p.use_card_prompts == Some(false) {
            for b in &mut blocks {
                b.allow_card_override = false;
            }
        }
        Self {
            id: p.id,
            name: p.name,
            blocks,
            sampling: p.sampling,
            lore: p.lore,
            reply: p.reply,
            summaries: p.summaries,
            regexes: p.regexes,
            updated_at: p.updated_at,
        }
    }
}

impl Preset {
    /// The built-in layout: main prompt, character, persona, examples,
    /// history, post-history instructions, group nudge.
    pub fn default_named(name: &str) -> Self {
        let blocks = BlockKind::MARKERS
            .iter()
            .enumerate()
            .map(|(i, kind)| PromptBlock { id: Uuid::from_u128(i as u128 + 1), ..PromptBlock::new(*kind) })
            .collect();
        Self {
            id: Uuid::nil(),
            name: name.to_owned(),
            blocks,
            sampling: SamplingSettings::default(),
            lore: LoreSettings::default(),
            reply: ReplySettings::default(),
            summaries: SummarySettings::default(),
            regexes: Vec::new(),
            updated_at: 0,
        }
    }

    /// Give it a Summaries block, right before the history as in the
    /// built-in layout, if it has none.
    pub fn add_summary_block(&mut self, id: Uuid) {
        if self.blocks.iter().any(|b| b.kind == BlockKind::Summary) {
            return;
        }
        let at =
            self.blocks.iter().position(|b| b.kind == BlockKind::ChatHistory).unwrap_or(self.blocks.len());
        self.blocks.insert(at, PromptBlock { id, ..PromptBlock::new(BlockKind::Summary) });
    }
}

/// Where a part of an assembled prompt came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PartSource {
    Block {
        id: Uuid,
        name: String,
    },
    /// A chat message, by its index in the chat.
    History {
        index: usize,
    },
    /// A lorebook entry placed inside the chat.
    Lore {
        book: String,
        entry: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptPart {
    pub role: Role,
    pub content: String,
    pub source: PartSource,
    /// Estimated.
    pub tokens: usize,
}

/// The prompt as it will be sent, for the inspector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssembledPrompt {
    pub parts: Vec<PromptPart>,
    /// How many of the chat's messages fit.
    pub history_used: usize,
    pub history_total: usize,
    /// How many example dialogues fit (they make room for the history).
    #[serde(default)]
    pub examples_used: usize,
    #[serde(default)]
    pub examples_total: usize,
    /// Prompt size, counted with `tokenizer`.
    pub tokens: usize,
    #[serde(default)]
    pub tokenizer: Tokenizer,
    pub context_tokens: u32,
    pub max_tokens: u32,
    /// Every lorebook entry that activated, and whether it fit the budget.
    #[serde(default)]
    pub lore: Vec<LoreHit>,
    /// Problems found while scanning (e.g. invalid regex keys).
    #[serde(default)]
    pub lore_warnings: Vec<String>,
    /// How many summaries were sent, standing in for earlier messages.
    #[serde(default)]
    pub summaries_used: usize,
    /// Messages left out that no summary covers: forgotten, unless
    /// summarized.
    #[serde(default)]
    pub uncovered_dropped: usize,
    /// Whether the preset has a place for summaries (an enabled Summaries
    /// block); without one they aren't sent.
    #[serde(default)]
    pub summary_block: bool,
    #[serde(default)]
    pub breakdown: TokenBreakdown,
    /// The tokens the history and summaries may take: what's left of the
    /// context after the reply and everything else (bar example dialogues).
    #[serde(default)]
    pub history_room: usize,
    /// About how many tokens of new messages still fit before messages no
    /// summary covers are left out (and the next is summarized).
    #[serde(default)]
    pub headroom: usize,
    /// Whether the preset summarizes on its own after replies.
    #[serde(default)]
    pub auto_summaries: bool,
    /// Messages no summary covers, before the recent ones kept word for
    /// word: what summarizing everything would cover. Only the chat's
    /// preview fills it in.
    #[serde(default)]
    pub unsummarized: usize,
}

/// A prompt's tokens by what they are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenBreakdown {
    /// The preset's blocks: instructions, cards, persona, examples.
    pub prompt: usize,
    pub lore: usize,
    pub summaries: usize,
    pub messages: usize,
}

/// How tokens are counted: the model's own tokenizer where shima has it,
/// else an estimate (picked for the model, see `shima_core::tokens`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tokenizer {
    /// About 3.35 bytes of UTF-8 per token, as SillyTavern estimates.
    #[default]
    Estimate,
    /// OpenAI's GPT-4o and later (o-series, GPT-4.1, GPT-5...).
    O200k,
    /// OpenAI's GPT-4 and GPT-3.5.
    Cl100k,
}

impl Tokenizer {
    pub fn label(self) -> &'static str {
        match self {
            Tokenizer::Estimate => "an estimate",
            Tokenizer::O200k => "OpenAI's o200k tokenizer",
            Tokenizer::Cl100k => "OpenAI's cl100k tokenizer",
        }
    }

    pub fn is_exact(self) -> bool {
        self != Tokenizer::Estimate
    }
}

/// `POST /api/tokens`: texts to count with the user's tokenizer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokensRequest {
    pub texts: Vec<String>,
    /// Count the texts as they'd go into a prompt with this character:
    /// macros (`{{char}}`, `{{user}}`...) filled in.
    #[serde(default)]
    pub character: Option<crate::characters::CharacterFields>,
}

/// The counts, in the order of the texts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenCounts {
    pub tokenizer: Tokenizer,
    pub counts: Vec<usize>,
}

/// `GET /api/chats/{id}/tokens`: each message's size, as shown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageTokens {
    pub tokenizer: Tokenizer,
    pub counts: std::collections::HashMap<uuid::Uuid, usize>,
}

/// One activated lorebook entry, for the inspector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoreHit {
    pub book: String,
    pub entry: String,
    /// Why it activated, e.g. `key "dragon"`.
    pub reason: String,
    pub tokens: usize,
    /// False if it was left out to stay within the token budget.
    pub included: bool,
}

/// `POST /api/chats/{id}/prompt`: preview the next prompt, optionally with
/// an unsaved preset.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptPreview {
    pub preset: Option<Preset>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_global_card_switch_becomes_per_block() {
        let mut json = serde_json::to_value(Preset::default_named("p")).unwrap();
        assert!(json.get("use_card_prompts").is_none());
        json["use_card_prompts"] = false.into();
        let p: Preset = serde_json::from_value(json).unwrap();
        assert!(p.blocks.iter().all(|b| !b.allow_card_override));
        let p: Preset =
            serde_json::from_value(serde_json::to_value(Preset::default_named("p")).unwrap()).unwrap();
        assert!(p.blocks.iter().all(|b| b.allow_card_override));
    }
}
