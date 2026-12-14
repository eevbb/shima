//! Prompt assembly: a preset's enabled blocks, in order, with macros
//! rendered and the chat history fitted to the token budget.
//!
//! The same function builds the prompt that is sent and the one the prompt
//! inspector shows, so the two can't disagree.

use shima_protocol::presets::{AssembledPrompt, BlockKind, PartSource, Preset, PromptBlock, PromptPart};

use crate::Role;
use crate::card::CharacterCard;
use crate::lorebook::activate::{LoreSource, Placement, ScanInput, activate};
use crate::macros::{MapEnv, RenderMode, render};

#[derive(Debug, Clone, Copy)]
pub struct HistoryEntry<'a> {
    pub role: Role,
    pub text: &'a str,
}

pub struct PromptInput<'a> {
    pub preset: &'a Preset,
    pub card: &'a CharacterCard,
    /// `{{user}}`
    pub user_name: &'a str,
    pub persona: &'a str,
    /// Oldest first.
    pub history: &'a [HistoryEntry<'a>],
    /// Lorebooks to scan, in priority order (chat, character, global).
    pub lore: &'a [LoreSource<'a>],
    /// Which greeting the chat starts with, for `@@is_greeting`.
    pub greeting: Option<usize>,
    /// Seeds `{{random}}`, `{{roll}}` and `{{pick}}`.
    pub seed: u64,
}

/// Per-message overhead in the token estimate.
const MESSAGE_OVERHEAD: usize = 4;

/// A rough token count (about 3.5 characters per token), good enough for
/// budgeting.
pub fn estimate_tokens(text: &str) -> usize {
    (text.chars().count() * 2).div_ceil(7)
}

/// The macro values for a character and user. Field values have their own
/// macros (`{{char}}` in a description...) rendered already, since macro
/// output isn't parsed again.
pub fn macro_env(card: &CharacterCard, user_name: &str, persona: &str, seed: u64) -> MapEnv {
    let d = &card.data;
    let mut env =
        MapEnv::new(seed).with("char", card.display_name()).with("user", user_name).with("original", "");
    let fields = [
        ("description", d.description.as_str()),
        ("personality", d.personality.as_str()),
        ("scenario", d.scenario.as_str()),
        ("persona", persona),
        ("mesexamples", d.mes_example.as_str()),
        ("char_version", d.character_version.as_str()),
    ];
    for (name, value) in fields {
        let rendered = render(value, &mut env, RenderMode::Prompt);
        env.set(name, rendered);
    }
    env
}

/// Split `mes_example` into dialogues at each `<START>` line.
pub fn example_dialogues(mes_example: &str) -> Vec<&str> {
    mes_example.split("<START>").map(str::trim).filter(|block| !block.is_empty()).collect()
}

fn part(role: Role, content: String, block: &PromptBlock) -> PromptPart {
    let tokens = estimate_tokens(&content) + MESSAGE_OVERHEAD;
    PromptPart { role, content, source: PartSource::Block { id: block.id, name: block.name.clone() }, tokens }
}

/// Render a template to at most one part (none if it comes out empty).
fn render_part(template: &str, block: &PromptBlock, env: &mut MapEnv) -> Option<PromptPart> {
    let text = render(template, env, RenderMode::Prompt);
    let text = text.trim();
    (!text.is_empty()).then(|| part(block.role, text.to_owned(), block))
}

