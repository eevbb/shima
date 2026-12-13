//! Prompt assembly: a preset's enabled blocks, in order, with macros
//! rendered and the chat history fitted to the token budget.
//!
//! The same function builds the prompt that is sent and the one the prompt
//! inspector shows, so the two can't disagree.

use shima_protocol::presets::{AssembledPrompt, BlockKind, PartSource, Preset, PromptBlock, PromptPart};

use crate::Role;
use crate::card::CharacterCard;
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
    /// Activated lorebook text for the two lore slots (empty until lorebooks).
    pub lore_before: &'a str,
    pub lore_after: &'a str,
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
fn render_block(block: &PromptBlock, input: &PromptInput<'_>, env: &mut MapEnv) -> Vec<PromptPart> {
    let d = &input.card.data;
    // A card prompt replaces the block, with {{original}} standing for it.
    let with_card_override = |card_text: &str, env: &mut MapEnv| {
        if input.preset.use_card_prompts && !card_text.trim().is_empty() {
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
        BlockKind::ChatHistory => Vec::new(),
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
        BlockKind::LoreBefore if has(input.lore_before) => {
            with_value("lore", input.lore_before, env).into_iter().collect()
        }
        BlockKind::LoreAfter if has(input.lore_after) => {
            with_value("lore", input.lore_after, env).into_iter().collect()
        }
        BlockKind::ExampleDialogue => example_dialogues(&d.mes_example)
            .into_iter()
            .filter_map(|ex| with_value("example", ex, env))
            .collect(),
        // A marker whose source is empty adds nothing.
        _ => Vec::new(),
    }
}

pub fn assemble(input: &PromptInput<'_>) -> AssembledPrompt {
    let preset = input.preset;
    let mut env = macro_env(input.card, input.user_name, input.persona, input.seed);

    // Blocks before and after the history, and those injected at a depth.
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut injected: Vec<(usize, PromptPart)> = Vec::new();
    let mut has_history = false;
    for block in preset.blocks.iter().filter(|b| b.enabled) {
        if block.kind == BlockKind::ChatHistory {
            has_history = true;
            continue;
        }
        let parts = render_block(block, input, &mut env);
        match block.depth {
            Some(depth) => injected.extend(parts.into_iter().map(|p| (depth as usize, p))),
            None if has_history => after.extend(parts),
            None => before.extend(parts),
        }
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
    // Injections at the same spot keep their preset order.
    let mut chat = Vec::with_capacity(history.len() + injected.len());
    let mut history = history.into_iter();
    for position in 0..=history_used {
        for (_, p) in injected.iter().filter(|(depth, _)| history_used.saturating_sub(*depth) == position) {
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
            extra: Default::default(),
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
            lore_before: "",
            lore_after: "",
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

        preset.use_card_prompts = false;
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
            extra: Default::default(),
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
    fn lore_slots_render_only_with_lore() {
        let (card, preset) = (card(), Preset::default_named("p"));
        let mut i = input(&preset, &card, &[]);
        assert!(!texts(&assemble(&i)).iter().any(|t| t.contains("Dragons")));
        i.lore_before = "Dragons are real.";
        assert_eq!(assemble(&i).parts[1].content, "Dragons are real.");
    }
}
