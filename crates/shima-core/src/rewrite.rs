//! Running regex scripts on message text.
//!
//! The same code changes what's shown (in the browser), what's sent and
//! the stored messages (on the server), so the three can't disagree.

use fancy_regex::{Captures, Regex};
use shima_protocol::regexes::{RegexMode, RegexScript};

use crate::macros::{MacroEnv, RenderMode, render};

/// What the text is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Shown in the chat.
    Display,
    /// Sent to the model.
    Prompt,
    /// A message being added to the chat.
    Added,
    /// A message being edited.
    Edited,
}

impl Purpose {
    pub fn wants(self, mode: RegexMode) -> bool {
        match (self, mode) {
            (Purpose::Display, RegexMode::Ephemeral { display, .. }) => display,
            (Purpose::Prompt, RegexMode::Ephemeral { prompt, .. }) => prompt,
            (Purpose::Added, RegexMode::Overwrite { .. }) => true,
            (Purpose::Edited, RegexMode::Overwrite { on_edit }) => on_edit,
            _ => false,
        }
    }

    fn render_mode(self) -> RenderMode {
        if self == Purpose::Display { RenderMode::Display } else { RenderMode::Prompt }
    }
}

/// Macro values as regex text that matches them literally.
struct Escaped<'a>(&'a mut dyn MacroEnv);

impl MacroEnv for Escaped<'_> {
    fn value(&mut self, name: &str) -> Option<String> {
        self.0.value(name).map(|v| fancy_regex::escape(&v).into_owned())
    }
    fn random_index(&mut self, len: usize) -> usize {
        self.0.random_index(len)
    }
    fn pick_index(&mut self, len: usize, key: u64) -> usize {
        self.0.pick_index(len, key)
    }
}

/// Build a script's regex.
///
/// # Errors
/// What's wrong with the pattern, in the regex library's words.
pub fn compile(script: &RegexScript, env: &mut dyn MacroEnv) -> Result<Regex, String> {
    if script.pattern.is_empty() {
        return Err("The pattern is empty.".into());
    }
    let pattern = if script.macros_in_pattern {
        render(&script.pattern, &mut Escaped(env), RenderMode::Prompt)
    } else {
        script.pattern.clone()
    };
    let f = script.flags;
    let inline: String = [(f.ignore_case, 'i'), (f.multiline, 'm'), (f.dot_all, 's')]
        .iter()
        .filter(|x| x.0)
        .map(|x| x.1)
        .collect();
    let full = if inline.is_empty() { pattern } else { format!("(?{inline}){pattern}") };
    Regex::new(&full).map_err(|e| e.to_string())
}

/// Remove each of `trim` from `text`.
fn trimmed(text: &str, trim: &[String]) -> String {
    trim.iter().filter(|t| !t.is_empty()).fold(text.to_owned(), |acc, t| acc.replace(t.as_str(), ""))
}

/// The replacement for one match: `$1`/`$<name>` for groups, `$0`, `$&`
/// and `{{match}}` for the whole match, `$$` for `$`.
fn expand(template: &str, caps: &Captures<'_, str>, trim: &[String], out: &mut String) {
    let group = |i: usize| caps.get(i).map(|m| trimmed(m.as_str(), trim)).unwrap_or_default();
    let mut rest = template;
    while let Some(at) = rest.find(['$', '{']) {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.get(..9).is_some_and(|s| s.eq_ignore_ascii_case("{{match}}")) {
            out.push_str(&group(0));
            rest = &rest[9..];
            continue;
        }
        let mut chars = rest.chars();
        let first = chars.next().unwrap_or_default();
        let next = chars.next();
        match (first, next) {
            ('$', Some('$')) => {
                out.push('$');
                rest = &rest[2..];
            }
            ('$', Some('&')) => {
                out.push_str(&group(0));
                rest = &rest[2..];
            }
            ('$', Some('<')) if rest.contains('>') => {
                let end = rest.find('>').unwrap_or_default();
                out.push_str(
                    &caps.name(&rest[2..end]).map(|m| trimmed(m.as_str(), trim)).unwrap_or_default(),
                );
                rest = &rest[end + 1..];
            }
            ('$', Some(d)) if d.is_ascii_digit() => {
                // Two digits if there's such a group, else one.
                let two = rest.get(1..3).and_then(|s| s.parse::<usize>().ok()).filter(|n| *n < caps.len());
                let (n, len) = two.map_or((usize::from(d as u8 - b'0'), 2), |n| (n, 3));
                out.push_str(&group(n));
                rest = &rest[len..];
            }
            _ => {
                out.push(first);
                rest = &rest[first.len_utf8()..];
            }
        }
    }
    out.push_str(rest);
}

