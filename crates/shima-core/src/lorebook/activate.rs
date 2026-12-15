//! Lorebook activation: which entries apply to the next reply.
//!
//! An entry activates when one of its keys appears in the recent chat (its
//! scan window), subject to its options and decorators:
//!
//! - `constant` / `@@activate` always activate; `@@dont_activate` never does.
//! - Selective entries also need a secondary key; `@@exclude_keys` vetoes.
//! - `@@activate_only_after N` / `@@activate_only_every N` gate on the number
//!   of chat messages; `@@is_greeting N` on the greeting in use.
//! - `@@keep_activate_after_match` scans the whole chat (once mentioned,
//!   stays on); `@@dont_activate_after_match` only activates while the key
//!   hasn't appeared earlier than the scan window (on first mention only).
//!   Both are worked out from the chat itself, so regenerating or opening
//!   the chat elsewhere gives the same result.
//! - With recursion, activated entries' text is scanned too, a few times.
//!
//! Then the token budget is applied: `@@ignore_on_max_context` entries go
//! first, then the lowest priorities. Survivors are ordered by insertion order.

use std::collections::HashMap;

use fancy_regex::Regex;
use shima_protocol::Role;
use shima_protocol::presets::{LoreHit, LoreSettings};

use super::{DecoratorKind, Lorebook, LorebookEntry};
use crate::tokens::{self, Tokenizer};

/// A lorebook to scan, with a name for reports.
#[derive(Debug, Clone, Copy)]
pub struct LoreSource<'a> {
    pub name: &'a str,
    pub book: &'a Lorebook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    BeforeChar,
    AfterChar,
    /// Inside the chat: `depth` messages from the end, or from the start.
    InChat {
        depth: u32,
        from_start: bool,
        role: Role,
    },
}

#[derive(Debug, Clone)]
pub struct Activated {
    /// The entry's text, without decorators (macros not yet rendered).
    pub text: String,
    pub placement: Placement,
    pub insertion_order: i64,
    pub hit: LoreHit,
}

/// The chat being scanned.
pub struct ScanInput<'a> {
    /// Message texts, oldest first.
    pub history: &'a [&'a str],
    /// Which greeting (swipe of the first message) is in use, if the chat
    /// starts with one.
    pub greeting: Option<usize>,
    /// How entries' tokens are counted, for the budget.
    pub tokenizer: Tokenizer,
}

/// An entry's options, with decorators applied.
#[allow(clippy::struct_excessive_bools)] // independent per-entry flags
struct Prepared<'a> {
    source: usize,
    entry: &'a LorebookEntry,
    label: String,
    text: &'a str,
    keys: Vec<String>,
    secondary: Vec<String>,
    exclude: Vec<String>,
    always: bool,
    never: bool,
    case_sensitive: bool,
    regex: bool,
    scan_depth: Option<usize>,
    only_after: Option<u32>,
    only_every: Option<u32>,
    greeting: Option<u32>,
    keep_after_match: bool,
    dont_after_match: bool,
    ignore_on_max_context: bool,
    placement: Placement,
    priority: i64,
}

fn label_of(entry: &LorebookEntry, index: usize) -> String {
    let named = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    named(&entry.name)
        .or_else(|| named(&entry.comment))
        .or_else(|| entry.keys.first().cloned())
        .unwrap_or_else(|| format!("entry {}", index + 1))
}

fn placement_of(position: Option<&str>) -> Placement {
    match position.map(|p| p.trim().to_ascii_lowercase()) {
        Some(p) if p.starts_with("after") || p == "personality" || p == "scenario" => Placement::AfterChar,
        _ => Placement::BeforeChar,
    }
}

