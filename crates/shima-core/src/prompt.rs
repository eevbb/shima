//! The default prompt: what gets sent to the model before presets exist.
//!
//! Layout: main prompt (the card's system prompt, or a default), the
//! character's description, personality and scenario, the user's persona,
//! example dialogue, then as much chat history as fits, then the card's
//! post-history instructions.

use crate::Role;
use crate::card::CharacterCard;
use crate::macros::{MapEnv, RenderMode, render};

pub const DEFAULT_MAIN_PROMPT: &str = "Write {{char}}'s next reply in a fictional chat between {{char}} and \
     {{user}}. Stay in character, and write one reply only.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptMessage {
    pub role: Role,
    pub content: String,
}

#[derive(Debug, Clone, Copy)]
pub struct HistoryEntry<'a> {
    pub role: Role,
    pub text: &'a str,
}

pub struct DefaultPrompt<'a> {
    pub card: &'a CharacterCard,
    /// `{{user}}`
    pub user_name: &'a str,
    pub persona: &'a str,
    /// Oldest first.
    pub history: &'a [HistoryEntry<'a>],
    /// Total budget for prompt and reply.
    pub context_tokens: usize,
    /// Reserved for the reply.
    pub reply_tokens: usize,
    /// Seeds `{{random}}`, `{{roll}}` and `{{pick}}`.
    pub seed: u64,
}

/// A rough token count (about 3.5 characters per token, plus a little
/// per-message overhead), good enough for budgeting.
pub fn estimate_tokens(text: &str) -> usize {
    (text.chars().count() * 2).div_ceil(7)
}

/// The macro values for a character and user.
pub fn macro_env(card: &CharacterCard, user_name: &str, persona: &str, seed: u64) -> MapEnv {
    let d = &card.data;
    MapEnv::new(seed)
        .with("char", card.display_name())
        .with("user", user_name)
        .with("description", d.description.as_str())
        .with("personality", d.personality.as_str())
        .with("scenario", d.scenario.as_str())
        .with("persona", persona)
        .with("mesexamples", d.mes_example.as_str())
        .with("char_version", d.character_version.as_str())
        .with("original", "")
}

/// Split `mes_example` into dialogues at each `<START>` line.
pub fn example_dialogues(mes_example: &str) -> Vec<&str> {
    mes_example.split("<START>").map(str::trim).filter(|block| !block.is_empty()).collect()
}

pub fn build(p: &DefaultPrompt<'_>) -> Vec<PromptMessage> {
    let d = &p.card.data;
    let mut env = macro_env(p.card, p.user_name, p.persona, p.seed);
    let render_with_original = |template: &str, original: &str, env: &mut MapEnv| {
        env.set("original", original);
        let out = render(template, env, RenderMode::Prompt);
        env.set("original", "");
        out
    };

    let mut head = Vec::new();
    let mut system = |text: String| {
        let text = text.trim().to_owned();
        if !text.is_empty() {
            head.push(PromptMessage { role: Role::System, content: text });
        }
    };
    let default_main = render(DEFAULT_MAIN_PROMPT, &mut env, RenderMode::Prompt);
    if d.system_prompt.trim().is_empty() {
        system(default_main);
    } else {
        system(render_with_original(&d.system_prompt, &default_main, &mut env));
    }
    let char_name = p.card.display_name();
    let labelled = |label: String, text: &str, env: &mut MapEnv| {
        let text = render(text, env, RenderMode::Prompt);
        if text.trim().is_empty() { String::new() } else { format!("{label}:\n{}", text.trim()) }
    };
    system(labelled(format!("{char_name}'s description"), &d.description, &mut env));
    system(labelled(format!("{char_name}'s personality"), &d.personality, &mut env));
    system(labelled("Scenario".into(), &d.scenario, &mut env));
    system(labelled(format!("{}'s persona", p.user_name), p.persona, &mut env));
    for dialogue in example_dialogues(&d.mes_example) {
        system(labelled("Example dialogue".into(), dialogue, &mut env));
    }

    let post = render_with_original(&d.post_history_instructions, "", &mut env);
    let post = post.trim();
    let cost = |m: &PromptMessage| estimate_tokens(&m.content) + 4;

    let fixed: usize = head.iter().map(cost).sum::<usize>() + estimate_tokens(post) + 4;
    let mut budget = p.context_tokens.saturating_sub(p.reply_tokens).saturating_sub(fixed);
    let mut history = Vec::new();
    for entry in p.history.iter().rev() {
        let message =
            PromptMessage { role: entry.role, content: render(entry.text, &mut env, RenderMode::Prompt) };
        let c = cost(&message);
        // Always keep the newest message, even over budget.
        if c > budget && !history.is_empty() {
            break;
        }
        budget = budget.saturating_sub(c);
        history.push(message);
    }
    history.reverse();

    let mut out = head;
    out.extend(history);
    if !post.is_empty() {
        out.push(PromptMessage { role: Role::System, content: post.to_owned() });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::CardData;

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

    #[test]
    fn builds_sections_in_order_with_macros() {
        let card = card();
        let history = [h(Role::Assistant, "Hi {{user}}!"), h(Role::User, "Hello")];
        let out = build(&DefaultPrompt {
            card: &card,
            user_name: "Mo",
            persona: "",
            history: &history,
            context_tokens: 8000,
            reply_tokens: 500,
            seed: 1,
        });
        let texts: Vec<&str> = out.iter().map(|m| m.content.as_str()).collect();
        assert_eq!(
            texts,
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
        assert_eq!(out[4].role, Role::Assistant);
        assert_eq!(out[6].role, Role::System);
    }

    #[test]
    fn card_system_prompt_can_include_the_default() {
        let mut card = card();
        card.data.system_prompt = "{{original}} Use present tense.".into();
        let out = build(&DefaultPrompt {
            card: &card,
            user_name: "Mo",
            persona: "",
            history: &[],
            context_tokens: 8000,
            reply_tokens: 500,
            seed: 1,
        });
        assert!(out[0].content.starts_with("Write Aki's next reply"));
        assert!(out[0].content.ends_with("Use present tense."));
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
            build(&DefaultPrompt {
                card: &card,
                user_name: "U",
                persona: "",
                history: &history,
                context_tokens,
                reply_tokens: 100,
                seed: 0,
            })
        };
        // Main prompt (~30 tokens) + 3 messages fit in 800 - 100.
        assert_eq!(prompt(800).len(), 1 + 3);
        // Nothing fits, but the last message is still sent.
        assert_eq!(prompt(10).len(), 1 + 1);
    }
}
