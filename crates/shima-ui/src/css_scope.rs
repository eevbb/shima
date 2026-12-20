//! `<style>` blocks in messages, as SillyTavern has them: their rules only
//! reach message text. Each selector is put under a scope (`.msg .text p`),
//! class selectors are renamed as classes in messages are (`.x` becomes
//! `.custom-x`), `@keyframes` names get the same prefix (and the animations
//! that use them follow), and what could load or reach past the messages is
//! left out: `@import` and other statements, `@page`, declarations with an
//! unsafe `url()` or script.
//!
//! The output's braces are balanced by construction (what's copied is
//! copied block by block), so nothing in a message can close the scope and
//! write rules for the rest of the page; nor can it close the `<style>`
//! element (`</` is escaped).

use std::collections::HashSet;
use std::fmt::Write as _;

/// The prefix classes in messages get, so they can't take the app's own.
pub const CLASS_PREFIX: &str = "custom-";

/// `css` with every rule under `scope`.
pub fn scope_css(css: &str, scope: &str) -> String {
    let css = strip_comments(css);
    let keyframes = keyframe_names(&css);
    let mut p = Css { s: css.as_bytes(), src: &css, i: 0, scope, keyframes: &keyframes };
    let mut out = String::new();
    p.rules(&mut out, false);
    out.replace("</", "<\\/")
}

/// The CSS without its comments (strings kept whole).
fn strip_comments(css: &str) -> String {
    let b = css.as_bytes();
    let mut out = String::with_capacity(css.len());
    let mut i = 0;
    let mut start = 0;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => i = string_end(b, i),
            b'/' if b.get(i + 1) == Some(&b'*') => {
                out.push_str(&css[start..i]);
                i = css[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
                start = i;
                // A comment separates what's either side of it.
                out.push(' ');
            }
            _ => i += 1,
        }
    }
    out.push_str(&css[start.min(css.len())..]);
    out
}

/// Where the string starting at `i` (its quote) ends: after its closing
/// quote, or at the end.
fn string_end(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut at = start + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            c if c == quote => return at + 1,
            _ => at += 1,
        }
    }
    bytes.len()
}

/// The names of the `@keyframes` the CSS defines.
fn keyframe_names(css: &str) -> HashSet<String> {
    let lower = css.to_ascii_lowercase();
    let mut names = HashSet::new();
    for (at, _) in lower.match_indices("keyframes") {
        if !lower[..at].trim_end_matches("-webkit-").ends_with('@') {
            continue;
        }
        let rest = css[at + "keyframes".len()..].trim_start();
        let name: String =
            rest.chars().take_while(|c| c.is_alphanumeric() || matches!(c, '-' | '_')).collect();
        if !name.is_empty() {
            names.insert(name);
        }
    }
    names
}

fn prefixed(name: &str) -> String {
    if name.starts_with(CLASS_PREFIX) { name.to_owned() } else { format!("{CLASS_PREFIX}{name}") }
}

struct Css<'a> {
    s: &'a [u8],
    src: &'a str,
    i: usize,
    scope: &'a str,
    keyframes: &'a HashSet<String>,
}

