//! Prompt assembly: a preset's enabled blocks, in order, with macros
//! rendered and the chat history fitted to the token budget.
//!
//! The same function builds the prompt that is sent and the one the prompt
//! inspector shows, so the two can't disagree.

use shima_protocol::presets::{
    AssembledPrompt, BlockKind, PartSource, Preset, PromptBlock, PromptPart, TokenBreakdown,
};

use crate::Role;
use crate::card::CharacterCard;
use crate::lorebook::activate::{LoreSource, Placement, ScanInput, activate};
use crate::macros::{MapEnv, RenderMode, render};
use crate::tokens::{self, Tokenizer};
use shima_protocol::chat::{AuthorsNote, NotePlace, join_names};
use uuid::Uuid;

#[derive(Debug, Clone, Copy)]
pub struct HistoryEntry<'a> {
    pub role: Role,
    /// Who wrote it, for presets that put names in the prompt.
    pub name: &'a str,
    pub text: &'a str,
    /// Left out of the prompt, and of what lorebooks scan.
    pub hidden: bool,
}

pub struct PromptInput<'a> {
    pub preset: &'a Preset,
    /// The character replying.
    pub card: &'a CharacterCard,
    /// The names of the chat's characters, in the cast's order, when there
    /// are several (then the group nudge is sent).
    pub group: &'a [&'a str],
    /// For a reply written for several characters at once, their cards
    /// (`card` is the lead's): the character blocks go in once for each,
    /// `{{char}}` elsewhere is all their names, and cards don't replace the
    /// main prompt or post-history instructions. Empty otherwise.
    pub together: &'a [&'a CharacterCard],
    /// `{{user}}`
    pub user_name: &'a str,
    pub persona: &'a str,
    /// Oldest first.
    pub history: &'a [HistoryEntry<'a>],
    /// Summaries of stretches of the history, in order and not
    /// overlapping; sent for messages left out.
    pub summaries: &'a [SummaryText<'a>],
    /// Lorebooks to scan, in priority order (chat, character, global).
    pub lore: &'a [LoreSource<'a>],
    /// The chat's author's note.
    pub note: &'a AuthorsNote,
    /// Which greeting the chat starts with, for `@@is_greeting`.
    pub greeting: Option<usize>,
    /// Seeds `{{random}}`, `{{roll}}` and `{{pick}}`.
    pub seed: u64,
    /// How tokens are counted for the budget.
    pub tokenizer: Tokenizer,
}

