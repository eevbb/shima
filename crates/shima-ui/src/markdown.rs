//! Message text to HTML. Links and images may only use web URLs, and raw
//! HTML is limited to an allowlist of formatting tags (`<mark>`, `<sub>`,
//! `<details>`...) without attributes other than `title`: anything else is
//! shown as text. So a message can't run script or restyle the page.
//!
//! On top of markdown: text "in quotes" is wrapped in `<span class="quote">`
//! (dialogue in roleplay), and fenced code blocks are highlighted and get a
//! Copy button (handled by [`install_copy_buttons`]).

use std::fmt::Write as _;

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, TextMergeStream, html};
use wasm_bindgen::JsCast;

use crate::highlight::{escape, highlight};

fn safe_url(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    match lower.split_once(':') {
        // Relative links have no scheme (a colon after a / or ? isn't one).
        Some((scheme, _)) if !scheme.contains(['/', '?', '#']) => {
            matches!(scheme, "http" | "https" | "mailto")
        }
        _ => true,
    }
}

const QUOTE_OPEN: &str = "<span class=\"quote\">";
const QUOTE_CLOSE: &str = "</span>";

/// Tracks dialogue quotes across a block. A quote span never contains a tag
/// boundary: it's closed before any tag and reopened after, so the HTML
/// stays well-formed even when *emphasis* starts inside a quote.
#[derive(Default)]
struct Quotes {
    open: bool,
}

impl Quotes {
    /// Split text at quote marks into HTML (escaped text plus quote spans).
    fn text(&mut self, text: &str, out: &mut Vec<Event<'static>>) {
        let mut html = String::new();
        if self.open {
            html.push_str(QUOTE_OPEN);
        }
        let mut chunk_start = 0;
        for (i, c) in text.char_indices() {
            let (opens, closes) = match c {
                '"' => (!self.open, self.open),
                '“' => (!self.open, false),
                '”' => (false, self.open),
                _ => (false, false),
            };
            if opens {
                html.push_str(&escape(&text[chunk_start..i]));
                html.push_str(QUOTE_OPEN);
                chunk_start = i;
                self.open = true;
            } else if closes {
                let end = i + c.len_utf8();
                html.push_str(&escape(&text[chunk_start..end]));
                html.push_str(QUOTE_CLOSE);
                chunk_start = end;
                self.open = false;
            }
        }
        html.push_str(&escape(&text[chunk_start..]));
        if self.open {
            html.push_str(QUOTE_CLOSE);
        }
        out.push(Event::InlineHtml(html.into()));
    }

    /// Around a tag inside a quote: close the span before, reopen after.
    fn tag(&mut self, event: Event<'static>, block_end: bool, out: &mut Vec<Event<'static>>) {
        // Spans are closed at the end of each text event already; reopen after the tag.
        out.push(event);
        if block_end {
            self.open = false;
        }
    }
}

/// Formatting tags a message may use. Only `title` (and `open` on
/// `<details>`) survive as attributes.
const ALLOWED_TAGS: &[&str] = &[
    "abbr",
    "b",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "br",
    "center",
    "cite",
    "code",
    "dd",
    "del",
    "details",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "ins",
    "kbd",
    "li",
    "mark",
    "ol",
    "p",
    "pre",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "small",
    "span",
    "strike",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "tt",
    "u",
    "ul",
    "var",
    "wbr",
];
const VOID_TAGS: &[&str] = &["br", "hr", "wbr"];

/// A tag found in raw HTML.
#[derive(Debug, PartialEq)]
struct RawTag {
    name: String,
    closing: bool,
    attrs: Vec<(String, String)>,
}

/// Parse the tag at the start of `s` (which starts with `<`): the tag and
/// its length, or `None` if it isn't one.
fn parse_tag(s: &str) -> Option<(RawTag, usize)> {
    let b = s.as_bytes();
    let mut i = 1;
    let closing = b.get(i) == Some(&b'/');
    if closing {
        i += 1;
    }
    let name_start = i;
    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'-') {
        i += 1;
    }
    if i == name_start || !b[name_start].is_ascii_alphabetic() {
        return None;
    }
    let name = s[name_start..i].to_ascii_lowercase();
    let mut attrs = Vec::new();
    loop {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        match b.get(i)? {
            b'>' => return Some((RawTag { name, closing, attrs }, i + 1)),
            b'/' if b.get(i + 1) == Some(&b'>') => return Some((RawTag { name, closing, attrs }, i + 2)),
            b'/' => {
                i += 1;
                continue;
            }
            _ => {}
        }
        let attr_start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/') {
            i += 1;
        }
        let attr = s[attr_start..i].to_ascii_lowercase();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = String::new();
        if b.get(i) == Some(&b'=') {
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if let q @ (b'"' | b'\'') = b.get(i)? {
                let end = i + 1 + s[i + 1..].find(*q as char)?;
                s[i + 1..end].clone_into(&mut value);
                i = end + 1;
            } else {
                let start = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                    i += 1;
                }
                s[start..i].clone_into(&mut value);
            }
        }
        if !attr.is_empty() {
            attrs.push((attr, value));
        }
    }
}