/// Run one script on `text`.
pub fn run(
    script: &RegexScript,
    regex: &Regex,
    text: &str,
    env: &mut dyn MacroEnv,
    purpose: Purpose,
) -> String {
    let template = render(&script.replacement, env, purpose.render_mode());
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for caps in regex.captures_iter(text) {
        // A pattern that backtracks too much stops here.
        let Ok(caps) = caps else { break };
        let Some(whole) = caps.get(0) else { continue };
        out.push_str(&text[last..whole.start()]);
        expand(&template, &caps, &script.trim, &mut out);
        last = whole.end();
        if !script.flags.all {
            break;
        }
    }
    out.push_str(&text[last..]);
    out
}

/// Scripts compiled once, to run on many messages.
#[derive(Debug, Clone, Default)]
pub struct Rules {
    list: Vec<(RegexScript, Result<Regex, String>)>,
}

impl PartialEq for Rules {
    fn eq(&self, other: &Self) -> bool {
        self.list.len() == other.list.len() && self.list.iter().zip(&other.list).all(|(a, b)| a.0 == b.0)
    }
}

impl Rules {
    /// `scripts` in the order they run.
    pub fn new(scripts: Vec<RegexScript>, env: &mut dyn MacroEnv) -> Self {
        let list = scripts
            .into_iter()
            .map(|s| {
                let regex = compile(&s, env);
                (s, regex)
            })
            .collect();
        Self { list }
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// Whether any script would change text for `purpose`.
    pub fn any_for(&self, purpose: Purpose) -> bool {
        self.list.iter().any(|(s, _)| purpose.wants(s.mode))
    }

    /// Whether any script only applies to some messages by their depth.
    pub fn uses_depth(&self) -> bool {
        self.list.iter().any(|(s, _)| s.min_depth.is_some() || s.max_depth.is_some())
    }

    /// Scripts whose pattern doesn't compile, and why.
    pub fn errors(&self) -> impl Iterator<Item = (&str, &str)> {
        self.list.iter().filter_map(|(s, r)| r.as_ref().err().map(|e| (s.name.as_str(), e.as_str())))
    }

    /// `text` after every script for `purpose`, for a message by the
    /// character (or not) `depth` messages from the end.
    pub fn apply(
        &self,
        text: &str,
        purpose: Purpose,
        character: bool,
        depth: usize,
        env: &mut dyn MacroEnv,
    ) -> String {
        let mut text = text.to_owned();
        for (script, regex) in &self.list {
            let Ok(regex) = regex else { continue };
            if purpose.wants(script.mode) && script.affects.includes(character) && script.at_depth(depth) {
                text = run(script, regex, &text, env, purpose);
            }
        }
        text
    }
}

/// `/pattern/flags` as JavaScript and SillyTavern write regexes: the pattern
/// and flags, or `None` if `text` isn't in that form.
pub fn split_slashed(text: &str) -> Option<(String, String)> {
    let body = text.strip_prefix('/')?;
    let end = body.rfind('/')?;
    let flags = &body[end + 1..];
    if !flags.chars().all(|c| "dgimsuvy".contains(c)) {
        return None;
    }
    // JavaScript escapes `/` inside; it needs no escape here.
    Some((body[..end].replace("\\/", "/"), flags.to_owned()))
}

/// The pattern in `/pattern/flags` form.
pub fn to_slashed(script: &RegexScript) -> String {
    let f = script.flags;
    let flags: String = [(f.all, 'g'), (f.ignore_case, 'i'), (f.multiline, 'm'), (f.dot_all, 's')]
        .iter()
        .filter(|x| x.0)
        .map(|x| x.1)
        .collect();
    let mut pattern = String::with_capacity(script.pattern.len());
    let mut escaped = false;
    for c in script.pattern.chars() {
        if c == '/' && !escaped {
            pattern.push('\\');
        }
        escaped = c == '\\' && !escaped;
        pattern.push(c);
    }
    format!("/{pattern}/{flags}")
}

#[cfg(test)]
mod tests {
    use shima_protocol::regexes::{Affects, RegexFlags};