fn prepare(source: usize, index: usize, entry: &LorebookEntry) -> Prepared<'_> {
    let parsed = entry.parsed_content();
    let mut p = Prepared {
        source,
        entry,
        label: label_of(entry, index),
        text: parsed.text,
        keys: entry.keys.iter().filter(|k| !k.trim().is_empty()).cloned().collect(),
        secondary: if entry.selective.unwrap_or(false) {
            entry.secondary_keys.iter().flatten().filter(|k| !k.trim().is_empty()).cloned().collect()
        } else {
            Vec::new()
        },
        exclude: Vec::new(),
        always: entry.constant.unwrap_or(false),
        never: false,
        case_sensitive: entry.case_sensitive.unwrap_or(false),
        regex: entry.use_regex,
        scan_depth: None,
        only_after: None,
        only_every: None,
        greeting: None,
        keep_after_match: false,
        dont_after_match: false,
        ignore_on_max_context: false,
        placement: placement_of(entry.position.as_deref()),
        priority: entry.priority.unwrap_or(0),
    };
    let mut role = Role::System;
    let mut depth = None;
    for kind in parsed.kinds() {
        match kind {
            DecoratorKind::Activate => p.always = true,
            DecoratorKind::DontActivate => p.never = true,
            DecoratorKind::ActivateOnlyAfter(n) => p.only_after = Some(n),
            DecoratorKind::ActivateOnlyEvery(n) => p.only_every = Some(n),
            DecoratorKind::KeepActivateAfterMatch => p.keep_after_match = true,
            DecoratorKind::DontActivateAfterMatch => p.dont_after_match = true,
            DecoratorKind::Depth(n) | DecoratorKind::InstructDepth(n) => depth = Some((n, false)),
            DecoratorKind::ReverseDepth(n) | DecoratorKind::ReverseInstructDepth(n) => {
                depth = Some((n, true));
            }
            DecoratorKind::Role(r) => role = r,
            DecoratorKind::ScanDepth(n) | DecoratorKind::InstructScanDepth(n) => {
                p.scan_depth = Some(n as usize);
            }
            DecoratorKind::IsGreeting(n) => p.greeting = Some(n),
            DecoratorKind::Position(pos) => p.placement = placement_of(Some(&pos)),
            DecoratorKind::IgnoreOnMaxContext => p.ignore_on_max_context = true,
            DecoratorKind::AdditionalKeys(keys) => p.keys.extend(keys),
            DecoratorKind::ExcludeKeys(keys) => p.exclude.extend(keys),
            DecoratorKind::IsUserIcon(_) | DecoratorKind::DisableUiPrompt(_) => {}
        }
    }
    if let Some((depth, from_start)) = depth {
        p.placement = Placement::InChat { depth, from_start, role };
    }
    p
}