/// Raw HTML in a message: allowed tags pass (balanced, attributes
/// stripped), everything else is shown as text.
#[derive(Default)]
struct RawHtml {
    open: Vec<String>,
}

impl RawHtml {
    fn push(&mut self, raw: &str, quotes: &mut Quotes, out: &mut Vec<Event<'static>>) {
        let mut rest = raw;
        while !rest.is_empty() {
            let Some(lt) = rest.find('<') else {
                quotes.text(rest, out);
                break;
            };
            if lt > 0 {
                quotes.text(&rest[..lt], out);
            }
            let tail = &rest[lt..];
            if let Some(comment) = tail.strip_prefix("<!--") {
                rest = comment.find("-->").map_or("", |end| &comment[end + 3..]);
                continue;
            }
            if let Some((tag, len)) = parse_tag(tail) {
                match self.allow(&tag) {
                    Some(html) if !html.is_empty() => out.push(Event::InlineHtml(html.into())),
                    Some(_) => {}
                    None => quotes.text(&tail[..len], out),
                }
                rest = &tail[len..];
            } else {
                quotes.text("<", out);
                rest = &tail[1..];
            }
        }
    }

    /// The HTML to emit for an allowed tag (empty for a stray closing tag);
    /// `None` if the tag isn't allowed.
    fn allow(&mut self, tag: &RawTag) -> Option<String> {
        let name = *ALLOWED_TAGS.iter().find(|t| **t == tag.name)?;
        if tag.closing {
            let Some(pos) = self.open.iter().rposition(|t| t == name) else { return Some(String::new()) };
            return Some(self.open.drain(pos..).rev().fold(String::new(), |mut out, t| {
                let _ = write!(out, "</{t}>");
                out
            }));
        }
        let mut html = format!("<{name}");
        for (attr, value) in &tag.attrs {
            match attr.as_str() {
                "title" => {
                    let _ = write!(html, " title=\"{}\"", escape(value));
                }
                "open" if name == "details" => html.push_str(" open"),
                _ => {}
            }
        }
        if VOID_TAGS.contains(&name) {
            html.push_str(" />");
        } else {
            html.push('>');
            self.open.push(name.to_owned());
        }
        Some(html)
    }

    /// Close whatever the message left open.
    fn finish(self, out: &mut Vec<Event<'static>>) {
        let close = self.open.iter().rev().fold(String::new(), |mut out, t| {
            let _ = write!(out, "</{t}>");
            out
        });
        if !close.is_empty() {
            out.push(Event::InlineHtml(close.into()));
        }
    }
}

/// `:fire:` becomes 🔥 (GitHub's shortcodes). Anything else between colons
/// (`10:30:00`, `:not_an_emoji:`) is left as it is.
fn shortcodes(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(':') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(':') {
        let after = &rest[start + 1..];
        let len = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-')))
            .unwrap_or(after.len());
        let emoji = (len > 0 && after[len..].starts_with(':'))
            .then(|| emojis::get_by_shortcode(&after[..len]))
            .flatten();
        if let Some(emoji) = emoji {
            out.push_str(&rest[..start]);
            out.push_str(emoji.as_str());
            rest = &after[len + 1..];
        } else {
            // Not a shortcode: keep the colon, and look again from the next one.
            out.push_str(&rest[..=start]);
            rest = after;
        }
    }
    out.push_str(rest);
    out.into()
}

fn code_block(lang: &str, code: &str) -> String {
    let label = if lang.is_empty() { "code" } else { lang };
    format!(
        "<div class=\"codeblock\"><div class=\"codeblock-head\"><span class=\"lang\">{}</span>\
         <button type=\"button\" class=\"secondary copy-code\">Copy</button></div>\
         <pre><code>{}</code></pre></div>",
        escape(label),
        highlight(code, lang)
    )
}

pub fn to_html(text: &str) -> String {
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut events: Vec<Event<'static>> = Vec::new();
    let mut quotes = Quotes::default();
    let mut raw = RawHtml::default();
    let mut code: Option<(String, String)> = None;
    // Merged, so a shortcode split across text events (`:thumbsup:`) is whole.
    for event in TextMergeStream::new(Parser::new_ext(text, options)) {
        if let Some((lang, body)) = &mut code {
            match event {
                Event::End(TagEnd::CodeBlock) => {
                    events.push(Event::Html(code_block(lang, body).into()));
                    code = None;
                }
                Event::Text(t) => body.push_str(&t),
                _ => {}
            }
            continue;
        }
        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or_default().to_owned()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                code = Some((lang, String::new()));
            }
            Event::Text(t) => quotes.text(&shortcodes(&t), &mut events),
            Event::Html(html) | Event::InlineHtml(html) => raw.push(&html, &mut quotes, &mut events),
            Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
                let dest_url = if safe_url(&dest_url) { dest_url } else { CowStr::Borrowed("#") };
                let tag = Tag::Link { link_type, dest_url, title, id }.into_static();
                quotes.tag(Event::Start(tag), false, &mut events);
            }
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                let dest_url = if safe_url(&dest_url) { dest_url } else { CowStr::Borrowed("") };
                let tag = Tag::Image { link_type, dest_url, title, id }.into_static();
                quotes.tag(Event::Start(tag), false, &mut events);
            }
            // A single newline is a line break in chat text, not a space.
            Event::SoftBreak => events.push(Event::HardBreak),
            Event::End(end) => {
                let block_end = matches!(
                    end,
                    TagEnd::Paragraph
                        | TagEnd::Heading(_)
                        | TagEnd::Item
                        | TagEnd::TableCell
                        | TagEnd::BlockQuote(_)
                );
                quotes.tag(Event::End(end), block_end, &mut events);
            }
            other => quotes.tag(other.into_static(), false, &mut events),
        }
    }
    raw.finish(&mut events);
    let mut out = String::with_capacity(text.len() * 3 / 2);
    html::push_html(&mut out, events.into_iter());
    out
}

