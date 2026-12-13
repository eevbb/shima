//! Message text to HTML. Raw HTML in messages is shown as text, and links
//! and images may only use web URLs, so a message can't run script.
//!
//! On top of markdown: text "in quotes" is wrapped in `<span class="quote">`
//! (dialogue in roleplay), and fenced code blocks are highlighted and get a
//! Copy button (handled by [`install_copy_buttons`]).

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options, Parser, Tag, TagEnd, html};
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
    let mut code: Option<(String, String)> = None;
    for event in Parser::new_ext(text, options) {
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
            Event::Text(t) => quotes.text(&t, &mut events),
            // Raw HTML is shown as text.
            Event::Html(raw) | Event::InlineHtml(raw) => quotes.text(&raw, &mut events),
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
