//! Back goes back. Each history entry is numbered in its `history.state`
//! as it's made, so a Back button knows whether the page before is one of
//! the app's: then it goes there, as the browser's Back would; otherwise
//! (the page was opened directly) it goes to the page's parent.
//!
//! The numbers are set by wrapping `pushState` and `replaceState`: the
//! router calls them at its own moment, which an effect can't follow.

use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen(inline_js = r#"
const KEY = "shimaEntry";
const numberOf = (state) => (state && typeof state[KEY] === "number" ? state[KEY] : null);
const numbered = (state, n) => {
    const s = state && typeof state === "object" ? { ...state } : {};
    s[KEY] = n;
    return s;
};
export function number_entries() {
    const h = window.history;
    const push = h.pushState.bind(h);
    const replace = h.replaceState.bind(h);
    if (numberOf(h.state) === null) replace(numbered(h.state, 0), "");
    h.pushState = (state, title, url) => push(numbered(state, (numberOf(h.state) ?? 0) + 1), title, url);
    h.replaceState = (state, title, url) => replace(numbered(state, numberOf(h.state) ?? 0), title, url);
}
export function entry_number() {
    return numberOf(window.history.state) ?? 0;
}
"#)]
extern "C" {
    fn number_entries();
    fn entry_number() -> f64;
}

/// Start numbering entries: before the router makes any.
pub fn install() {
    number_entries();
}

/// Whether the entry before this one is the app's.
pub fn can_go_back() -> bool {
    entry_number() > 0.0
}

/// The browser's Back.
pub fn go_back() {
    if let Ok(h) = leptos::prelude::window().history() {
        let _ = h.back();
    }
}
