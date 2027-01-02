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

/// Keeps the scroll of the page `root` is in for its address: coming back
/// to the same address (going back, a link back) finds it scrolled as it
/// was left. For the session, in memory.
pub fn keep_scroll<E>(root: NodeRef<E>)
where
    E: leptos::html::ElementType,
    E::Output: JsCast + Clone + 'static,
{
    thread_local! {
        static SCROLLS: std::cell::RefCell<std::collections::HashMap<String, i32>> = std::cell::RefCell::default();
    }
    let address = || {
        let l = window().location();
        format!("{}{}", l.pathname().unwrap_or_default(), l.search().unwrap_or_default())
    };
    let scroller = move || scroller_of(&root.get_untracked()?.unchecked_into());
    let listener =
        StoredValue::new_local(None::<(web_sys::Element, wasm_bindgen::closure::Closure<dyn FnMut()>)>);
    // While it's being put back: what it scrolls through then isn't kept.
    let restoring = StoredValue::new(false);
    let attach = move || {
        // Not if it's gone already, or done.
        if listener.try_with_value(Option::is_none) != Some(true) {
            return true;
        }
        let Some(el) = scroller() else { return false };
        // Back where it was. What's below may still be loading, so the page
        // may not reach that far yet: keep at it for a moment.
        if let Some(top) = SCROLLS.with(|s| s.borrow().get(&address()).copied()) {
            restoring.set_value(true);
            scroll_back(el.clone(), top, restoring, js_sys::Date::now() + 3000.0);
        }
        let watched = el.clone();
        let save = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(move || {
            if restoring.try_get_value() == Some(false) {
                let top = watched.scroll_top();
                SCROLLS.with(|s| s.borrow_mut().insert(address(), top));
            }
        });
        let _ = el.add_event_listener_with_callback("scroll", save.as_ref().unchecked_ref());
        listener.set_value(Some((el, save)));
        true
    };
    // Once it's in the page: a view may be built some frames before it's put
    // there, and until then it has no scrolling ancestor.
    Effect::new(move |_| {
        if root.get().is_some() {
            when_attached(attach, 120);
        }
    });
    // Someone scrolling takes over from putting it back.
    let stop = move || restoring.set_value(false);
    let inputs = [
        window_event_listener(leptos::ev::wheel, move |_| stop()),
        window_event_listener(leptos::ev::touchstart, move |_| stop()),
        window_event_listener(leptos::ev::keydown, move |_| stop()),
        window_event_listener(leptos::ev::pointerdown, move |_| stop()),
    ];
    on_cleanup(move || {
        for input in inputs {
            input.remove();
        }
        if let Some(Some((el, save))) = listener.try_update_value(Option::take) {
            let _ = el.remove_event_listener_with_callback("scroll", save.as_ref().unchecked_ref());
        }
    });
}

/// The nearest ancestor of `el` that scrolls (the page, the side panel, a
/// dialog).
pub fn scroller_of(el: &web_sys::Element) -> Option<web_sys::Element> {
    let mut at = el.parent_element();
    while let Some(e) = at {
        let style = window().get_computed_style(&e).ok().flatten()?;
        if matches!(style.get_property_value("overflow-y").ok().as_deref(), Some("auto" | "scroll")) {
            return Some(e);
        }
        at = e.parent_element();
    }
    None
}

/// Runs `attach` each frame until it's done (returns true), at most
/// `frames` times.
fn when_attached(attach: impl Fn() -> bool + Copy + 'static, frames: u32) {
    request_animation_frame(move || {
        if !attach() && frames > 1 {
            when_attached(attach, frames - 1);
        }
    });
}

/// Scrolls `el` to `top`, each frame until it gets there, the deadline
/// passes, or `restoring` is called off (someone scrolled, or it's gone).
fn scroll_back(el: web_sys::Element, top: i32, restoring: StoredValue<bool>, until: f64) {
    if restoring.try_get_value() != Some(true) {
        return;
    }
    el.set_scroll_top(top);
    if el.scroll_top() == top || js_sys::Date::now() > until {
        restoring.set_value(false);
    } else {
        request_animation_frame(move || scroll_back(el, top, restoring, until));
    }
}

/// Too narrow for two columns: the side panel is a sheet over the page.
/// Matches the stylesheet's `max-width: 800px` for `.side-panel`.
pub fn narrow_screen() -> bool {
    window().match_media("(max-width: 800px)").ok().flatten().is_some_and(|m| m.matches())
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

/// What this browser keeps under `key` (its local storage), if anything.
pub fn stored(key: &str) -> Option<String> {
    window().local_storage().ok().flatten()?.get_item(key).ok().flatten()
}

/// Keeps `value` under `key` in this browser (its local storage).
pub fn store(key: &str, value: &str) {
    if let Ok(Some(s)) = window().local_storage() {
        let _ = s.set_item(key, value);
    }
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
/// it's in, or the messages it's under, keep their scroll position, so
/// measuring doesn't make them jump.
pub fn fit_textarea(el: &web_sys::HtmlTextAreaElement) {
    use wasm_bindgen::JsCast;
    let around = |selector| el.closest(selector).ok().flatten();
    // The chat's first: it's in a `.page` too, which isn't what scrolls there.
    let scroller = around(".chat")
        .and_then(|chat| chat.query_selector(".messages").ok().flatten())
        .or_else(|| around(".page"))
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok());
    let kept = scroller.as_ref().map(scroll_top);
    let style = web_sys::HtmlElement::style(el);
    let _ = style.set_property("height", "auto");
    let border = el.offset_height() - el.client_height();
    let _ = style.set_property("height", &format!("{}px", el.scroll_height() + border));
    // Only if it moved: setting it ends a smooth scroll that's going.
    if let (Some(s), Some(top)) = (scroller, kept)
        && (scroll_top(&s) - top).abs() > 0.01
    {
        set_scroll_top(&s, top);
    }
}

/// An element's scroll position, with the fraction that web-sys drops
/// (screens scaled to 125%, phones).
pub fn scroll_top(el: &web_sys::HtmlElement) -> f64 {
    js_sys::Reflect::get(el, &"scrollTop".into())
        .ok()
        .and_then(|top| top.as_f64())
        .unwrap_or_else(|| f64::from(el.scroll_top()))
}

/// Scroll an element to `top` at once.
pub fn set_scroll_top(el: &web_sys::HtmlElement, top: f64) {
    let _ = js_sys::Reflect::set(el, &"scrollTop".into(), &top.into());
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