/// What one (non-history) block renders to: usually one part, none if its
/// source is empty, one per dialogue for examples.
fn render_block(
    block: &PromptBlock,
    input: &PromptInput<'_>,
    lore: &Lore,
    env: &mut MapEnv,
) -> Vec<PromptPart> {
    let d = &input.card.data;
    // A card prompt replaces the block, with {{original}} standing for it.
    let with_card_override = |card_text: &str, env: &mut MapEnv| {
        if block.allow_card_override && !card_text.trim().is_empty() {
            let original = render(&block.content, env, RenderMode::Prompt);
            env.set("original", original.trim());
            let out = render_part(card_text, block, env);
            env.set("original", "");
            out
        } else {
            render_part(&block.content, block, env)
        }
    };
    // Set a macro just for this block.
    let with_value = |name: &str, value: &str, env: &mut MapEnv| {
        let value = render(value, env, RenderMode::Prompt);
        env.set(name, value);
        let out = render_part(&block.content, block, env);
        env.set(name, "");
        out
    };
    let has = |s: &str| !s.trim().is_empty();
    match block.kind {
        BlockKind::Custom => render_part(&block.content, block, env).into_iter().collect(),
        BlockKind::MainPrompt => with_card_override(&d.system_prompt, env).into_iter().collect(),
        BlockKind::PostHistory => with_card_override(&d.post_history_instructions, env).into_iter().collect(),
        BlockKind::Description if has(&d.description) => {
            render_part(&block.content, block, env).into_iter().collect()
        }
        BlockKind::Personality if has(&d.personality) => {
            render_part(&block.content, block, env).into_iter().collect()
        }
        BlockKind::Scenario if has(&d.scenario) => {
            render_part(&block.content, block, env).into_iter().collect()
        }
        BlockKind::Persona if has(input.persona) => {
            render_part(&block.content, block, env).into_iter().collect()
        }
        BlockKind::LoreBefore if has(&lore.before) => {
            with_value("lore", &lore.before, env).into_iter().collect()
        }
        BlockKind::LoreAfter if has(&lore.after) => {
            with_value("lore", &lore.after, env).into_iter().collect()
        }
        BlockKind::ExampleDialogue => example_dialogues(&d.mes_example)
            .into_iter()
            .filter_map(|ex| with_value("example", ex, env))
            .collect(),
        // Chat history is placed by the caller, and a marker whose source is
        // empty adds nothing.
        _ => Vec::new(),
    }
}

/// Where an injected part goes in the chat.
#[derive(Debug, Clone, Copy)]
enum Spot {
    /// Before the last n messages.
    FromEnd(usize),
    /// After the first n messages.
    FromStart(usize),
}

/// Activated lorebook text, by where it goes.
#[derive(Default)]
struct Lore {
    before: String,
    after: String,
    in_chat: Vec<(Spot, PromptPart)>,
    hits: Vec<shima_protocol::presets::LoreHit>,
    warnings: Vec<String>,
}

fn scan_lore(input: &PromptInput<'_>) -> Lore {
    if input.lore.is_empty() {
        return Lore::default();
    }
    // A separate environment, so scanning doesn't shift `{{random}}` in the prompt.
    let mut scan_env = macro_env(input.card, input.user_name, input.persona, input.seed);
    let texts: Vec<String> =
        input.history.iter().map(|h| render(h.text, &mut scan_env, RenderMode::Scan)).collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let (activated, warnings) =
        activate(input.lore, &ScanInput { history: &texts, greeting: input.greeting }, &input.preset.lore);

    let mut env = macro_env(input.card, input.user_name, input.persona, input.seed);
    let mut lore = Lore { warnings, ..Lore::default() };
    for a in activated {
        if a.hit.included {
            let text = render(&a.text, &mut env, RenderMode::Prompt);
            let text = text.trim();
            if !text.is_empty() {
                match a.placement {
                    Placement::BeforeChar | Placement::AfterChar => {
                        let slot = if a.placement == Placement::BeforeChar {
                            &mut lore.before
                        } else {
                            &mut lore.after
                        };
                        if !slot.is_empty() {
                            slot.push('\n');
                        }
                        slot.push_str(text);
                    }
                    Placement::InChat { depth, from_start, role } => {
                        let spot = if from_start {
                            Spot::FromStart(depth as usize)
                        } else {
                            Spot::FromEnd(depth as usize)
                        };
                        let part = PromptPart {
                            role,
                            content: text.to_owned(),
                            source: PartSource::Lore { book: a.hit.book.clone(), entry: a.hit.entry.clone() },
                            tokens: estimate_tokens(text) + MESSAGE_OVERHEAD,
                        };
                        lore.in_chat.push((spot, part));
                    }
                }
            }
        }
        lore.hits.push(a.hit);
    }
    lore
}

