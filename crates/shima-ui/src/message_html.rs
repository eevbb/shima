//! HTML in messages, made ready for markdown. By markdown's own rules a line
//! that starts with a tag, and those after it up to a blank line, are HTML
//! as they are, and that's read a line at a time. Messages (and
//! SillyTavern) expect more, so before markdown, everywhere but in code:
//!
//! - Comments are removed, however many lines they take.
//! - `<style>` blocks are taken out.
//! - Made-up tags (`<status>`) are removed, so what's in them is markdown.
//! - A tag written over several lines is put on one.
//! - Text after a block (`</div>`), and what's in `<details>`, `<center>`
//!   and tags that go in a line of text, is markdown.

use crate::markdown::{RawTag, is_allowed_tag, is_made_up_tag, parse_tag};

/// Put before a tag that starts a line, for markdown to see text there.
/// (Not a character: no text has it. Removed from the finished HTML.)
pub const MARK: char = '\u{FDD0}';

/// Blocks whose insides are left as HTML up to a blank line, as SillyTavern's.
const HTML_BLOCKS: &[&str] = &[
    "address",
    "article",
    "aside",
    "audio",
    "blockquote",
    "div",
    "dl",
    "figure",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "table",
    "ul",
    "video",
];

/// Blocks with markdown in them.
const MARKDOWN_BLOCKS: &[&str] = &["center", "details"];

/// The message for markdown, and what was in its `<style>` blocks.
pub fn prepare(text: &str) -> (String, Vec<String>) {
    let text = text.replace("\r\n", "\n");
    if !text.contains('<') {
        return (text, Vec::new());
    }
    let mut p = Prepare { out: String::with_capacity(text.len() + 16), styles: Vec::new(), open: Vec::new() };
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let used = p.step(rest);
        rest = &rest[used..];
    }
    (p.out, p.styles)
}

struct Prepare {
    out: String,
    styles: Vec<String>,
    /// The [`HTML_BLOCKS`] open here, those started at the start of a line.
    open: Vec<String>,
}

impl Prepare {
    /// Take the next piece of the text; its length.
    fn step(&mut self, rest: &str) -> usize {
        if self.line().chars().all(|c| matches!(c, ' ' | '\t' | '>'))
            && let Some(len) = fence(rest)
        {
            self.out.push_str(&rest[..len]);
            return len;
        }
        match rest.as_bytes()[0] {
            b'`' => {
                let len = code_span(rest);
                self.out.push_str(&rest[..len]);
                len
            }
            b'\\' => {
                let len = 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
                self.out.push_str(&rest[..len]);
                len
            }
            b'<' => self.angle(rest),
            first => {
                let from = usize::from(first == b'\n');
                // Up to what could matter next (a new line for its fence).
                let len = rest[from..].find(['`', '\\', '<', '\n']).map_or(rest.len(), |i| from + i);
                // After a line break stop at once: a fence may start here.
                let len = if from == 1 { 1 } else { len };
                self.out.push_str(&rest[..len]);
                len
            }
        }
    }

    /// The line being written, so far.
    fn line(&self) -> &str {
        &self.out[self.out.rfind('\n').map_or(0, |i| i + 1)..]
    }

    /// Whether the line has nothing yet but an indent too small for code.
    fn at_line_start(&self) -> bool {
        let line = self.line();
        line.len() <= 3 && line.bytes().all(|b| b == b' ')
    }

    /// What starts with a `<`.
    fn angle(&mut self, rest: &str) -> usize {
        if rest.starts_with("<!--") {
            if let Some(len) = comment(rest) {
                return self.leave_out(rest, len);
            }
            // Never closed: text.
            return self.text(rest, 4);
        }
        // Other markup with nothing to show: `<!DOCTYPE html>`, `<?xml ?>`.
        if rest.get(..9).is_some_and(|s| s.eq_ignore_ascii_case("<!doctype"))
            && let Some(end) = rest.find('>')
        {
            return self.leave_out(rest, end + 1);
        }
        for (open, close) in [("<?", "?>"), ("<![CDATA[", "]]>")] {
            if rest.starts_with(open)
                && let Some(end) = rest.find(close)
            {
                return self.leave_out(rest, end + close.len());
            }
        }
        let Some((tag, len)) = whole_tag(rest) else { return self.text(rest, 1) };
        if tag.name == "style" && !tag.closing {
            let Some(close) = find_ignoring_case(&rest[len..], "</style") else { return self.text(rest, 1) };
            self.styles.push(rest[len..len + close].to_owned());
            let end = rest[len + close..].find('>').map_or(rest.len(), |i| len + close + i + 1);
            return self.leave_out(rest, end);
        }
        if is_made_up_tag(&tag.name) {
            return self.leave_out(rest, len);
        }
        if !is_allowed_tag(&tag.name) {
            self.out.push_str(&rest[..len]);
            return len;
        }
        self.tag(&tag, rest, len);
        len
    }