impl Css<'_> {
    fn skip_ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    /// Up to the next `{`, `;` or `}` outside strings and brackets: the
    /// prelude of a rule (or a statement), and what ended it.
    fn prelude(&mut self) -> (&str, Option<u8>) {
        let start = self.i;
        let mut depth = 0_i32;
        while self.i < self.s.len() {
            match self.s[self.i] {
                b'"' | b'\'' => {
                    self.i = string_end(self.s, self.i);
                    continue;
                }
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth -= 1,
                c @ (b'{' | b';' | b'}') if depth <= 0 => {
                    let text = &self.src[start..self.i];
                    if c != b'}' {
                        self.i += 1;
                    }
                    return (text, Some(c));
                }
                _ => {}
            }
            self.i += 1;
        }
        (&self.src[start..], None)
    }

    /// The block after a `{`, up to its matching `}` (taken too); nested
    /// blocks are kept whole.
    fn block(&mut self) -> &str {
        let start = self.i;
        let mut depth = 1;
        while self.i < self.s.len() {
            match self.s[self.i] {
                b'"' | b'\'' => {
                    self.i = string_end(self.s, self.i);
                    continue;
                }
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        let text = &self.src[start..self.i];
                        self.i += 1;
                        return text;
                    }
                }
                _ => {}
            }
            self.i += 1;
        }
        &self.src[start..]
    }

    /// A `@keyframes` body: steps (`from`, `50%`) and their declarations.
    fn frames(&mut self) -> String {
        let mut out = String::new();
        loop {
            self.skip_ws();
            if self.i >= self.s.len() {
                return out;
            }
            let (prelude, end) = self.prelude();
            let prelude = prelude.trim().to_owned();
            if end == Some(b'{') {
                let body = self.block().to_owned();
                if let Some(body) = declarations(&body, &HashSet::new()) {
                    let _ = write!(out, "{prelude}{{{body}}}");
                }
            } else if end == Some(b'}') {
                self.i += 1;
            }
        }
    }

    /// Rules, until the end (or, `inside` a block, its `}`).
    fn rules(&mut self, out: &mut String, inside: bool) {
        loop {
            self.skip_ws();
            if self.i >= self.s.len() {
                return;
            }
            if self.s[self.i] == b'}' {
                self.i += 1;
                if inside {
                    return;
                }
                // A stray one: nothing to close.
                continue;
            }
            let (prelude, end) = self.prelude();
            let prelude = prelude.trim().to_owned();
            // Else a statement (`@import`, `@charset`), a stray declaration
            // or a prelude with no block: nothing.
            if end == Some(b'{') {
                self.rule(&prelude, out);
            }
        }
    }

    fn rule(&mut self, prelude: &str, out: &mut String) {
        let Some(at) = prelude.strip_prefix('@') else {
            let body = self.block().to_owned();
            if let Some(body) = declarations(&body, self.keyframes) {
                out.push_str(&selectors(prelude, self.scope));
                out.push('{');
                out.push_str(&body);
                out.push('}');
            }
            return;
        };
        let name: String = at
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '-')
            .collect::<String>()
            .to_ascii_lowercase();
        match name.as_str() {
            // Rules inside these are scoped like any others.
            "media" | "supports" | "container" | "layer" => {
                out.push('@');
                out.push_str(at);
                out.push('{');
                self.rules(out, true);
                out.push('}');
            }
            "keyframes" | "-webkit-keyframes" => {
                let frames = at[name.len()..].trim();
                let body = self.block().to_owned();
                let mut inner =
                    Css { s: body.as_bytes(), src: &body, i: 0, scope: "", keyframes: self.keyframes };
                let steps = inner.frames();
                if !steps.is_empty() {
                    let _ = write!(out, "@{name} {}{{{steps}}}", prefixed(frames));
                }
            }
            "font-face" => {
                let body = self.block().to_owned();
                if let Some(body) = declarations(&body, &HashSet::new()) {
                    let _ = write!(out, "@font-face{{{body}}}");
                }
            }
            // `@page` and the rest reach past messages, or are unknown.
            _ => {
                self.block();
            }
        }
    }
}

/// A selector list under `scope`, its classes renamed.
fn selectors(list: &str, scope: &str) -> String {
    split_top(list, b',')
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("{scope} {}", rename_classes(s)))
        .collect::<Vec<_>>()
        .join(",")
}