pub fn assemble(input: &PromptInput<'_>) -> AssembledPrompt {
    let preset = input.preset;
    let mut lore = scan_lore(input);
    let mut env = macro_env(input.card, input.user_name, input.persona, input.seed);

    // Blocks before and after the history, and those injected at a depth.
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut injected: Vec<(Spot, PromptPart)> = Vec::new();
    let mut has_history = false;
    for block in preset.blocks.iter().filter(|b| b.enabled) {
        if block.kind == BlockKind::ChatHistory {
            has_history = true;
            continue;
        }
        let parts = render_block(block, input, &lore, &mut env);
        match block.depth {
            Some(depth) => injected.extend(parts.into_iter().map(|p| (Spot::FromEnd(depth as usize), p))),
            None if has_history => after.extend(parts),
            None => before.extend(parts),
        }
    }
    // In-chat lore needs a history to go into.
    if has_history {
        injected.append(&mut lore.in_chat);
    }

    // Fit as much recent history as the budget allows; always the newest message.
    let fixed: usize =
        before.iter().chain(&after).chain(injected.iter().map(|(_, p)| p)).map(|p| p.tokens).sum();
    let mut budget = (preset.sampling.context_tokens as usize)
        .saturating_sub(preset.sampling.max_tokens as usize)
        .saturating_sub(fixed);
    let mut history = Vec::new();
    if has_history {
        for (index, entry) in input.history.iter().enumerate().rev() {
            let content = render(entry.text, &mut env, RenderMode::Prompt);
            let tokens = estimate_tokens(&content) + MESSAGE_OVERHEAD;
            if tokens > budget && !history.is_empty() {
                break;
            }
            budget = budget.saturating_sub(tokens);
            history.push(PromptPart {
                role: entry.role,
                content,
                source: PartSource::History { index },
                tokens,
            });
        }
        history.reverse();
    }
    let history_used = history.len();

    // Depth n goes before the last n messages (deeper than the history: first).
    // Injections at the same spot keep their order: preset blocks, then lore.
    let position = |spot: Spot| match spot {
        Spot::FromEnd(depth) => history_used.saturating_sub(depth),
        Spot::FromStart(depth) => depth.min(history_used),
    };
    let mut chat = Vec::with_capacity(history.len() + injected.len());
    let mut history = history.into_iter();
    for at in 0..=history_used {
        for (_, p) in injected.iter().filter(|(spot, _)| position(*spot) == at) {
            chat.push(p.clone());
        }
        chat.extend(history.next());
    }

    let mut parts = before;
    parts.extend(chat);
    parts.extend(after);
    AssembledPrompt {
        tokens: parts.iter().map(|p| p.tokens).sum(),
        parts,
        history_used,
        history_total: input.history.len(),
        context_tokens: preset.sampling.context_tokens,
        max_tokens: preset.sampling.max_tokens,
        lore: lore.hits,
        lore_warnings: lore.warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::CardData;
    use uuid::Uuid;

    fn card() -> CharacterCard {
        CharacterCard {
            data: CardData {
                name: "Aki".into(),
                description: "{{char}} is a fox.".into(),
                scenario: "{{user}} meets {{char}}.".into(),
                mes_example: "<START>\n{{user}}: hi\n{{char}}: hello\n<START>\n\n".into(),
                post_history_instructions: "Be brief. {{original}}".into(),
                ..CardData::default()
            },
            extra: serde_json::Map::default(),
        }
    }

    fn h(role: Role, text: &str) -> HistoryEntry<'_> {
        HistoryEntry { role, text }
    }

    fn input<'a>(
        preset: &'a Preset,
        card: &'a CharacterCard,
        history: &'a [HistoryEntry<'a>],
    ) -> PromptInput<'a> {
        PromptInput {
            preset,
            card,
            user_name: "Mo",
            persona: "",
            history,
            lore: &[],
            greeting: None,
            seed: 1,
        }
    }

    fn texts(p: &AssembledPrompt) -> Vec<&str> {
        p.parts.iter().map(|p| p.content.as_str()).collect()
    }

    #[test]
    fn default_preset_layout_with_macros() {
        let (card, preset) = (card(), Preset::default_named("Default"));
        let history = [h(Role::Assistant, "Hi {{user}}!"), h(Role::User, "Hello")];
        let out = assemble(&input(&preset, &card, &history));
        assert_eq!(
            texts(&out),
            [
                "Write Aki's next reply in a fictional chat between Aki and Mo. Stay in character, and write \
                 one reply only.",
                "Aki's description:\nAki is a fox.",
                "Scenario:\nMo meets Aki.",
                "Example dialogue:\nMo: hi\nAki: hello",
                "Hi Mo!",
                "Hello",
                "Be brief.",
            ]
        );
        assert_eq!(out.parts[4].role, Role::Assistant);
        assert_eq!(out.parts[4].source, PartSource::History { index: 0 });
        assert_eq!((out.history_used, out.history_total), (2, 2));
        assert_eq!(out.tokens, out.parts.iter().map(|p| p.tokens).sum::<usize>());
    }

    #[test]
    fn card_prompts_override_unless_disabled() {
        let mut card = card();
        card.data.system_prompt = "{{original}} Use present tense.".into();
        let mut preset = Preset::default_named("p");
        let out = assemble(&input(&preset, &card, &[]));
        assert!(out.parts[0].content.starts_with("Write Aki's next reply"));
        assert!(out.parts[0].content.ends_with("Use present tense."));

        for b in &mut preset.blocks {
            b.allow_card_override = false;
        }
        let out = assemble(&input(&preset, &card, &[]));
        assert!(!out.parts[0].content.contains("present tense"));
        assert!(!texts(&out).contains(&"Be brief."), "the preset's (empty) post-history block is used");
    }

    #[test]
    fn order_toggles_custom_blocks_and_depth_injection() {
        let card = card();
        let mut preset = Preset::default_named("p");
        // Disable everything but history, then add custom blocks.
        for b in &mut preset.blocks {
            b.enabled = b.kind == BlockKind::ChatHistory;
        }
        let custom = |name: &str, content: &str, depth: Option<u32>, role: Role| PromptBlock {
            id: Uuid::from_u128(name.bytes().fold(100, |h, b| h * 31 + u128::from(b))),
            name: name.into(),
            content: content.into(),
            depth,
            role,
            ..PromptBlock::new(BlockKind::Custom)
        };
        preset.blocks.insert(0, custom("top", "Top", None, Role::System));
        preset.blocks.push(custom("note", "[Note for {{char}}]", Some(1), Role::System));
        preset.blocks.push(custom("note2", "Also", Some(1), Role::System));
        preset.blocks.push(custom("deep", "Deep", Some(99), Role::User));
        preset.blocks.push(custom("end", "End", None, Role::User));
        preset.blocks.push(custom("off", "Off", None, Role::User));
        preset.blocks.last_mut().unwrap().enabled = false;

        let history = [h(Role::User, "a"), h(Role::Assistant, "b"), h(Role::User, "c")];
        let out = assemble(&input(&preset, &card, &history));
        assert_eq!(texts(&out), ["Top", "Deep", "a", "b", "[Note for Aki]", "Also", "c", "End"]);
        assert_eq!(out.parts[1].role, Role::User);
    }

    #[test]
    fn drops_oldest_history_over_budget_but_keeps_the_newest() {
        let card = CharacterCard {
            data: CardData { name: "A".into(), ..Default::default() },
            extra: serde_json::Map::default(),
        };
        let long = "x".repeat(700); // ~200 tokens
        let history: Vec<_> = (0..10).map(|_| h(Role::User, &long)).collect();
        let prompt = |context_tokens| {
            let mut preset = Preset::default_named("p");
            preset.sampling.context_tokens = context_tokens;
            preset.sampling.max_tokens = 100;
            assemble(&input(&preset, &card, &history))
        };
        // Main prompt (~35 tokens) + 3 messages fit in 800 - 100.
        let out = prompt(800);
        assert_eq!((out.parts.len(), out.history_used), (1 + 3, 3));
        // Nothing fits, but the last message is still sent.
        assert_eq!(prompt(10).history_used, 1);
    }

    #[test]
    fn lorebook_entries_fill_slots_and_inject_into_chat() {
        use crate::lorebook::{Lorebook, LorebookEntry};
        let entry = |keys: &[&str], content: &str, position: Option<&str>| LorebookEntry {
            keys: keys.iter().map(|k| (*k).to_owned()).collect(),
            content: content.into(),
            position: position.map(Into::into),
            ..LorebookEntry::default()
        };
        let book = Lorebook {
            entries: vec![
                entry(&["dragon"], "Dragons are real, {{user}}.", None),
                entry(&["dragon"], "Dragons fear {{char}}.", Some("after_char")),
                entry(&["dragon"], "@@depth 0\n[Dragon nearby]", None),
                entry(&["unicorn"], "No.", None),
            ],
            ..Default::default()
        };
        let (card, preset) = (card(), Preset::default_named("p"));
        let history = [h(Role::User, "a dragon!")];
        let mut i = input(&preset, &card, &history);
        assert!(!texts(&assemble(&i)).iter().any(|t| t.contains("Dragons")));

        let sources = [LoreSource { name: "World", book: &book }];
        i.lore = &sources;
        let out = assemble(&i);
        let t = texts(&out);
        assert_eq!(t[1], "Dragons are real, Mo.");
        assert_eq!(t[4], "Dragons fear Aki.");
        let note = t.iter().position(|t| *t == "[Dragon nearby]").unwrap();
        assert_eq!(t[note + 1], "Be brief.", "depth 0 is after the last message");
        assert_eq!(out.lore.len(), 3);
        assert!(out.lore.iter().all(|h| h.included && h.book == "World"));
        assert_eq!(out.parts[note].source, PartSource::Lore { book: "World".into(), entry: "dragon".into() });
    }
}
