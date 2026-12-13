//! CCv3 lorebook decorators: `@@name value` lines at the start of an entry's
//! content that tune how and where the entry activates.
//!
//! A line starting with `@@@` is a *fallback* for the decorator above it:
//! if a program doesn't support that decorator, it uses the first fallback
//! it does support instead.

use crate::Role;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decorator {
    /// Lowercased name, without the `@@`.
    pub name: String,
    /// Everything after the name, trimmed (may be empty).
    pub value: String,
    /// `@@@` lines that followed this decorator, in order.
    pub fallbacks: Vec<Decorator>,
}

/// The decorators defined by the CCv3 spec, with parsed arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecoratorKind {
    /// Only activate once the chat has at least this many messages.
    ActivateOnlyAfter(u32),
    /// Only activate every N messages.
    ActivateOnlyEvery(u32),
    /// Once activated, stay active.
    KeepActivateAfterMatch,
    /// Once activated, never activate again.
    DontActivateAfterMatch,
    /// Insert at this depth (messages from the end of the chat).
    Depth(u32),
    InstructDepth(u32),
    /// Insert at this depth counted from the start of the chat.
    ReverseDepth(u32),
    ReverseInstructDepth(u32),
    /// Role of the inserted message (used with depth insertion).
    Role(Role),
    /// How many recent messages are scanned for this entry's keys.
    ScanDepth(u32),
    InstructScanDepth(u32),
    /// Activate when the greeting with this index is in use.
    IsGreeting(u32),
    /// Where to insert, e.g. `after_desc`, `before_desc`, `personality`, `scenario`.
    Position(String),
    /// Drop this entry first when the context is full.
    IgnoreOnMaxContext,
    AdditionalKeys(Vec<String>),
    ExcludeKeys(Vec<String>),
    /// Use the named asset as the user's avatar while active.
    IsUserIcon(String),
    /// Disable the named UI prompt while active.
    DisableUiPrompt(String),
    /// Always activate.
    Activate,
    /// Never activate.
    DontActivate,
}

fn number(value: &str) -> Option<u32> {
    value.trim().parse().ok()
}

fn list(value: &str) -> Vec<String> {
    value.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
}

fn word(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

impl Decorator {
    /// Interpret this decorator if it's a known one with valid arguments.
    pub fn kind(&self) -> Option<DecoratorKind> {
        use DecoratorKind as K;
        let v = self.value.as_str();
        Some(match self.name.as_str() {
            "activate_only_after" => K::ActivateOnlyAfter(number(v)?),
            "activate_only_every" => K::ActivateOnlyEvery(number(v)?),
            "keep_activate_after_match" => K::KeepActivateAfterMatch,
            "dont_activate_after_match" => K::DontActivateAfterMatch,
            "depth" => K::Depth(number(v)?),
            "instruct_depth" => K::InstructDepth(number(v)?),
            "reverse_depth" => K::ReverseDepth(number(v)?),
            "reverse_instruct_depth" => K::ReverseInstructDepth(number(v)?),
            "role" => K::Role(Role::parse(v)?),
            "scan_depth" => K::ScanDepth(number(v)?),
            "instruct_scan_depth" => K::InstructScanDepth(number(v)?),
            "is_greeting" => K::IsGreeting(number(v)?),
            "position" => K::Position(word(v)?),
            "ignore_on_max_context" => K::IgnoreOnMaxContext,
            "additional_keys" => K::AdditionalKeys(list(v)),
            "exclude_keys" => K::ExcludeKeys(list(v)),
            "is_user_icon" => K::IsUserIcon(word(v)?),
            "disable_ui_prompt" => K::DisableUiPrompt(word(v)?),
            "activate" => K::Activate,
            "dont_activate" => K::DontActivate,
            _ => return None,
        })
    }

    /// This decorator if supported, otherwise its first supported fallback.
    pub fn effective_kind(&self) -> Option<DecoratorKind> {
        self.kind().or_else(|| self.fallbacks.iter().find_map(Decorator::kind))
    }
}

/// An entry's content split into decorators and the text to insert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedContent<'a> {
    pub decorators: Vec<Decorator>,
    pub text: &'a str,
}

impl ParsedContent<'_> {
    /// The effective, supported decorators in order.
    pub fn kinds(&self) -> impl Iterator<Item = DecoratorKind> + '_ {
        self.decorators.iter().filter_map(Decorator::effective_kind)
    }
}

fn parse_line(line: &str) -> Decorator {
    let line = line.trim();
    let (name, value) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    Decorator { name: name.to_ascii_lowercase(), value: value.trim().to_owned(), fallbacks: Vec::new() }
}

/// Parse leading decorator lines. Decorators end at the first line that
/// doesn't start with `@@`; the rest is the entry's text.
pub fn parse_content(content: &str) -> ParsedContent<'_> {
    let mut decorators: Vec<Decorator> = Vec::new();
    let mut rest = content;
    while rest.starts_with("@@") {
        let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
        let line = line.trim_end_matches('\r');
        if let Some(fallback) = line.strip_prefix("@@@") {
            match decorators.last_mut() {
                Some(last) => last.fallbacks.push(parse_line(fallback)),
                // A fallback with nothing to fall back from: treat as a decorator.
                None => decorators.push(parse_line(fallback)),
            }
        } else {
            decorators.push(parse_line(&line[2..]));
        }
        rest = after;
    }
    // The spec says to trim decorators "and the newlines around them".
    let text = if decorators.is_empty() { rest } else { rest.trim_start_matches(['\r', '\n']) };
    ParsedContent { decorators, text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_content_has_no_decorators() {
        let parsed = parse_content("Just text\n@@depth 4 is not a decorator here");
        assert!(parsed.decorators.is_empty());
        assert_eq!(parsed.text, "Just text\n@@depth 4 is not a decorator here");
    }

    #[test]
    fn parses_decorators_and_body() {
        let parsed =
            parse_content("@@depth 4\r\n@@role system\n@@additional_keys sword, blade ,\n\nThe text.\nMore.");
        assert_eq!(parsed.text, "The text.\nMore.");
        let kinds: Vec<_> = parsed.kinds().collect();
        assert_eq!(
            kinds,
            [
                DecoratorKind::Depth(4),
                DecoratorKind::Role(Role::System),
                DecoratorKind::AdditionalKeys(vec!["sword".into(), "blade".into()]),
            ]
        );
    }

    #[test]
    fn fallbacks_apply_when_unsupported() {
        let parsed = parse_content("@@future_thing 3\n@@@also_unknown\n@@@scan_depth 7\n@@ACTIVATE\nbody");
        assert_eq!(parsed.decorators.len(), 2);
        assert_eq!(parsed.decorators[0].fallbacks.len(), 2);
        let kinds: Vec<_> = parsed.kinds().collect();
        assert_eq!(kinds, [DecoratorKind::ScanDepth(7), DecoratorKind::Activate]);
    }

    #[test]
    fn invalid_arguments_are_ignored() {
        let parsed = parse_content("@@depth lots\n@@role narrator\nx");
        assert_eq!(parsed.kinds().count(), 0);
        assert_eq!(parsed.decorators.len(), 2, "kept as raw decorators");
    }

    #[test]
    fn decorators_only() {
        let parsed = parse_content("@@dont_activate");
        assert_eq!(parsed.text, "");
        assert_eq!(parsed.kinds().collect::<Vec<_>>(), [DecoratorKind::DontActivate]);
    }
}