    /// Text that starts with a `<` that isn't a tag's.
    fn text(&mut self, rest: &str, len: usize) -> usize {
        if rest.starts_with("<!") && self.at_line_start() {
            self.out.push(MARK);
        }
        self.out.push_str(&rest[..len]);
        len
    }

    /// Skip `len` of `rest`, and the line it was on if that leaves nothing
    /// there. (Outside a block an empty line stays, to part what's either
    /// side of it; inside one it would end the HTML.)
    fn leave_out(&mut self, rest: &str, len: usize) -> usize {
        let line = self.line();
        if !line.trim().is_empty() {
            return len;
        }
        let after = &rest[len..];
        let spaces = after.len() - after.trim_start_matches([' ', '\t']).len();
        if after[spaces..].starts_with('\n') && !self.open.is_empty() {
            self.out.truncate(self.out.len() - line.len());
            return len + spaces + 1;
        }
        len + spaces
    }

    /// A tag a message may use, `len` long.
    fn tag(&mut self, tag: &RawTag, rest: &str, len: usize) {
        let after = &rest[len..];
        let html = rest[..len].replace('\n', " ");
        let name = tag.name.as_str();
        let starts_line = self.at_line_start();
        if HTML_BLOCKS.contains(&name) {
            self.out.push_str(&html);
            if !tag.closing {
                if starts_line || !self.open.is_empty() {
                    self.open.push(tag.name.clone());
                }
            } else if let Some(at) = self.open.iter().rposition(|t| t == name) {
                self.open.truncate(at);
                if self.open.is_empty() {
                    self.part(after);
                }
            }
            return;
        }
        if !self.open.is_empty() || !(starts_line || MARKDOWN_BLOCKS.contains(&name)) {
            self.out.push_str(&html);
            return;
        }
        if starts_line && !tag.closing && MARKDOWN_BLOCKS.contains(&name) && !self.out.trim().is_empty() {
            // Not part of the list or table before it.
            let indent = self.line().len();
            self.out.truncate(self.out.len() - indent);
            if !self.out.ends_with("\n\n") {
                self.out.push('\n');
            }
        }
        // Alone, before a blank line: what follows is markdown already, and
        // the tag goes around it, not in a paragraph of its own.
        let alone = after.trim_start_matches([' ', '\t']);
        let alone = alone.is_empty() || alone.strip_prefix('\n').is_some_and(starts_blank);
        if starts_line && !alone {
            self.out.push(MARK);
        }
        self.out.push_str(&html);
        if tag.closing && MARKDOWN_BLOCKS.contains(&name) && self.line().starts_with([MARK, '<']) {
            self.part(after);
        }
    }

    /// End the block here: what's `after` it is a paragraph of its own.
    fn part(&mut self, after: &str) {
        let after = after.trim_start_matches([' ', '\t']);
        match after.strip_prefix('\n') {
            Some(next) if !starts_blank(next) => self.out.push('\n'),
            // More tags on the line (or its end) stay with it.
            None if !after.is_empty() && !after.starts_with('<') => self.out.push_str("\n\n"),
            _ => {}
        }
    }
}

/// Whether the text's first line is blank.
fn starts_blank(text: &str) -> bool {
    text.lines().next().is_none_or(|l| l.trim().is_empty())
}

/// The length of the comment `text` starts with, if it's closed.
fn comment(text: &str) -> Option<usize> {
    for whole in ["<!-->", "<!--->"] {
        if text.starts_with(whole) {
            return Some(whole.len());
        }
    }
    text[4..].find("-->").map(|i| 4 + i + 3)
}

/// The tag `text` starts with, if it's written as one: what only looks like
/// one (`<you, me>`, `<https://a.b>`) is text.
fn whole_tag(text: &str) -> Option<(RawTag, usize)> {
    let (tag, len) = parse_tag(text)?;
    let after_name = text.as_bytes()[1 + usize::from(tag.closing) + tag.name.len()];
    let name_ok = |n: &str| {
        n.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '_' | ':' | '@'))
            && n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '@' | '.' | '-'))
    };
    let ok = (after_name.is_ascii_whitespace() || matches!(after_name, b'/' | b'>'))
        && tag.attrs.iter().all(|(n, _)| name_ok(n))
        && !text[..len].contains("\n\n");
    ok.then_some((tag, len))
}

/// The length of the fenced code `text` starts with (to the end if it's
/// never closed), or `None` if it doesn't.
fn fence(text: &str) -> Option<usize> {
    let mark = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let run = |s: &str| s.len() - s.trim_start_matches(mark).len();
    let size = run(text);
    let first = text.split_inclusive('\n').next()?;
    if size < 3 || (mark == '`' && first[size..].contains('`')) {
        return None;
    }
    let mut len = first.len();
    for line in text[len..].split_inclusive('\n') {
        len += line.len();
        let line = line.trim_start_matches([' ', '\t', '>']).trim_end();
        if run(line) >= size && run(line) == line.len() {
            // Not its line break, so what's next is seen to start a line.
            return Some(len - usize::from(text[..len].ends_with('\n')));
        }
    }
    Some(text.len())
}

