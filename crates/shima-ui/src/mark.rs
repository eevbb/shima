//! shima's mark: in the sidebar, and as the page's icon, in the theme's
//! accent and text colors. (`favicon.svg` is the same, for before the app
//! has loaded; `shima-server/icon/icon.svg` is it on a tile, for the program.)

use leptos::prelude::*;

/// One of its four strokes.
const SHAPE: &str = "M35 0H283A35 35 0 0 1 283 70H55C48 80 38 88 22 92C29 84 31 76 30 69A35 35 0 0 1 35 0Z";
const VIEW_BOX: &str = "-6.5 0 382 382";

/// Its strokes: whether each is in the accent color (else the text's), and
/// where it goes.
const STROKES: [(bool, &str); 4] = [
    (true, ""),
    (false, "translate(369 96) scale(-1 1)"),
    (true, "translate(0 193)"),
    (false, "translate(369 290) scale(-1 1)"),
];

/// The mark, colored by the stylesheet (`.mark .accent`, `.mark .text`).
#[component]
pub fn Mark() -> impl IntoView {
    view! {
        <svg class="mark" viewBox=VIEW_BOX aria-hidden="true">
            {STROKES.map(|(accent, transform)| view! {
                <path class=if accent { "accent" } else { "text" } d=SHAPE transform=transform />
            })}
        </svg>
    }
}

/// The mark as an SVG file in these colors.
fn svg(accent: &str, text: &str) -> String {
    use std::fmt::Write as _;
    let mut out = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{VIEW_BOX}">"#);
    for (a, transform) in STROKES {
        let fill = if a { accent } else { text };
        let _ = write!(out, r#"<path fill="{fill}" d="{SHAPE}" transform="{transform}"/>"#);
    }
    out + "</svg>"
}

/// Make the page's icon the mark in these colors.
pub fn set_icon(accent: &str, text: &str) {
    let Ok(Some(link)) = document().query_selector("link[rel=icon]") else { return };
    let url = format!("data:image/svg+xml,{}", js_sys::encode_uri_component(&svg(accent, text)));
    // The built page checks the file's hash, which this isn't.
    let _ = link.remove_attribute("integrity");
    let _ = link.set_attribute("href", &url);
}