    use super::*;
    use crate::macros::MapEnv;

    fn script(pattern: &str, replacement: &str) -> RegexScript {
        RegexScript { pattern: pattern.into(), replacement: replacement.into(), ..RegexScript::new("t") }
    }

    fn once(s: &RegexScript, text: &str) -> String {
        let mut env = MapEnv::new(1).with("char", "Aki").with("user", "Mo");
        let re = compile(s, &mut env).unwrap();
        run(s, &re, text, &mut env, Purpose::Prompt)
    }

    #[test]
    fn groups_whole_match_and_macros() {
        assert_eq!(once(&script(r"(\w+)@(\w+)", "$2 at $1"), "a@b c@d"), "b at a d at c");
        assert_eq!(once(&script(r"(?<w>\d+)", "[$<w>]"), "x 12 y"), "x [12] y");
        assert_eq!(once(&script(r"\*(.+?)\*", "<i>{{match}}</i> $$ $&"), "*hi*"), "<i>*hi*</i> $ *hi*");
        assert_eq!(once(&script("Narrator", "{{char}}"), "Narrator said"), "Aki said");
        // $10 is $1 then 0 when there's no tenth group.
        assert_eq!(once(&script("(a)", "$10"), "a"), "a0");
    }

    #[test]
    fn flags_trim_and_first_only() {
        let mut s = script("cat", "dog");
        s.flags = RegexFlags { all: false, ignore_case: true, ..RegexFlags::default() };
        assert_eq!(once(&s, "Cat cat"), "dog cat");
        let mut s = script(r"\[(.*?)\]", "($1)");
        s.trim = vec!["!".into()];
        assert_eq!(once(&s, "[hey!]"), "(hey)");
    }

    #[test]
    fn macros_in_patterns_match_literally() {
        let mut s = script(r"{{char}}\.", "she.");
        s.macros_in_pattern = true;
        let mut env = MapEnv::new(1).with("char", "A.k+i");
        let re = compile(&s, &mut env).unwrap();
        assert_eq!(run(&s, &re, "A.k+i. Axki.", &mut env, Purpose::Prompt), "she. Axki.");
    }

    #[test]
    fn rules_pick_by_purpose_author_and_depth() {
        let mut shown = script("a", "b");
        shown.affects = Affects::Character;
        shown.max_depth = Some(1);
        let mut sent = script("a", "c");
        sent.mode = RegexMode::Ephemeral { display: false, prompt: true };
        let mut env = MapEnv::new(1);
        let rules = Rules::new(vec![shown, sent, script("(", "x")], &mut env);
        assert_eq!(rules.errors().count(), 1);
        assert_eq!(rules.apply("a", Purpose::Display, true, 0, &mut env), "b");
        assert_eq!(rules.apply("a", Purpose::Display, false, 0, &mut env), "a");
        assert_eq!(rules.apply("a", Purpose::Display, true, 2, &mut env), "a");
        assert_eq!(rules.apply("a", Purpose::Prompt, false, 5, &mut env), "c");
        assert_eq!(rules.apply("a", Purpose::Added, true, 0, &mut env), "a");
    }

    #[test]
    fn slashed_form_round_trips() {
        assert_eq!(split_slashed(r"/a\/b/gi"), Some(("a/b".into(), "gi".into())));
        assert_eq!(split_slashed("plain"), None);
        let mut s = script("a/b", "");
        s.flags.ignore_case = true;
        assert_eq!(to_slashed(&s), r"/a\/b/gi");
    }
}
