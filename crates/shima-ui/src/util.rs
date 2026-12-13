//! Small helpers shared by pages.

use leptos::prelude::*;
use wasm_bindgen::JsCast;

/// "just now", "5 min ago", "3 h ago", "2 days ago", or a date.
pub fn ago(ms: u64) -> String {
    let now = js_sys::Date::now();
    let secs = ((now - ms as f64) / 1000.0).max(0.0) as u64;
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86_400 => format!("{} h ago", secs / 3600),
        86_400..604_800 => match secs / 86_400 {
            1 => "yesterday".into(),
            n => format!("{n} days ago"),
        },
        _ => {
            let date = js_sys::Date::new(&(ms as f64).into());
            date.to_locale_date_string("default", &js_sys::Object::new()).into()
        }
    }
}

/// True on touch-first devices, where Enter should insert a newline.
pub fn coarse_pointer() -> bool {
    window().match_media("(pointer: coarse)").ok().flatten().is_some_and(|m| m.matches())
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
    name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into())
}

pub fn confirm(message: &str) -> bool {
    window().confirm_with_message(message).unwrap_or(false)
}