/// A message's tokens: its text and what the message adds around it.
fn message_tokens(tokenizer: Tokenizer, text: &str) -> usize {
    tokens::count(tokenizer, text) + tokens::MESSAGE_OVERHEAD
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

/// The macros for a chat's characters: `{{group}}` (all of them) and
/// `{{notchar}}` (all but `{{char}}`). Without a group, the character alone.
pub fn set_group(env: &mut MapEnv, char_name: &str, group: &[&str]) {
    if group.is_empty() {
        env.set("group", char_name);
        env.set("notchar", "");
    } else {
        env.set("group", join_names(group.iter().copied()));
        env.set("notchar", join_names(group.iter().copied().filter(|n| *n != char_name)));
    }
}

/// Split `mes_example` into dialogues at each `<START>` (in any case, as
/// SillyTavern reads it).
pub fn example_dialogues(mes_example: &str) -> Vec<&str> {
    const START: &str = "<start>";
    // ASCII lowercase keeps every byte where it was.
    let lower = mes_example.to_ascii_lowercase();
    let mut blocks = Vec::new();
    let mut from = 0;
    for (at, _) in lower.match_indices(START) {
        blocks.push(&mes_example[from..at]);
        from = at + START.len();
    }
    blocks.push(&mes_example[from..]);
    blocks.into_iter().map(str::trim).filter(|block| !block.is_empty()).collect()
}

/// A part from a block; its tokens are counted once it's placed.
fn part(role: Role, content: String, block: &PromptBlock) -> PromptPart {
    PromptPart {
        role,
        content,
        source: PartSource::Block { id: block.id, name: block.name.clone() },
        tokens: 0,
    }
}

/// Render a template to at most one part (none if it comes out empty).
fn render_part(template: &str, block: &PromptBlock, env: &mut MapEnv) -> Option<PromptPart> {
    let text = render(template, env, RenderMode::Prompt);
    let text = text.trim();
    (!text.is_empty()).then(|| part(block.role, text.to_owned(), block))
}

/// What one (non-history) block renders to for `card`: usually one part,
/// none if its source is empty, one per dialogue for examples.
fn render_block(
    block: &PromptBlock,
    card: &CharacterCard,
    input: &PromptInput<'_>,
    lore: &Lore,
    env: &mut MapEnv,
) -> Vec<PromptPart> {
    let d = &card.data;
    // A card prompt replaces the block, with {{original}} standing for it.
    let overrides = input.together.is_empty();
    let with_card_override = |card_text: &str, env: &mut MapEnv| {
        if block.allow_card_override && overrides && !card_text.trim().is_empty() {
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
        BlockKind::GroupNudge if input.group.len() > 1 => {
            render_part(&block.content, block, env).into_iter().collect()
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

/// A rendered part, and which example dialogue it is (if it is one).
struct Placed {
    part: PromptPart,
    example: Option<usize>,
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
    let texts: Vec<String> = input
        .history
        .iter()
        .filter(|h| !h.hidden)
        .map(|h| render(h.text, &mut scan_env, RenderMode::Scan))
        .collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    // The greeting is the first message, unless that's hidden.
    let greeting = input.greeting.filter(|_| input.history.first().is_some_and(|h| !h.hidden));
    let (activated, warnings) = activate(
        input.lore,
        &ScanInput { history: &texts, greeting, tokenizer: input.tokenizer },
        &input.preset.lore,
    );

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
                            tokens: message_tokens(input.tokenizer, text),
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
    let tokenizer = input.tokenizer;
    let mut lore = scan_lore(input);
    let mut env = macro_env(input.card, input.user_name, input.persona, input.seed);
    set_group(&mut env, input.card.display_name(), input.group);
    if !input.together.is_empty() {
        let names: Vec<&str> = input.together.iter().map(|c| c.display_name()).collect();
        env.set("char", join_names(names.iter().copied()));
        env.set("notchar", join_names(input.group.iter().copied().filter(|n| !names.contains(n))));
    }
    // The blocks a reply for several characters has once for each.
    let per_card = |kind| {
        !input.together.is_empty()
            && matches!(
                kind,
                BlockKind::Description
                    | BlockKind::Personality
                    | BlockKind::Scenario
                    | BlockKind::ExampleDialogue
            )
    };
    let names = preset.reply.names_in_prompt.applies(input.group.len().max(1));

    // Blocks before and after the history, and those injected at a depth.
    // Example dialogues are numbered: they only go in if there's room.
    let mut before: Vec<Placed> = Vec::new();
    let mut after: Vec<Placed> = Vec::new();
    let mut injected: Vec<(Spot, Placed)> = Vec::new();
    let mut has_history = false;
    let mut examples_total = 0;
    // Where the summaries go, once it's known which are sent.
    let mut summary_slot: Option<(&PromptBlock, Slot)> = None;
    let note = |env: &mut MapEnv| {
        let text = render(&input.note.text, env, RenderMode::Prompt);
        let text = text.trim();
        (!text.is_empty()).then(|| Placed {
            part: PromptPart {
                role: input.note.role,
                content: text.to_owned(),
                source: PartSource::AuthorsNote,
                tokens: message_tokens(tokenizer, text),
            },
            example: None,
        })
    };
    // First of all, so the summaries' slot counts it.
    if input.note.place == NotePlace::BeforePrompt {
        before.extend(note(&mut env));
    }
    for block in preset.blocks.iter().filter(|b| b.enabled) {
        if block.kind == BlockKind::ChatHistory {
            has_history = true;
            continue;
        }
        if block.kind == BlockKind::Summary {
            let slot = match block.depth {
                Some(depth) => Slot::Injected(injected.len(), Spot::FromEnd(depth as usize)),
                None if has_history => Slot::After(after.len()),
                None => Slot::Before(before.len()),
            };
            summary_slot.get_or_insert((block, slot));
            continue;
        }
        let rendered = if per_card(block.kind) {
            let mut parts = Vec::new();
            for card in input.together {
                let mut env = macro_env(card, input.user_name, input.persona, input.seed);
                set_group(&mut env, card.display_name(), input.group);
                parts.extend(render_block(block, card, input, &lore, &mut env));
            }
            parts
        } else {
            render_block(block, input.card, input, &lore, &mut env)
        };
        let parts = rendered.into_iter().map(|mut part| {
            part.tokens = message_tokens(tokenizer, &part.content);
            let example = (block.kind == BlockKind::ExampleDialogue).then(|| {
                examples_total += 1;
                examples_total - 1
            });
            Placed { part, example }
        });
        match block.depth {
            Some(depth) => injected.extend(parts.map(|p| (Spot::FromEnd(depth as usize), p))),
            None if has_history => after.extend(parts),
            None => before.extend(parts),
        }
    }
    match input.note.place {
        NotePlace::BeforePrompt => {}
        NotePlace::AfterPrompt => before.extend(note(&mut env)),
        NotePlace::InChat => {
            let spot = Spot::FromEnd(input.note.depth as usize);
            injected.extend(note(&mut env).map(|p| (spot, p)));
        }
    }
    // In-chat lore needs a history to go into.
    if has_history {
        injected.extend(lore.in_chat.drain(..).map(|(spot, part)| (spot, Placed { part, example: None })));
    }

    // Everything else is sent; the history gets the room left, and the
    // summaries of what doesn't fit (see `fit_history`). Then the example
    // dialogues, in order, while they fit (as SillyTavern does by default).
    let all = || before.iter().chain(&after).chain(injected.iter().map(|(_, p)| p));
    let fixed: usize = all().filter(|p| p.example.is_none()).map(|p| p.part.tokens).sum();
    let mut budget = (preset.sampling.context_tokens as usize)
        .saturating_sub(preset.sampling.max_tokens as usize)
        .saturating_sub(fixed);
    let history_room = budget;
    let summary_block = has_history && summary_slot.is_some();
    let fitted = if has_history {
        let message = |index: usize, env: &mut MapEnv| {
            let entry = &input.history[index];
            let mut content = render(entry.text, env, RenderMode::Prompt);
            if names && entry.role != Role::System && !entry.name.trim().is_empty() {
                content = format!("{}: {content}", entry.name.trim());
            }
            let tokens = message_tokens(tokenizer, &content);
            PromptPart { role: entry.role, content, source: PartSource::History { index }, tokens }
        };
        let summarize = |text: &str, env: &mut MapEnv| {
            let (block, _) = summary_slot.as_ref()?;
            env.set("summary", text);
            let part = render_part(&block.content, block, env);
            env.set("summary", "");
            part.map(|mut part| {
                part.tokens = message_tokens(tokenizer, &part.content);
                part
            })
        };
        let summaries = if summary_block { input.summaries } else { &[] };
        let hidden: Vec<bool> = input.history.iter().map(|h| h.hidden).collect();
        fit_history(&hidden, summaries, budget, &mut env, message, summarize)
    } else {
        Fitted::default()
    };
    budget = budget.saturating_sub(fitted.tokens);
    let history = fitted.history;
    if let (Some(part), Some((_, slot))) = (fitted.summary, summary_slot) {
        let placed = Placed { part, example: None };
        match slot {
            Slot::Before(at) => before.insert(at, placed),
            Slot::After(at) => after.insert(at, placed),
            Slot::Injected(at, spot) => injected.insert(at, (spot, placed)),
        }
    }
    let all = || before.iter().chain(&after).chain(injected.iter().map(|(_, p)| p));
    let mut example_tokens = vec![0; examples_total];
    for p in all() {
        if let Some(n) = p.example {
            example_tokens[n] = p.part.tokens;
        }
    }
    let mut examples_used = 0;
    for tokens in example_tokens {
        if tokens > budget {
            break;
        }
        budget -= tokens;
        examples_used += 1;
    }
    let fits = |p: &Placed| p.example.is_none_or(|n| n < examples_used);
    let before: Vec<PromptPart> = before.into_iter().filter(fits).map(|p| p.part).collect();
    let after: Vec<PromptPart> = after.into_iter().filter(fits).map(|p| p.part).collect();
    let injected: Vec<(Spot, PromptPart)> =
        injected.into_iter().filter(|(_, p)| fits(p)).map(|(spot, p)| (spot, p.part)).collect();
    let history_used = history.len();

    // Depth n goes before the last n messages (deeper than the history: first).
    // Injections at the same spot keep their order: preset blocks, the
    // author's note, then lore.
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
    let breakdown = breakdown(preset, &parts);
    AssembledPrompt {
        tokens: parts.iter().map(|p| p.tokens).sum(),
        parts,
        history_used,
        history_total: input.history.iter().filter(|h| !h.hidden).count(),
        examples_used,
        examples_total,
        tokenizer,
        context_tokens: preset.sampling.context_tokens,
        max_tokens: preset.sampling.max_tokens,
        lore: lore.hits,
        lore_warnings: lore.warnings,
        summaries_sent: fitted.summaries_sent,
        uncovered_dropped: fitted.uncovered_dropped,
        headroom: fitted.headroom,
        auto_summaries: preset.summaries.auto,
        summary_fix: None,
        summary_block,
        breakdown,
        history_room,
        squash_system: preset.reply.squash_system,
    }
}

/// Where the summaries go: at this index of the parts before or after the
/// history, or of those injected into it.
#[derive(Debug, Clone, Copy)]
enum Slot {
    Before(usize),
    After(usize),
    Injected(usize, Spot),
}

/// A summary of a stretch of the history (by index).
#[derive(Debug, Clone, Copy)]
pub struct SummaryText<'a> {
    pub id: Uuid,
    pub from: usize,
    /// Past the last message it covers.
    pub to: usize,
    pub text: &'a str,
}

/// The history as it's sent.
#[derive(Default)]
struct Fitted {
    /// The messages sent word for word, oldest first.
    history: Vec<PromptPart>,
    /// The summaries standing in for earlier ones.
    summary: Option<PromptPart>,
    /// Of both.
    tokens: usize,
    summaries_sent: Vec<Uuid>,
    uncovered_dropped: usize,
    /// See `AssembledPrompt::headroom`.
    headroom: usize,
}

/// Fit `n` messages to `budget`: those from a cut point on are sent word
/// for word, and those before it only through the summaries that cover
/// them. As many messages as fit are sent, then the cut moves on until the
/// summaries of what's left out fit too. The cut never splits a summary's
/// stretch, and the newest message is always sent. Hidden messages are
/// never sent, and don't count as left out.
fn fit_history(
    hidden: &[bool],
    summaries: &[SummaryText<'_>],
    budget: usize,
    env: &mut MapEnv,
    mut message: impl FnMut(usize, &mut MapEnv) -> PromptPart,
    mut summarize: impl FnMut(&str, &mut MapEnv) -> Option<PromptPart>,
) -> Fitted {
    let n = hidden.len();
    let Some(newest) = (0..n).rev().find(|&i| !hidden[i]) else {
        return Fitted::default();
    };
    // How many of these messages aren't hidden.
    let shown = |from: usize, to: usize| hidden[from..to].iter().filter(|h| !**h).count();
    let spans: Vec<&SummaryText<'_>> = summaries.iter().filter(|s| s.from < s.to && s.to <= n).collect();
    // Messages as they're sent, rendered newest first as they're needed.
    let mut sent: Vec<Option<PromptPart>> = vec![None; n];
    let mut kept = 0;
    let mut cut = n;
    while cut > 0 {
        if hidden[cut - 1] {
            cut -= 1;
            continue;
        }
        let part = message(cut - 1, env);
        if kept + part.tokens > budget && cut <= newest {
            break;
        }
        kept += part.tokens;
        sent[cut - 1] = Some(part);
        cut -= 1;
    }
    // Room left once the messages no summary covers and all the summaries
    // are sent: past it, messages no summary covers are left out.
    let summarized = spans.last().map_or(0, |s| s.to);
    let headroom = if cut > summarized {
        0
    } else {
        let unsummarized: usize = sent[summarized..].iter().flatten().map(|p| p.tokens).sum();
        let texts: Vec<&str> = spans.iter().map(|s| s.text).collect();
        let summaries = if texts.is_empty() { None } else { summarize(&texts.join("\n\n"), env) };
        budget.saturating_sub(unsummarized + summaries.map_or(0, |p| p.tokens))
    };
    if spans.is_empty() || cut == 0 {
        return Fitted {
            history: sent.into_iter().flatten().collect(),
            summary: None,
            tokens: kept,
            summaries_sent: Vec::new(),
            uncovered_dropped: shown(0, cut),
            headroom,
        };
    }
    // Moving the cut on leaves out the messages it passes.
    let move_to = |to: usize, cut: &mut usize, kept: &mut usize, sent: &mut Vec<Option<PromptPart>>| {
        let to = to.min(newest).max(*cut);
        for part in sent[*cut..to].iter_mut().filter_map(Option::take) {
            *kept -= part.tokens;
        }
        *cut = to;
    };
    // The oldest summaries left out, when even the newest message and the
    // rest don't fit.
    let mut skip = 0;
    loop {
        if let Some(s) = spans.iter().find(|s| s.from < cut && cut < s.to) {
            move_to(s.to, &mut cut, &mut kept, &mut sent);
        }
        let used: Vec<&SummaryText<'_>> = spans.iter().skip(skip).filter(|s| s.to <= cut).copied().collect();
        let joined = used.iter().map(|s| s.text).collect::<Vec<_>>().join("\n\n");
        let summary = (!used.is_empty()).then(|| summarize(&joined, env)).flatten();
        let tokens = kept + summary.as_ref().map_or(0, |p| p.tokens);
        if tokens <= budget || (cut >= newest && used.is_empty()) {
            let covered: usize = used.iter().map(|s| shown(s.from, s.to)).sum();
            return Fitted {
                history: sent.into_iter().flatten().collect(),
                summary,
                tokens,
                summaries_sent: used.iter().map(|s| s.id).collect(),
                uncovered_dropped: shown(0, cut) - covered,
                headroom,
            };
        }
        if cut < newest {
            move_to(cut + 1, &mut cut, &mut kept, &mut sent);
        } else {
            skip += 1;
        }
    }
}

/// A prompt's tokens by what they are.
fn breakdown(preset: &Preset, parts: &[PromptPart]) -> TokenBreakdown {
    let kind = |id| preset.blocks.iter().find(|b| b.id == id).map(|b| b.kind);
    let mut t = TokenBreakdown::default();
    for p in parts {
        let total = match &p.source {
            PartSource::History { .. } => &mut t.messages,
            PartSource::Lore { .. } => &mut t.lore,
            PartSource::AuthorsNote => &mut t.prompt,
            PartSource::Block { id, .. } => match kind(*id) {
                Some(BlockKind::LoreBefore | BlockKind::LoreAfter) => &mut t.lore,
                Some(BlockKind::Summary) => &mut t.summaries,
                _ => &mut t.prompt,
            },
        };
        *total += p.tokens;
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card::CardData;
    use shima_protocol::presets::NamesInPrompt;
    use std::ops::Range;
    use uuid::Uuid;

    static NO_NOTE: AuthorsNote =
        AuthorsNote { text: String::new(), place: NotePlace::InChat, depth: 4, role: Role::System };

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
        let name = if role == Role::User { "Ann" } else { "Bob" };
        HistoryEntry { role, name, text, hidden: false }
    }

    fn input<'a>(
        preset: &'a Preset,
        card: &'a CharacterCard,
        history: &'a [HistoryEntry<'a>],
    ) -> PromptInput<'a> {
        PromptInput {
            preset,
            card,
            group: &[],
            together: &[],
            user_name: "Mo",
            persona: "",
            history,
            summaries: &[],
            lore: &[],
            note: &NO_NOTE,
            greeting: None,
            seed: 1,
            tokenizer: Tokenizer::Estimate,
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
    fn the_authors_note_goes_where_its_set_to() {
        let (card, preset) = (card(), Preset::default_named("Default"));
        let history = [h(Role::Assistant, "One"), h(Role::User, "Two"), h(Role::Assistant, "Three")];
        let with = |text: &str, place, depth, summaries: &[SummaryText<'_>]| {
            let note = AuthorsNote { text: text.into(), place, depth, role: Role::User };
            assemble(&PromptInput { note: &note, summaries, ..input(&preset, &card, &history) })
        };
        let plain = assemble(&input(&preset, &card, &history));
        let first = plain.parts.iter().position(|p| p.content == "One").unwrap();
        let cases = [
            (NotePlace::BeforePrompt, 4, 0),
            (NotePlace::AfterPrompt, 4, first),
            (NotePlace::InChat, 0, first + 3),
            (NotePlace::InChat, 1, first + 2),
            (NotePlace::InChat, 99, first),
        ];
        for (place, depth, at) in cases {
            let out = with(" {{char}} is tired. ", place, depth, &[]);
            let part = &out.parts[at];
            assert_eq!(
                (part.content.as_str(), part.role),
                ("Aki is tired.", Role::User),
                "{place:?} {depth}"
            );
            assert_eq!(part.source, PartSource::AuthorsNote);
            assert_eq!(out.parts.len(), plain.parts.len() + 1);
            assert_eq!(out.tokens, plain.tokens + part.tokens);
            assert_eq!(out.breakdown.prompt, plain.breakdown.prompt + part.tokens);
        }
        assert_eq!(with(" \n", NotePlace::BeforePrompt, 0, &[]).parts, plain.parts, "a blank one isn't sent");
    }

    #[test]
    fn the_authors_note_leaves_the_summaries_in_their_place() {
        let (card, mut preset) = (card(), Preset::default_named("Default"));
        let long = "word ".repeat(400);
        let history = [h(Role::Assistant, &long), h(Role::User, "Two")];
        preset.sampling.max_tokens = 100;
        preset.sampling.context_tokens = 400;
        let summaries = [SummaryText { id: Uuid::from_u128(1), from: 0, to: 1, text: "Before." }];
        let order = |place| {
            let note = AuthorsNote { text: "NOTE".into(), place, ..NO_NOTE.clone() };
            let out = assemble(&PromptInput {
                note: &note,
                summaries: &summaries,
                ..input(&preset, &card, &history)
            });
            let at = |needle: &str| out.parts.iter().position(|p| p.content.contains(needle)).unwrap();
            (at("NOTE"), at("Write Aki's"), at("Before."), at("Two"))
        };
        let (note, main, summary, two) = order(NotePlace::BeforePrompt);
        assert!(
            note == 0 && main == 1 && main < summary && summary + 1 == two,
            "{note} {main} {summary} {two}"
        );
        let (note, main, summary, two) = order(NotePlace::AfterPrompt);
        assert!(main == 0 && summary < note && note + 1 == two, "{note} {main} {summary} {two}");
    }

    #[test]
    fn names_start_messages_when_asked() {
        let (card, mut preset) = (card(), Preset::default_named("Default"));
        preset.reply.names_in_prompt = NamesInPrompt::Always;
        let history = [h(Role::Assistant, "Hi"), h(Role::User, "Hello"), h(Role::System, "Night falls.")];
        let out = assemble(&input(&preset, &card, &history));
        let chat: Vec<&str> = out
            .parts
            .iter()
            .filter(|p| matches!(p.source, PartSource::History { .. }))
            .map(|p| p.content.as_str())
            .collect();
        assert_eq!(chat, ["Bob: Hi", "Ann: Hello", "Night falls."]);
    }

    #[test]
    fn a_group_has_names_its_macros_and_the_nudge() {
        let (card, mut preset) = (card(), Preset::default_named("Default"));
        preset.blocks.push(PromptBlock {
            content: "{{char}} with {{notchar}}, in {{group}}.".into(),
            ..PromptBlock::new(BlockKind::Custom)
        });
        let history = [h(Role::Assistant, "Hi"), h(Role::User, "Hello")];
        let alone = assemble(&input(&preset, &card, &history));
        assert!(!texts(&alone).iter().any(|t| t.contains("only as")), "no nudge without a group");
        assert_eq!(texts(&alone).last(), Some(&"Aki with , in Aki."));
        assert!(texts(&alone).contains(&"Hi"));

        let group = ["Ren", "Aki", "Mio"];
        let out = assemble(&PromptInput { group: &group, ..input(&preset, &card, &history) });
        assert!(texts(&out).contains(&"Hi"), "no names unless asked");
        preset.reply.names_in_prompt = NamesInPrompt::Groups;
        let alone = assemble(&input(&preset, &card, &history));
        let t = texts(&alone);
        assert!(t.contains(&"Hi"), "nor alone when asked for groups ({t:?})");
        let out = assemble(&PromptInput { group: &group, ..input(&preset, &card, &history) });
        let t = texts(&out);
        assert!(t.contains(&"Bob: Hi") && t.contains(&"Ann: Hello"), "names start messages ({t:?})");
        let nudge = t.iter().position(|t| *t == "[Write the next reply only as Aki.]").expect("the nudge");
        assert_eq!(nudge, t.len() - 2, "after the post-history instructions ({t:?})");
        assert_eq!(t.last(), Some(&"Aki with Ren and Mio, in Ren, Aki and Mio."));
    }

    #[test]
    fn a_reply_for_several_has_each_card() {
        let (aki, preset) = (card(), Preset::default_named("Default"));
        let mut ren = card();
        ren.data.name = "Ren".into();
        ren.data.description = "{{char}} is a wolf.".into();
        ren.data.scenario = String::new();
        ren.data.mes_example = String::new();
        let history = [h(Role::User, "Hello")];
        let out = assemble(&PromptInput {
            group: &["Aki", "Ren", "Mio"],
            together: &[&aki, &ren],
            ..input(&preset, &aki, &history)
        });
        assert_eq!(
            texts(&out),
            [
                "Write Aki and Ren's next reply in a fictional chat between Aki and Ren and Mo. Stay in \
                 character, and write one reply only.",
                "Aki's description:\nAki is a fox.",
                "Ren's description:\nRen is a wolf.",
                "Scenario:\nMo meets Aki.",
                "Example dialogue:\nMo: hi\nAki: hello",
                "Hello",
                // No card's post-history instructions: each is for one character.
                "[Write the next reply only as Aki and Ren.]",
            ]
        );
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
    fn card_post_history_keeps_the_presets_with_original() {
        let card = card();
        let mut preset = Preset::default_named("p");
        let block = preset.blocks.iter_mut().find(|b| b.kind == BlockKind::PostHistory).unwrap();
        block.content = "Stay in {{char}}'s voice.".into();
        let out = assemble(&input(&preset, &card, &[]));
        assert_eq!(texts(&out).last(), Some(&"Be brief. Stay in Aki's voice."));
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
    fn hidden_messages_are_left_out_and_not_counted_as_left_out() {
        fn hide(e: HistoryEntry<'_>) -> HistoryEntry<'_> {
            HistoryEntry { hidden: true, ..e }
        }
        let card = CharacterCard {
            data: CardData { name: "A".into(), ..Default::default() },
            extra: serde_json::Map::default(),
        };
        let mut preset = Preset::default_named("p");
        preset.blocks.retain(|b| b.kind == BlockKind::ChatHistory);
        let history =
            [h(Role::User, "a"), hide(h(Role::Assistant, "b")), h(Role::User, "c"), hide(h(Role::User, "d"))];
        let out = assemble(&input(&preset, &card, &history));
        assert_eq!(texts(&out), ["a", "c"], "the newest shown message is the newest sent");
        assert_eq!((out.history_used, out.uncovered_dropped), (2, 0));

        // With room for one, only "a" is left out: the hidden one doesn't count.
        let long = "x".repeat(700);
        let history = [h(Role::User, &long), hide(h(Role::User, &long)), h(Role::User, &long)];
        preset.sampling.context_tokens = 400;
        preset.sampling.max_tokens = 100;
        let out = assemble(&input(&preset, &card, &history));
        assert_eq!((out.history_used, out.uncovered_dropped), (1, 1));
        let all_hidden = [hide(h(Role::User, "a"))];
        assert_eq!(assemble(&input(&preset, &card, &all_hidden)).history_used, 0);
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

    /// Ten messages of `t` tokens each, and a preset of the summaries and
    /// the history alone, with room for `room` tokens of them.
    fn summarized(
        room: impl Fn(usize) -> usize,
        summaries: &[(Range<usize>, &str)],
        block: bool,
    ) -> AssembledPrompt {
        let summaries: Vec<SummaryText<'_>> = summaries
            .iter()
            .map(|(r, text)| SummaryText {
                id: Uuid::from_u128(r.start as u128),
                from: r.start,
                to: r.end,
                text,
            })
            .collect();
        let card = card();
        let long = "x".repeat(350);
        let t = message_tokens(Tokenizer::Estimate, &long);
        let history: Vec<_> = (0..10).map(|_| h(Role::User, &long)).collect();
        let mut preset = Preset::default_named("p");
        preset.blocks.retain(|b| b.kind == BlockKind::ChatHistory || (block && b.kind == BlockKind::Summary));
        preset.sampling.max_tokens = 100;
        preset.sampling.context_tokens = 100 + u32::try_from(room(t)).unwrap();
        assemble(&PromptInput { summaries: &summaries, ..input(&preset, &card, &history) })
    }

    fn used(p: &AssembledPrompt) -> usize {
        p.summaries_sent.len()
    }

    fn sent(p: &AssembledPrompt) -> Vec<usize> {
        p.parts
            .iter()
            .filter_map(|p| match p.source {
                PartSource::History { index } => Some(index),
                _ => None,
            })
            .collect()
    }

    fn summary_text(p: &AssembledPrompt) -> Option<&str> {
        p.parts.iter().find(|p| p.content.starts_with("[Story summary")).map(|p| p.content.as_str())
    }

    #[test]
    fn summaries_stand_in_for_whole_stretches_left_out() {
        let both: &[(Range<usize>, &str)] = &[(0..4, "They met."), (4..7, "They fought.")];
        // Everything fits: no summaries.
        let all = summarized(|t| 10 * t + 100, both, true);
        // Room for the summaries and the three messages after them, and 100 more.
        let summaries = message_tokens(Tokenizer::Estimate, "[Story summary:\nThey met.\n\nThey fought.]");
        assert_eq!(all.headroom, 7 * message_tokens(Tokenizer::Estimate, &"x".repeat(350)) + 100 - summaries);
        assert_eq!((sent(&all), used(&all), all.uncovered_dropped), ((0..10).collect(), 0, 0));
        assert!(all.summary_block);

        // Five would fit, but the cut doesn't split 4..7: its summary is
        // sent instead, and the one before.
        let out = summarized(|t| 5 * t + 20, both, true);
        assert_eq!(sent(&out), [7, 8, 9]);
        assert_eq!(summary_text(&out), Some("[Story summary:\nThey met.\n\nThey fought.]"));
        assert_eq!((used(&out), out.uncovered_dropped), (2, 0));
        assert_eq!(out.summaries_sent, [Uuid::from_u128(0), Uuid::from_u128(4)], "which, oldest first");
        // The summaries go right before the history.
        assert!(out.parts[0].content.starts_with("[Story summary"));
        let b = out.breakdown;
        assert_eq!((b.prompt, b.lore, b.summaries + b.messages), (0, 0, out.tokens));
        assert_eq!(b.messages, out.parts[1..].iter().map(|p| p.tokens).sum::<usize>());

        // A stretch no summary covers is left out, and counted.
        let later: &[(Range<usize>, &str)] = &[(4..7, "They fought.")];
        let out = summarized(|t| 5 * t + 20, later, true);
        assert_eq!((sent(&out), used(&out), out.uncovered_dropped), (vec![7, 8, 9], 1, 4));

        // Without the block, none are sent.
        let out = summarized(|t| 5 * t + 20, both, false);
        assert_eq!((sent(&out), used(&out), out.uncovered_dropped), ((5..10).collect(), 0, 5));
        assert!(!out.summary_block && summary_text(&out).is_none());
    }

    #[test]
    fn the_cut_moves_on_until_the_summaries_fit() {
        let both: &[(Range<usize>, &str)] = &[(0..4, "They met."), (4..7, "They fought.")];
        // Room for 4: 6..10 would fit alone, but with the summaries the cut
        // moves on to 7.
        let out = summarized(|t| 4 * t, both, true);
        assert_eq!((sent(&out), used(&out)), (vec![7, 8, 9], 2));
        // Room for less than the newest: it's still sent, the summaries aren't.
        let out = summarized(|t| t / 2, both, true);
        assert_eq!((sent(&out), used(&out), out.uncovered_dropped), (vec![9], 0, 9));
        assert_eq!(out.headroom, 0);
        // Room for the newest and one summary: the newer one.
        let one = message_tokens(Tokenizer::Estimate, "[Story summary:\nThey fought.]");
        let out = summarized(|t| t + one, both, true);
        assert_eq!(sent(&out), [9]);
        assert_eq!(summary_text(&out), Some("[Story summary:\nThey fought.]"));
        assert_eq!(out.uncovered_dropped, 9 - 3);
        // A summary reaching past the history is ignored.
        let past: &[(Range<usize>, &str)] = &[(8..11, "Later.")];
        let out = summarized(|t| 4 * t, past, true);
        assert_eq!((sent(&out).len(), used(&out)), (4, 0));
    }

    #[test]
    fn example_dialogues_start_at_start_in_any_case() {
        assert_eq!(example_dialogues("<START>\nA: hi\n<start>\nA: bye\n<Start>"), ["A: hi", "A: bye"]);
        assert_eq!(example_dialogues("A: no start"), ["A: no start"]);
        assert_eq!(example_dialogues("İ <START> é"), ["İ", "é"]);
        assert!(example_dialogues("<START>\n").is_empty());
    }

    #[test]
    fn example_dialogues_make_room_for_the_history() {
        let card = CharacterCard {
            data: CardData {
                name: "A".into(),
                mes_example:
                    "<START>\n{{user}}: hi\n{{char}}: hello\n<START>\n{{user}}: bye\n{{char}}: later".into(),
                ..Default::default()
            },
            extra: serde_json::Map::default(),
        };
        let history: Vec<_> = (0..5).map(|_| h(Role::User, "Some message in the chat.")).collect();
        let prompt = |context_tokens: usize| {
            let mut preset = Preset::default_named("p");
            preset.sampling.context_tokens = u32::try_from(context_tokens).unwrap();
            preset.sampling.max_tokens = 100;
            assemble(&input(&preset, &card, &history))
        };
        let all = prompt(100_000);
        assert_eq!((all.examples_used, all.examples_total, all.history_used), (2, 2, 5));
        let tokens_of = |needle: &str| all.parts.iter().find(|p| p.content.contains(needle)).unwrap().tokens;
        let (first, second, message) =
            (tokens_of("hello"), tokens_of("later"), all.parts.last().unwrap().tokens);
        // Too small for the second example: it goes, the history stays.
        let out = prompt(all.tokens + 100 - second);
        assert_eq!((out.examples_used, out.history_used), (1, 5));
        assert!(!texts(&out).iter().any(|t| t.contains("later")));
        // Then the first: examples go before any message does.
        let out = prompt(all.tokens + 100 - second - first);
        assert_eq!((out.examples_used, out.history_used), (0, 5));
        let out = prompt(all.tokens + 100 - second - first - message);
        assert_eq!((out.examples_used, out.history_used), (0, 4));
        assert!(out.tokens <= out.context_tokens as usize - 100);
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