/// The length of the code span `text` starts with, or of its backticks if
/// they aren't closed in this paragraph.
fn code_span(text: &str) -> usize {
    let size = text.len() - text.trim_start_matches('`').len();
    let end = text.find("\n\n").unwrap_or(text.len());
    let mut at = size;
    while let Some(next) = text[at..end].find('`') {
        at += next;
        let run = text[at..].len() - text[at..].trim_start_matches('`').len();
        at += run;
        if run == size {
            return at;
        }
    }
    size
}

fn find_ignoring_case(text: &str, what: &str) -> Option<usize> {
    text.as_bytes().windows(what.len()).position(|w| w.eq_ignore_ascii_case(what.as_bytes()))
}

#[cfg(test)]
mod tests {
    use crate::markdown::{MESSAGES, to_html};

    fn html(text: &str) -> String {
        to_html(text, MESSAGES)
    }

    #[test]
    fn comments_are_removed_whole() {
        assert_eq!(html("a <!-- x --> b"), "<p>a  b</p>\n");
        assert_eq!(html("a\n\n<!--\none\n\n*two* <b>\n-->\n\nb"), "<p>a</p>\n<p>b</p>\n");
        assert_eq!(html("a <!-- one\n\ntwo --> b"), "<p>a  b</p>\n");
        assert_eq!(html("a\n<!-- x -->\nb"), "<p>a</p>\n<p>b</p>\n");
        assert_eq!(html("<!-- x --> after *it*"), "<p>after <em>it</em></p>\n");
        assert_eq!(html("a<!---->b<!-->c"), "<p>abc</p>\n");
        assert_eq!(html("<!-- <style>p{color:red}</style> --> x"), "<p>x</p>\n");
        // Inside a block, without ending it.
        assert_eq!(html("<div>\n    <!-- x\n y -->\n*a*\n</div>"), "<div>\n*a*\n</div>");
    }

    #[test]
    fn unclosed_or_written_out_comments_are_text() {
        assert_eq!(html("a\n\n<!-- x\n\nb"), "<p>a</p>\n<p>&lt;!-- x</p>\n<p>b</p>\n");
        assert!(html("`<!-- x -->`").contains("&lt;!-- x --&gt;"));
        assert!(html("``a ` <!-- x -->``").contains("&lt;!-- x --&gt;"));
        assert!(html("```html\n<!-- x -->\n<style>p{}</style>\n```\nb").contains("&lt;!-- x --&gt;"));
        assert!(!html("```html\n<style>p{a:b}</style>\n```").contains("<style>"));
        assert!(html("\\<!-- x -->").contains("&lt;!-- x"));
        assert_eq!(html("```\na\n```\n<!-- x -->\nb").matches("<p>b</p>").count(), 1);
    }

    #[test]
    fn tags_over_several_lines() {
        assert_eq!(
            html("<div\n  style=\"color: red\"\n  title=\"t\">\nhi\n</div>"),
            "<div style=\"color: red\" title=\"t\">\nhi\n</div>"
        );
    }

    #[test]
    fn made_up_tags_hold_markdown() {
        assert_eq!(html("<status>\nHP: *1*\nMP: 2\n</status>"), "<p>HP: <em>1</em><br />\nMP: 2</p>\n");
        // Only what's written as a tag.
        assert!(html("<you, me> hi").contains("&lt;you, me&gt;"));
        assert!(html("<https://a.b/c>").contains("href=\"https://a.b/c\""));
    }

    #[test]
    fn markdown_after_and_inside_blocks() {
        assert_eq!(html("<div>*a*</div>\n*b*"), "<div>*a*</div>\n<p><em>b</em></p>\n");
        assert_eq!(html("<div>a</div> *b*"), "<div>a</div>\n<p><em>b</em></p>\n");
        assert_eq!(html("<div>\n<div>a</div>\n*b*\n</div>"), "<div>\n<div>a</div>\n*b*\n</div>");
        let out = html("<details><summary>**S**</summary>\nbody *x*\n</details>\n*after*");
        assert!(out.contains("<summary><strong>S</strong></summary>\nbody <em>x</em>"), "{out}");
        assert!(out.ends_with("<p><em>after</em></p>\n"), "{out}");
        assert!(html("<center>**a**</center>").contains("<center><strong>a</strong></center>"));
        assert!(html("<details>\n\n*a*\n\n</details>").contains("<p><em>a</em></p>"));
        // Not part of the list before it.
        assert!(html("- a\n<details><summary>S</summary>b</details>").contains("</ul>\n<p><details>"));
    }

    #[test]
    fn indented_html_is_not_code() {
        let out = html("<div>\n    <b>a</b>\n\n    <i>b</i>\n    </div>");
        assert!(out.contains("<i>b</i>") && !out.contains("codeblock"), "{out}");
        assert!(html("    code").contains("codeblock"));
    }
}