/// One click handler for every code block's Copy button (they're in
/// `inner_html`, so they can't have their own).
pub fn install_copy_buttons() {
    let handle = leptos::prelude::window_event_listener(leptos::ev::click, |ev| {
        let Some(button) = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|el| el.closest(".copy-code").ok().flatten())
        else {
            return;
        };
        let Some(code) =
            button.closest(".codeblock").ok().flatten().and_then(|b| b.query_selector("code").ok().flatten())
        else {
            return;
        };
        let text = code.text_content().unwrap_or_default();
        let ok = crate::util::copy_text(&text);
        button.set_text_content(Some(if ok { "Copied" } else { "Couldn't copy" }));
        let button = button.clone();
        gloo_timers::callback::Timeout::new(1500, move || button.set_text_content(Some("Copy"))).forget();
    });
    // Lives as long as the page.
    std::mem::forget(handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_html_and_unsafe_links() {
        let html = to_html("a <script>alert(1)</script> *hi*\n[x](javascript:alert(1)) [y](https://a.b)");
        assert!(!html.contains("<script>"), "{html}");
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("<em>hi</em><br />"));
        assert!(html.contains(r##"<a href="#">x</a>"##));
        assert!(html.contains(r#"<a href="https://a.b">y</a>"#));
        assert!(!to_html("[x]( JavaScript:alert(1))").contains("avascript"));
    }

    #[test]
    fn emoji_shortcodes() {
        assert_eq!(shortcodes("hot :fire: :thumbsup:"), "hot 🔥 👍");
        assert_eq!(shortcodes("at 10:30:00, :nope_not_one:"), "at 10:30:00, :nope_not_one:");
        assert_eq!(shortcodes("::fire:"), ":🔥");
        assert!(to_html("`:fire:`").contains(":fire:"));
    }

    #[test]
    fn formatting_tags_pass_without_attributes() {
        let html = to_html(
            "H<sub>2</sub>O <mark style=\"x\" onclick=\"y\">hi</mark> <abbr title='a \"b\"'>c</abbr>",
        );
        assert!(html.contains("H<sub>2</sub>O <mark>hi</mark>"), "{html}");
        assert!(html.contains("<abbr title=\"a &quot;b&quot;\">c</abbr>"), "{html}");
        // Not allowed: shown as text.
        let html = to_html("<img src=x onerror=alert(1)> <iframe>x</iframe>");
        assert!(
            html.contains("&lt;img") && html.contains("&lt;iframe&gt;") && !html.contains("<img"),
            "{html}"
        );
        // Unclosed tags are closed; stray closing tags dropped; comments removed.
        let html = to_html("<details><summary>s</summary>\n\nbody");
        assert!(html.trim_end().ends_with("</details>"), "{html}");
        assert_eq!(to_html("a</mark>b<!-- hidden -->c"), "<p>abc</p>\n");
        assert!(to_html("a<br>b").contains("a<br />b"));
        assert!(to_html("1 < 2 and <3").contains("1 &lt; 2 and &lt;3"));
    }

    #[test]
    fn quotes_are_wrapped_without_breaking_tags() {
        let html = to_html("She said \"hi *there*, you\" and left.");
        assert_eq!(
            html,
            "<p>She said <span class=\"quote\">&quot;hi </span><em><span class=\"quote\">there</span></em>\
             <span class=\"quote\">, you&quot;</span> and left.</p>\n"
        );
        // An unclosed quote ends with its paragraph.
        let html = to_html("\"open\n\nnext");
        assert!(html.ends_with("<p>next</p>\n"), "{html}");
        assert!(to_html("“curly” text").contains("<span class=\"quote\">“curly”</span>"));
    }

    #[test]
    fn code_blocks_are_highlighted_with_a_copy_button() {
        let html = to_html("```rust\nfn x() {}\n```");
        assert!(html.contains("class=\"lang\">rust</span>"), "{html}");
        assert!(html.contains("copy-code"));
        assert!(html.contains("<span class=\"hl-kw\">fn</span>"));
        // Quotes in code aren't dialogue.
        assert!(!to_html("```\n\"a\"\n```").contains("class=\"quote\""));
    }
}