/// `.x` to `.custom-x` in a selector (not inside `[attr="..."]` or strings).
fn rename_classes(selector: &str) -> String {
    let b = selector.as_bytes();
    let mut out = String::with_capacity(selector.len() + 16);
    let mut i = 0;
    let mut start = 0;
    let mut brackets = 0;
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => {
                i = string_end(b, i);
                continue;
            }
            b'[' => brackets += 1,
            b']' => brackets -= 1,
            b'.' if brackets == 0
                && b.get(i + 1)
                    .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, b'_' | b'-' | b'\\')) =>
            {
                out.push_str(&selector[start..=i]);
                if !selector[i + 1..].starts_with(CLASS_PREFIX) {
                    out.push_str(CLASS_PREFIX);
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push_str(&selector[start..]);
    out
}

/// Whether `s` has a brace outside its strings.
fn has_brace(s: &str) -> bool {
    split_top(s, b'{').len() > 1 || split_top(s, b'}').len() > 1
}

/// `s` split at `sep` where it's outside brackets and strings.
fn split_top(s: &str, sep: u8) -> Vec<&str> {
    let b = s.as_bytes();
    let mut parts = Vec::new();
    let (mut i, mut start, mut depth) = (0, 0, 0_i32);
    while i < b.len() {
        match b[i] {
            b'"' | b'\'' => {
                i = string_end(b, i);
                continue;
            }
            b'(' | b'[' => depth += 1,
            b')' | b']' => depth -= 1,
            c if c == sep && depth <= 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push(&s[start.min(s.len())..]);
    parts
}

/// A block of declarations, without those that could load or run
/// something (or `None` if nothing's left); animations use the renamed
/// keyframes. Nested blocks are dropped: a block's rules are whole here.
fn declarations(body: &str, keyframes: &HashSet<String>) -> Option<String> {
    let kept: Vec<String> = split_top(body, b';')
        .into_iter()
        .map(str::trim)
        .filter(|d| !d.is_empty() && !has_brace(d) && safe_value(d))
        .map(|d| match d.split_once(':') {
            Some((prop, value)) if prop.trim().to_ascii_lowercase().starts_with("animation") => {
                let value = value
                    .split_whitespace()
                    .map(|w| {
                        let bare = w.trim_end_matches(',');
                        if keyframes.contains(bare) {
                            w.replacen(bare, &prefixed(bare), 1)
                        } else {
                            w.to_owned()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("{}:{value}", prop.trim())
            }
            _ => d.to_owned(),
        })
        .collect();
    (!kept.is_empty()).then(|| kept.join(";"))
}

/// Whether a declaration (or a `style` attribute) is safe: no script, no
/// binding, and `url()`s only to web addresses or images inline.
pub fn safe_value(value: &str) -> bool {
    let lower = value.to_ascii_lowercase().replace(['\\', ' ', '\t', '\n'], "");
    if ["expression(", "javascript:", "vbscript:", "-moz-binding", "behavior:", "@import"]
        .iter()
        .any(|bad| lower.contains(bad))
    {
        return false;
    }
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("url(") {
        rest = &rest[at + 4..];
        let arg = rest.trim_start_matches(['"', '\'']);
        if !(arg.starts_with("https://") || arg.starts_with("http://") || arg.starts_with("data:image/")) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCOPE: &str = ".msg .text";

    #[test]
    fn rules_are_scoped_and_classes_renamed() {
        assert_eq!(
            scope_css("p, .note b { color: red }", SCOPE),
            ".msg .text p,.msg .text .custom-note b{color: red}"
        );
        assert_eq!(scope_css("a[href$='.pdf'] {x:y}", SCOPE), ".msg .text a[href$='.pdf']{x:y}");
        assert_eq!(scope_css(".custom-x:not(.y) {a:b}", SCOPE), ".msg .text .custom-x:not(.custom-y){a:b}");
        assert_eq!(
            scope_css("@media (max-width: 600px) { div { a: b } }", SCOPE),
            "@media (max-width: 600px){.msg .text div{a: b}}"
        );
    }

    #[test]
    fn nothing_escapes_the_scope() {
        // A stray brace can't end the scope and start rules of its own.
        let css = scope_css("p { color: red } } body { display: none }", SCOPE);
        assert_eq!(css, ".msg .text p{color: red}.msg .text body{display: none}");
        let css = scope_css("p { content: '}'; } .x{a:b}", SCOPE);
        assert_eq!(css, ".msg .text p{content: '}'}.msg .text .custom-x{a:b}");
        // Nor the style element.
        assert!(!scope_css("p { content: '</style><script>' }", SCOPE).contains("</"));
        // Comments can't hide anything.
        assert_eq!(scope_css("/* } */ p {a:b}", SCOPE), ".msg .text p{a:b}");
    }

    #[test]
    fn what_loads_or_runs_is_left_out() {
        assert_eq!(scope_css("@import url(https://x.y/a.css); p{a:b}", SCOPE), ".msg .text p{a:b}");
        assert_eq!(scope_css("@page { margin: 0 } p{a:b}", SCOPE), ".msg .text p{a:b}");
        assert_eq!(
            scope_css("p { background: url(javascript:x); color: red }", SCOPE),
            ".msg .text p{color: red}"
        );
        assert_eq!(
            scope_css("p { background: url('https://x.y/a.png') }", SCOPE),
            ".msg .text p{background: url('https://x.y/a.png')}"
        );
        assert_eq!(scope_css("p { width: expression(alert(1)) }", SCOPE), "");
    }

    #[test]
    fn keyframes_are_renamed_with_their_animations() {
        let css =
            scope_css("@keyframes glow { from { opacity: 0 } } .x { animation: glow 1s infinite }", SCOPE);
        assert_eq!(
            css,
            "@keyframes custom-glow{from{opacity: 0}}.msg .text .custom-x{animation:custom-glow 1s infinite}"
        );
    }
}
