//! Message text to HTML. Links and images may only use web URLs. Raw HTML
//! is about what SillyTavern allows: formatting, layout, links, pictures,
//! video and sound, with their plain attributes; `class` (prefixed, as
//! there: `custom-x`, so it can't take the app's own classes) and `style`
//! (without script or unsafe `url()`). `<style>` blocks only reach message
//! text (see [`css_scope`](crate::css_scope)). Tags it doesn't know
//! (`<thinking>`) are left out and what's in them shown, as there; tags that
//! could run or load something (`<script>`, `<iframe>`, forms) are shown as
//! text. So a message can't run script or restyle the rest of the page
//! (and the stylesheet keeps what it positions inside it).
//!
//! Comments, `<style>` blocks and made-up tags are taken out before
//! markdown, see [`message_html`](crate::message_html).
//!
//! On top of markdown: text "in quotes" is wrapped in `<span class="quote">`
//! (dialogue in roleplay), and fenced code blocks are highlighted and get a
//! Copy button (handled by [`install_copy_buttons`]).

use std::fmt::Write as _;

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, TextMergeStream, html};
use wasm_bindgen::JsCast;

use crate::highlight::{escape, highlight};
use crate::message_html::MARK;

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

/// Tags a message may use, with the attributes in [`attr`].
const ALLOWED_TAGS: &[&str] = &[
    "a",
    "abbr",
    "address",
    "article",
    "aside",
    "audio",
    "b",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "br",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "dd",
    "del",
    "details",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "font",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "main",
    "mark",
    "meter",
    "nav",
    "ol",
    "p",
    "picture",
    "pre",
    "progress",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "section",
    "small",
    "source",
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
    "time",
    "tr",
    "track",
    "tt",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
];
const VOID_TAGS: &[&str] = &["br", "col", "hr", "img", "source", "track", "wbr"];

/// Tags that could run or load something, or take input: shown as text.
/// Others not allowed are ones a message made up (`<thinking>`): left out,
/// what's in them shown.
const SHOWN_AS_TEXT: &[&str] = &[
    "applet",
    "area",
    "base",
    "basefont",
    "button",
    "canvas",
    "datalist",
    "dialog",
    "embed",
    "fieldset",
    "form",
    "frame",
    "frameset",
    "iframe",
    "input",
    "keygen",
    "label",
    "legend",
    "link",
    "map",
    "math",
    "noembed",
    "noframes",
    "noscript",
    "object",
    "optgroup",
    "option",
    "output",
    "param",
    "plaintext",
    "portal",
    "script",
    "select",
    "slot",
    "style",
    "svg",
    "template",
    "textarea",
    "title",
    "xmp",
];

pub fn is_allowed_tag(name: &str) -> bool {
    ALLOWED_TAGS.contains(&name)
}

/// Whether a tag is left out and what's in it shown: one a message made up,
/// or a whole page's (`<html>`, `<body>`).
pub fn is_made_up_tag(name: &str) -> bool {
    !is_allowed_tag(name) && !SHOWN_AS_TEXT.contains(&name)
}

/// Whether `url` is a web address (absolute: a relative one would reach
/// this app), or for pictures, one inline.
fn web_url(url: &str, picture: bool) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://")
        || lower.starts_with("http://")
        || (picture && lower.starts_with("data:image/"))
}

