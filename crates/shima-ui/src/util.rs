//! Small helpers shared by pages.

use leptos::prelude::*;
use wasm_bindgen::JsCast;

thread_local! {
    static CLOCK: std::cell::OnceCell<ArcRwSignal<f64>> = const { std::cell::OnceCell::new() };
}

/// The time now (ms), ticking every 20 seconds: read inside a reactive
/// closure, it keeps "5 min ago" and the like up to date. Reference-counted,
/// not owned by whichever component first asked for it (which would dispose
/// of it when it goes).
pub fn clock() -> ArcRwSignal<f64> {
    CLOCK.with(|c| {
        c.get_or_init(|| {
            let now = ArcRwSignal::new(js_sys::Date::now());
            let ticking = now.clone();
            let tick =
                wasm_bindgen::closure::Closure::<dyn FnMut()>::new(move || ticking.set(js_sys::Date::now()));
            let _ = window().set_interval_with_callback_and_timeout_and_arguments_0(
                tick.as_ref().unchecked_ref(),
                20_000,
            );
            tick.forget();
            now
        })
        .clone()
    })
}

/// A Unix time in milliseconds as a JavaScript number. Times are far below
/// 2^53, where f64 stops being exact.
#[allow(clippy::cast_precision_loss)]
pub fn ms_to_js(ms: u64) -> f64 {
    ms as f64
}

/// A JavaScript time (or other non-negative count) as whole milliseconds.
/// Negative or NaN values become 0.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn js_to_ms(js: f64) -> u64 {
    js as u64
}

/// A date and time, for tooltips.
pub fn when(ms: u64) -> String {
    let date = js_sys::Date::new(&ms_to_js(ms).into());
    date.to_locale_string("default", &js_sys::Object::new()).into()
}

/// "just now", "5 min ago", "3 h ago", "2 days ago", or a date. Live (see
/// [`clock`]) when read in a reactive closure.
pub fn ago(ms: u64) -> String {
    let now = clock().get();
    let secs = js_to_ms((now - ms_to_js(ms)) / 1000.0);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86_400 => format!("{} h ago", secs / 3600),
        86_400..604_800 => match secs / 86_400 {
            1 => "yesterday".into(),
            n => format!("{n} days ago"),
        },
        _ => {
            let date = js_sys::Date::new(&ms_to_js(ms).into());
            date.to_locale_date_string("default", &js_sys::Object::new()).into()
        }
    }
}

/// True on touch-first devices, where Enter should insert a newline.
pub fn coarse_pointer() -> bool {
    window().match_media("(pointer: coarse)").ok().flatten().is_some_and(|m| m.matches())
}

/// A phone-sized screen (where the side panel is a sheet over the page).
/// Matches the stylesheet's `max-width: 600px`.
pub fn narrow_screen() -> bool {
    window().match_media("(max-width: 600px)").ok().flatten().is_some_and(|m| m.matches())
}

/// The first file chosen in an `<input type="file">` change event.
pub fn chosen_file(ev: &leptos::ev::Event) -> Option<web_sys::File> {
    let input = ev.target()?.dyn_into::<web_sys::HtmlInputElement>().ok()?;
    let file = input.files()?.get(0);
    // Let the same file be picked again later.
    input.set_value("");
    file
}

/// The first letter of a name, for avatar placeholders.
pub fn initial(name: &str) -> String {
    name.chars().next().map_or_else(|| "?".into(), |c| c.to_uppercase().collect())
}

pub fn confirm(message: &str) -> bool {
    window().confirm_with_message(message).unwrap_or(false)
}

/// Copy text to the clipboard. Over plain HTTP (a phone on the LAN) the
/// Clipboard API isn't available, so fall back to a hidden textarea.
pub fn copy_text(text: &str) -> bool {
    let window = window();
    if window.is_secure_context() {
        let _ = window.navigator().clipboard().write_text(text);
        return true;
    }
    let document = document();
    let Ok(area) = document.create_element("textarea") else { return false };
    let Ok(area) = area.dyn_into::<web_sys::HtmlTextAreaElement>() else { return false };
    area.set_value(text);
    let _ = area.set_attribute("style", "position:fixed;top:0;left:0;opacity:0");
    let Some(body) = document.body() else { return false };
    let _ = body.append_child(&area);
    area.select();
    let ok = document
        .dyn_ref::<web_sys::HtmlDocument>()
        .and_then(|d| d.exec_command("copy").ok())
        .unwrap_or(false);
    area.remove();
    ok
}

/// A random id for something made in the browser before the server sees it.
pub fn new_id() -> uuid::Uuid {
    let random = || js_to_ms(js_sys::Math::random() * 9_007_199_254_740_992.0);
    let mut b = [0u8; 16];
    b[..8].copy_from_slice(&random().to_le_bytes());
    b[8..].copy_from_slice(&random().to_le_bytes());
    uuid::Builder::from_random_bytes(b).into_uuid()
}

/// Size a textarea to its text. Its CSS `max-height` caps it (it scrolls
/// inside beyond that) and `min-height` keeps it from collapsing. The list
/// it's in keeps its scroll position, so measuring doesn't make it jump.
pub fn fit_textarea(el: &web_sys::HtmlTextAreaElement) {
    use wasm_bindgen::JsCast;
    let scroller =
        el.closest(".messages, .page").ok().flatten().and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok());
    let kept = scroller.as_ref().map(web_sys::HtmlElement::scroll_top);
    let style = web_sys::HtmlElement::style(el);
    let _ = style.set_property("height", "auto");
    let border = el.offset_height() - el.client_height();
    let _ = style.set_property("height", &format!("{}px", el.scroll_height() + border));
    if let (Some(s), Some(top)) = (scroller, kept) {
        s.set_scroll_top(top);
    }
}

/// "1 message", "3 messages". `word` is the singular; `-y` becomes `-ies`.
pub fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else if let Some(stem) = word.strip_suffix('y') {
        format!("{n} {stem}ies")
    } else {
        format!("{n} {word}s")
    }
}