/// A key written `/pattern/flags`, as JavaScript would.
fn js_regex(key: &str) -> Option<(&str, &str)> {
    let rest = key.strip_prefix('/')?;
    let end = rest.rfind('/')?;
    let (pattern, flags) = (&rest[..end], &rest[end + 1..]);
    (!pattern.is_empty() && flags.chars().all(|c| "gimsuyd".contains(c))).then_some((pattern, flags))
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Plain keys match whole words (by ASCII word characters, like JavaScript's
/// `\b`, so they also work in scripts without spaces).
fn plain_match(key: &str, text: &str, case_sensitive: bool) -> bool {
    let (key, text) = if case_sensitive {
        (key.to_owned(), text.to_owned())
    } else {
        (key.to_lowercase(), text.to_lowercase())
    };
    let key = key.trim();
    if key.is_empty() {
        return false;
    }
    let needs_start = key.starts_with(is_word_char);
    let needs_end = key.ends_with(is_word_char);
    let mut from = 0;
    while let Some(i) = text[from..].find(key) {
        let start = from + i;
        let end = start + key.len();
        let ok_start = !needs_start || !text[..start].ends_with(is_word_char);
        let ok_end = !needs_end || !text[end..].starts_with(is_word_char);
        if ok_start && ok_end {
            return true;
        }
        from = start + text[start..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// Compiles regex keys once per scan. Bad patterns never match, and are reported.
#[derive(Default)]
struct Matcher {
    cache: HashMap<(String, bool), Option<Regex>>,
    errors: Vec<String>,
}

/// How a key is matched.
enum KeyMatch<'a> {
    /// Plain text.
    Text,
    /// A regex key.
    Regex(&'a Regex),
    /// A regex key that doesn't compile: it never matches.
    Invalid,
}

impl Matcher {
    fn regex(&mut self, key: &str, forced: bool, case_sensitive: bool) -> KeyMatch<'_> {
        let (pattern, flags) = match js_regex(key.trim()) {
            Some((pattern, flags)) => (pattern.to_owned(), flags.to_owned()),
            None if forced => (key.to_owned(), String::new()),
            None => return KeyMatch::Text,
        };
        let entry = self.cache.entry((key.to_owned(), case_sensitive)).or_insert_with(|| {
            // `/x/flags` keys bring their own flags; bare regex keys follow
            // the entry's case sensitivity.
            let mut inline: String = flags.chars().filter(|c| "ims".contains(*c)).collect();
            if js_regex(key.trim()).is_none() && !case_sensitive {
                inline.push('i');
            }
            let full = if inline.is_empty() { pattern.clone() } else { format!("(?{inline}){pattern}") };
            match Regex::new(&full) {
                Ok(r) => Some(r),
                Err(e) => {
                    self.errors.push(format!("bad regex key {key:?}: {e}"));
                    None
                }
            }
        });
        entry.as_ref().map_or(KeyMatch::Invalid, KeyMatch::Regex)
    }

    /// The first key that matches `text`.
    fn first_match<'k>(&mut self, keys: &'k [String], text: &str, p: &Prepared<'_>) -> Option<&'k str> {
        keys.iter()
            .find(|key| match self.regex(key, p.regex, p.case_sensitive) {
                KeyMatch::Regex(re) => re.is_match(text).unwrap_or(false),
                KeyMatch::Invalid => false,
                KeyMatch::Text => plain_match(key, text, p.case_sensitive),
            })
            .map(String::as_str)
    }
}

/// Scan the chat and return every activated entry: those over budget are
/// included with `hit.included == false`, for the report.
pub fn activate(
    sources: &[LoreSource<'_>],
    input: &ScanInput<'_>,
    settings: &LoreSettings,
) -> (Vec<Activated>, Vec<String>) {
    let prepared: Vec<Prepared<'_>> = sources
        .iter()
        .enumerate()
        .flat_map(|(s, src)| {
            src.book.entries.iter().enumerate().filter(|(_, e)| e.enabled).map(move |(i, e)| prepare(s, i, e))
        })
        .collect();
    let message_count = u32::try_from(input.history.len()).unwrap_or(u32::MAX);
    let window = |depth: usize| input.history[input.history.len().saturating_sub(depth)..].join("\n");
    let book_depth = |s: usize| {
        sources[s]
            .book
            .scan_depth
            .filter(|d| *d >= 0)
            .map_or(settings.scan_depth as usize, |d| d.try_into().unwrap_or(usize::MAX))
    };
    let book_recursive = |s: usize| sources[s].book.recursive_scanning.unwrap_or(settings.recursive);
    let whole_chat = window(usize::MAX);

    let mut matcher = Matcher::default();
    let mut active: Vec<Option<String>> = vec![None; prepared.len()];
    let mut buffer = String::new();
    for pass in 0..=settings.max_recursion as usize {
        let mut found = Vec::new();
        for (i, p) in prepared.iter().enumerate() {
            if active[i].is_some() || p.never {
                continue;
            }
            if p.only_after.is_some_and(|n| message_count < n)
                || p.only_every.is_some_and(|n| n > 0 && !message_count.is_multiple_of(n))
                || p.greeting.is_some_and(|n| input.greeting != Some(n as usize))
            {
                continue;
            }
            if p.always {
                if pass == 0 {
                    found.push((i, "always on".to_owned()));
                }
                continue;
            }
            if p.keys.is_empty() || (pass > 0 && !book_recursive(p.source)) {
                continue;
            }
            let depth = p.scan_depth.unwrap_or_else(|| book_depth(p.source));
            let base = if p.keep_after_match { whole_chat.clone() } else { window(depth) };
            let text = if pass > 0 { format!("{base}\n{buffer}") } else { base };
            let Some(key) = matcher.first_match(&p.keys, &text, p) else { continue };
            let key = key.to_owned();
            if !p.secondary.is_empty() && matcher.first_match(&p.secondary, &text, p).is_none() {
                continue;
            }
            if !p.exclude.is_empty() && matcher.first_match(&p.exclude, &text, p).is_some() {
                continue;
            }
            if p.dont_after_match {
                let earlier = &input.history[..input.history.len().saturating_sub(depth)];
                if matcher.first_match(&p.keys, &earlier.join("\n"), p).is_some() {
                    continue;
                }
            }
            let via = if pass > 0 { " (via another entry)" } else { "" };
            found.push((i, format!("key {key:?}{via}")));
        }
        if found.is_empty() {
            break;
        }
        for (i, reason) in found {
            buffer.push('\n');
            buffer.push_str(prepared[i].text);
            active[i] = Some(reason);
        }
    }

    // The budget: drop "ignore on max context" entries first, then low priority.
    let mut chosen: Vec<(usize, String, usize)> = active
        .into_iter()
        .enumerate()
        .filter_map(|(i, reason)| {
            reason.map(|r| (i, r, tokens::count(input.tokenizer, prepared[i].text.trim())))
        })
        .collect();
    chosen.sort_by_key(|(i, _, _)| {
        let p = &prepared[*i];
        (p.ignore_on_max_context, std::cmp::Reverse(p.priority), p.entry.insertion_order, *i)
    });
    let mut left = settings.token_budget as usize;
    let mut book_left: HashMap<usize, usize> = HashMap::new();
    let mut out = Vec::new();
    for (i, reason, tokens) in chosen {
        let p = &prepared[i];
        let book_budget =
            sources[p.source].book.token_budget.and_then(|b| usize::try_from(b).ok()).filter(|b| *b > 0);
        let book_left = book_left.entry(p.source).or_insert(book_budget.unwrap_or(usize::MAX));
        let included = tokens <= left && tokens <= *book_left;
        if included {
            left -= tokens;
            *book_left -= tokens;
        }
        out.push(Activated {
            text: p.text.trim().to_owned(),
            placement: p.placement,
            insertion_order: p.entry.insertion_order,
            hit: LoreHit {
                book: sources[p.source].name.to_owned(),
                entry: p.label.clone(),
                reason: if included { reason } else { format!("{reason}, but over the token budget") },
                tokens,
                included,
            },
        });
    }
    out.sort_by_key(|a| (!a.hit.included, a.insertion_order));
    (out, matcher.errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(keys: &[&str], content: &str) -> LorebookEntry {
        LorebookEntry {
            keys: keys.iter().map(|k| (*k).to_owned()).collect(),
            content: content.into(),
            ..LorebookEntry::default()
        }
    }

    fn settings() -> LoreSettings {
        LoreSettings { scan_depth: 2, token_budget: 1000, recursive: false, max_recursion: 3 }
    }

    fn run(book: &Lorebook, history: &[&str], s: &LoreSettings) -> Vec<String> {
        let (out, errors) = activate(
            &[LoreSource { name: "b", book }],
            &ScanInput { history, greeting: None, tokenizer: Tokenizer::Estimate },
            s,
        );
        assert!(errors.is_empty(), "{errors:?}");
        out.into_iter().filter(|a| a.hit.included).map(|a| a.text).collect()
    }

    #[test]
    fn keys_match_whole_words_in_the_scan_window() {
        let book = Lorebook {
            entries: vec![
                entry(&["dragon"], "D"),
                entry(&["cat"], "C"),
                entry(&["Sky"], "S"),
                entry(&["竜"], "R"),
                entry(&["old"], "O"),
            ],
            ..Default::default()
        };
        // "cat" isn't a word in "concatenate"; "old" is out of the window.
        let history = ["old news", "a", "The DRAGON can concatenate", "the sky. 竜が"];
        assert_eq!(run(&book, &history, &settings()), ["D", "S", "R"]);
    }

    #[test]
    fn regex_keys_selective_and_exclude() {
        let mut selective = entry(&["sword"], "Sel");
        selective.selective = Some(true);
        selective.secondary_keys = Some(vec!["fire".into()]);
        let book = Lorebook {
            entries: vec![
                entry(&["/dra(g|k)on(?!fly)/i"], "Re"),
                entry(&["/^never$/"], "No"),
                selective,
                entry(&["shield"], "@@exclude_keys broken\nEx"),
            ],
            ..Default::default()
        };
        assert_eq!(
            run(&book, &["a sword", "A DRAKON and a dragonfly.", "a broken shield"], &settings()),
            ["Re"]
        );
        assert_eq!(run(&book, &["a sword of fire", "a shield"], &settings()), ["Sel", "Ex"]);
    }

    #[test]
    fn decorators_gate_place_and_always_activate() {
        let book = Lorebook {
            entries: vec![
                entry(&[], "@@activate\nAlways"),
                entry(&["x"], "@@dont_activate\nNever"),
                entry(&["x"], "@@activate_only_after 3\nLate"),
                entry(&["x"], "@@depth 2\n@@role user\nDeep"),
                entry(&["y"], "@@keep_activate_after_match\nKept"),
                entry(&["x"], "@@dont_activate_after_match\nOnce"),
                entry(&["z"], "@@scan_depth 10\nFar"),
            ],
            ..Default::default()
        };
        let s = settings();
        let (out, _) = activate(
            &[LoreSource { name: "b", book: &book }],
            &ScanInput { history: &["y z", "x"], greeting: None, tokenizer: Tokenizer::Estimate },
            &s,
        );
        let texts: Vec<_> = out.iter().map(|a| a.text.as_str()).collect();
        assert_eq!(texts, ["Always", "Deep", "Kept", "Once", "Far"]);
        assert_eq!(out[1].placement, Placement::InChat { depth: 2, from_start: false, role: Role::User });
        // With more messages: "late" switches on, "once" off (x was seen before the window).
        assert_eq!(run(&book, &["x", "a", "b", "x"], &s), ["Always", "Late", "Deep"]);
    }

    #[test]
    fn recursion_and_budget() {
        let mut low = entry(&["gems"], "Gems are found near the castle. They glitter.");
        low.priority = Some(-5);
        let mut flexible = entry(&["gems"], "@@ignore_on_max_context\nA long aside about gems.");
        flexible.priority = Some(100);
        let book = Lorebook {
            recursive_scanning: Some(true),
            entries: vec![
                entry(&["king"], "The king hoards gems."),
                entry(&["castle"], "The castle is old."),
                low,
                flexible,
            ],
            ..Default::default()
        };
        let mut s = settings();
        assert_eq!(run(&book, &["the king"], &s).len(), 4, "recursion finds gems, then the castle");
        let not_recursive = Lorebook { recursive_scanning: Some(false), ..book.clone() };
        assert_eq!(run(&not_recursive, &["the king"], &s), ["The king hoards gems."]);

        // Room for two short entries: the aside goes first, then the low priority one.
        s.token_budget = 15;
        let kept = run(&book, &["the king"], &s);
        assert_eq!(kept, ["The king hoards gems.", "The castle is old."]);
    }

    #[test]
    fn bad_regex_is_reported_not_fatal() {
        let book = Lorebook { entries: vec![entry(&["/(unclosed/"], "X")], ..Default::default() };
        let (out, errors) = activate(
            &[LoreSource { name: "b", book: &book }],
            &ScanInput { history: &["(unclosed"], greeting: None, tokenizer: Tokenizer::Estimate },
            &settings(),
        );
        assert!(out.is_empty());
        assert_eq!(errors.len(), 1);
    }
}