/// An attribute of a tag, as it's kept (escaped, ` name="value"`), or
/// `None` if it isn't.
#[allow(clippy::match_same_arms)] // Grouped by what they're for.
fn attr(tag: &str, name: &str, value: &str) -> Option<String> {
    let kept = |v: &str| Some(format!(" {name}=\"{}\"", escape(v)));
    match (tag, name) {
        (_, "title" | "lang" | "dir" | "align" | "valign" | "width" | "height") => kept(value),
        (_, "class") => {
            let classes: Vec<String> = value
                .split_whitespace()
                .filter(|c| c.chars().all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_')))
                .map(|c| {
                    if c.starts_with(crate::css_scope::CLASS_PREFIX) {
                        c.to_owned()
                    } else {
                        format!("{}{c}", crate::css_scope::CLASS_PREFIX)
                    }
                })
                .collect();
            (!classes.is_empty()).then(|| format!(" class=\"{}\"", escape(&classes.join(" "))))
        }
        (_, "style") if crate::css_scope::safe_value(value) => kept(value),
        ("details", "open") => Some(" open".into()),
        ("a", "href") if web_url(value, false) || value.starts_with('#') => kept(value),
        ("img" | "video" | "audio" | "source" | "track", "src")
            if web_url(value, tag == "img" || tag == "source") =>
        {
            kept(value)
        }
        ("video", "poster") if web_url(value, true) => kept(value),
        ("video" | "audio", "loop" | "muted") => Some(format!(" {name}")),
        ("img", "alt") | ("source", "type" | "media") | ("track", "kind" | "label" | "srclang") => {
            kept(value)
        }
        ("font", "color" | "face" | "size") => kept(value),
        ("td" | "th", "colspan" | "rowspan") | ("col" | "colgroup", "span") => kept(value),
        ("table", "border" | "cellpadding" | "cellspacing") | (_, "bgcolor") => kept(value),
        ("ol", "start" | "type" | "reversed") | ("li", "value") => kept(value),
        ("meter" | "progress", "value" | "min" | "max" | "low" | "high" | "optimum") => kept(value),
        ("time", "datetime") | ("data", "value") => kept(value),
        _ => None,
    }
}

/// A tag found in raw HTML.
#[derive(Debug, PartialEq)]
pub struct RawTag {
    pub name: String,
    pub closing: bool,
    /// Their values with entities (`&amp;`) read.
    pub attrs: Vec<(String, String)>,
}

/// An attribute's value with its entities (`&amp;`, `&#38;`) read.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let len = rest[1..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '#'))
            .filter(|len| rest[1 + len..].starts_with(';'))
            .map_or(1, |len| len + 2);
        // Markdown knows them all.
        let read = Parser::new(&rest[..len]).find_map(|e| match e {
            Event::Text(t) => Some(t.into_string()),
            _ => None,
        });
        out.push_str(read.as_deref().unwrap_or(&rest[..len]));
        rest = &rest[len..];
    }
    out.push_str(rest);
    out
}

/// Parse the tag at the start of `s` (which starts with `<`): the tag and
/// its length, or `None` if it isn't one.
pub fn parse_tag(s: &str) -> Option<(RawTag, usize)> {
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
            attrs.push((attr, unescape(&value)));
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

    /// The HTML to emit for an allowed tag (empty for a stray closing tag,
    /// or a made-up one, left out); `None` if the tag is shown as text.
    fn allow(&mut self, tag: &RawTag) -> Option<String> {
        let Some(name) = ALLOWED_TAGS.iter().copied().find(|t| *t == tag.name) else {
            return is_made_up_tag(&tag.name).then(String::new);
        };
        if tag.closing {
            let Some(pos) = self.open.iter().rposition(|t| t == name) else { return Some(String::new()) };
            return Some(self.open.drain(pos..).rev().fold(String::new(), |mut out, t| {
                let _ = write!(out, "</{t}>");
                out
            }));
        }
        let mut html = format!("<{name}");
        for (name_, value) in &tag.attrs {
            if let Some(kept) = attr(name, name_, value) {
                html.push_str(&kept);
            }
        }
        match name {
            // Nothing to show without a picture.
            "img" if !html.contains(" src=") => return Some(String::new()),
            "img" => html.push_str(" loading=\"lazy\""),
            // Never playing on its own, and always with its controls.
            "video" | "audio" => html.push_str(" controls preload=\"metadata\""),
            "a" => html.push_str(" target=\"_blank\" rel=\"noopener noreferrer\""),
            _ => {}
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

/// Where a message's `<style>` blocks reach: every message's text, as in
/// SillyTavern.
pub const MESSAGES: &str = ".msg .text";

/// A message's text as HTML; its `<style>` blocks reach what `scope`
/// selects (see [`MESSAGES`]).
pub fn to_html(text: &str, scope: &str) -> String {
    let (text, styles) = crate::message_html::prepare(text);
    let text = text.as_str();
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut events: Vec<Event<'static>> = Vec::new();
    let mut quotes = Quotes::default();
    let mut raw = RawHtml::default();
    let mut code: Option<(String, String)> = None;
    // Indented lines inside an HTML element: HTML, not code.
    let mut indented_html = false;
    // Merged, so a shortcode split across text events (`:thumbsup:`) is whole.
    for event in TextMergeStream::new(Parser::new_ext(text, options)) {
        if indented_html {
            match event {
                Event::End(TagEnd::CodeBlock) => indented_html = false,
                Event::Text(t) => raw.push(&t, &mut quotes, &mut events),
                _ => {}
            }
            continue;
        }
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
            Event::Start(Tag::CodeBlock(CodeBlockKind::Indented)) if !raw.open.is_empty() => {
                indented_html = true;
            }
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
            // After these the line has ended already.
            Event::SoftBreak if ends_line(events.last()) => events.push(Event::SoftBreak),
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
    for css in styles {
        let css = crate::css_scope::scope_css(&css, scope);
        if !css.is_empty() {
            let _ = write!(out, "<style>{css}</style>");
        }
    }
    html::push_html(&mut out, events.into_iter());
    out.replace(MARK, "")
}

/// Whether what was just written is a tag that's a block, so a line break
/// after it would leave an empty line.
fn ends_line(last: Option<&Event>) -> bool {
    let Some(Event::InlineHtml(html)) = last else { return false };
    ["<details", "</summary>", "<center", "<hr"].iter().any(|tag| html.starts_with(tag))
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
        let html =
            to_html("a <script>alert(1)</script> *hi*\n[x](javascript:alert(1)) [y](https://a.b)", MESSAGES);
        assert!(!html.contains("<script>"), "{html}");
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("<em>hi</em><br />"));
        assert!(html.contains(r##"<a href="#">x</a>"##));
        assert!(html.contains(r#"<a href="https://a.b">y</a>"#));
        assert!(!to_html("[x]( JavaScript:alert(1))", MESSAGES).contains("avascript"));
    }

    #[test]
    fn emoji_shortcodes() {
        assert_eq!(shortcodes("hot :fire: :thumbsup:"), "hot 🔥 👍");
        assert_eq!(shortcodes("at 10:30:00, :nope_not_one:"), "at 10:30:00, :nope_not_one:");
        assert_eq!(shortcodes("::fire:"), ":🔥");
        assert!(to_html("`:fire:`", MESSAGES).contains(":fire:"));
    }

    #[test]
    fn tags_pass_with_their_plain_attributes() {
        let html = to_html(
            "H<sub>2</sub>O <mark style=\"color: red\" onclick=\"y\">hi</mark> <abbr title='a \"b\"'>c</abbr>",
            MESSAGES,
        );
        assert!(html.contains("H<sub>2</sub>O <mark style=\"color: red\">hi</mark>"), "{html}");
        assert!(html.contains("<abbr title=\"a &quot;b&quot;\">c</abbr>"), "{html}");
        // Classes can't be the app's own.
        let html = to_html("<div class=\"box modal custom-ok\">x</div>", MESSAGES);
        assert!(html.contains("<div class=\"custom-box custom-modal custom-ok\">"), "{html}");
        // Styles without script or unsafe links.
        assert!(!to_html("<p style=\"background: url(javascript:x)\">x</p>", MESSAGES).contains("style"));
        let html =
            to_html("<font color=\"red\" face=\"serif\">x</font> <td colspan=2 onmouseover=x>", MESSAGES);
        assert!(html.contains("<font color=\"red\" face=\"serif\">x</font>"), "{html}");
    }

    #[test]
    fn links_pictures_and_media_only_from_the_web() {
        let html = to_html("<a href=\"https://a.b\">x</a> <a href=\"javascript:alert(1)\">y</a>", MESSAGES);
        assert!(
            html.contains("<a href=\"https://a.b\" target=\"_blank\" rel=\"noopener noreferrer\">x</a>"),
            "{html}"
        );
        assert!(html.contains("<a target=\"_blank\" rel=\"noopener noreferrer\">y</a>"), "{html}");
        let html = to_html("<img src=\"https://a.b/c.png\" alt=\"c\" onerror=\"x\">", MESSAGES);
        assert!(html.contains("<img src=\"https://a.b/c.png\" alt=\"c\" loading=\"lazy\" />"), "{html}");
        // A picture from this app (or nowhere) isn't one.
        assert!(!to_html("<img src=\"/api/x\"> <img src=x onerror=alert(1)>", MESSAGES).contains("<img"));
        let html = to_html("<video src=\"https://a.b/v.mp4\" autoplay loop></video>", MESSAGES);
        assert!(
            html.contains("<video src=\"https://a.b/v.mp4\" loop controls preload=\"metadata\"></video>"),
            "{html}"
        );
    }

    #[test]
    fn entities_in_attributes_are_read_once() {
        let html = to_html("<a href=\"https://a.b/?x=1&amp;y=2&z\" title=\"&quot;&#65;\">x</a>", MESSAGES);
        assert!(html.contains("href=\"https://a.b/?x=1&amp;y=2&amp;z\" title=\"&quot;A\""), "{html}");
        // Nor do they hide what isn't allowed.
        assert!(!to_html("<p style=\"background: &#117;rl(/api/x)\">x</p>", MESSAGES).contains("style"));
        assert!(!to_html("<a href=\"&#106;avascript:x\">x</a>", MESSAGES).contains("href"));
    }

    #[test]
    fn made_up_tags_are_left_out_and_unsafe_ones_shown() {
        assert_eq!(to_html("<thinking>hmm</thinking> ok", MESSAGES), "<p>hmm ok</p>\n");
        let html = to_html("<iframe src=\"https://a.b\">x</iframe> <script>alert(1)</script>", MESSAGES);
        assert!(
            html.contains("&lt;iframe") && html.contains("&lt;script&gt;") && !html.contains("<iframe"),
            "{html}"
        );
        // Unclosed tags are closed; stray closing tags dropped; comments removed.
        let html = to_html("<details><summary>s</summary>\n\nbody", MESSAGES);
        assert!(html.trim_end().ends_with("</details>"), "{html}");
        assert_eq!(to_html("a</mark>b<!-- hidden -->c", MESSAGES), "<p>abc</p>\n");
        assert!(to_html("a<br>b", MESSAGES).contains("a<br />b"));
        assert!(to_html("1 < 2 and <3", MESSAGES).contains("1 &lt; 2 and &lt;3"));
    }

    #[test]
    fn style_blocks_reach_only_message_text() {
        let html = to_html(
            "<style>\n.big { font-size: 2em }\np { color: red }\n</style>\n\n<p class=\"big\">Hi</p>",
            MESSAGES,
        );
        assert!(
            html.starts_with("<style>.msg .text .custom-big{font-size: 2em}.msg .text p{color: red}</style>"),
            "{html}"
        );
        assert!(html.contains("<p class=\"custom-big\">Hi</p>"), "{html}");
        assert!(!html.contains("font-size: 2em }"), "markdown doesn't see the CSS: {html}");
        // Not a style tag.
        assert!(to_html("<styles>x", MESSAGES).contains('x'));
    }

    #[test]
    fn quotes_are_wrapped_without_breaking_tags() {
        let html = to_html("She said \"hi *there*, you\" and left.", MESSAGES);
        assert_eq!(
            html,
            "<p>She said <span class=\"quote\">&quot;hi </span><em><span class=\"quote\">there</span></em>\
             <span class=\"quote\">, you&quot;</span> and left.</p>\n"
        );
        // An unclosed quote ends with its paragraph.
        let html = to_html("\"open\n\nnext", MESSAGES);
        assert!(html.ends_with("<p>next</p>\n"), "{html}");
        assert!(to_html("“curly” text", MESSAGES).contains("<span class=\"quote\">“curly”</span>"));
    }

    #[test]
    fn code_blocks_are_highlighted_with_a_copy_button() {
        let html = to_html("```rust\nfn x() {}\n```", MESSAGES);
        assert!(html.contains("class=\"lang\">rust</span>"), "{html}");
        assert!(html.contains("copy-code"));
        assert!(html.contains("<span class=\"hl-kw\">fn</span>"));
        // Quotes in code aren't dialogue.
        assert!(!to_html("```\n\"a\"\n```", MESSAGES).contains("class=\"quote\""));
    }
}
