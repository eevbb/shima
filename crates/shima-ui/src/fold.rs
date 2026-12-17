//! Foldouts fold open and shut: `<details>` (all of them, by one listener)
//! and [`Fold`]. Heights are animated from code, measured, so it works in
//! every browser (CSS can't move to or from `auto` in all of them).

use leptos::html;
use leptos::prelude::*;
use std::time::Duration;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::HtmlElement;

/// How long folding takes.
const FOLD_MS: u64 = 200;

/// Whether foldouts move: not for those who want less motion, nor while
/// dragging (where things are is where they'll go).
fn folds_move() -> bool {
    let reduced =
        window().match_media("(prefers-reduced-motion: reduce)").ok().flatten().is_some_and(|m| m.matches());
    let dragging = document().body().is_some_and(|b| b.class_list().contains("dragging"));
    !reduced && !dragging
}

/// `el`'s height with nothing cut off: its content's and its borders.
fn full_height(el: &HtmlElement) -> i32 {
    el.scroll_height() + el.offset_height() - el.client_height()
}

/// Moves `el`'s height from `from` to `to` (px), fading from `fade.0` to
/// `fade.1` if given, then calls `done`, its own height again. A later
/// slide of the same element takes over (the earlier one's `done` isn't
/// called).
fn slide(el: &HtmlElement, from: i32, to: i32, fade: Option<(f64, f64)>, done: impl FnOnce() + 'static) {
    let style = el.style();
    let turn = el.get_attribute("data-slide").and_then(|n| n.parse::<u32>().ok()).unwrap_or(0) + 1;
    let _ = el.set_attribute("data-slide", &turn.to_string());
    let _ = style.set_property("transition", "none");
    let _ = style.set_property("overflow", "clip");
    let _ = style.set_property("height", &format!("{from}px"));
    if let Some((start, _)) = fade {
        let _ = style.set_property("opacity", &start.to_string());
    }
    // Laid out where it starts, then moving to where it ends.
    let _ = el.offset_height();
    let _ = style.set_property("transition", &format!("height {FOLD_MS}ms ease, opacity {FOLD_MS}ms ease"));
    let _ = style.set_property("height", &format!("{to}px"));
    if let Some((_, end)) = fade {
        let _ = style.set_property("opacity", &end.to_string());
    }
    let el = el.clone();
    set_timeout(
        move || {
            if el.get_attribute("data-slide").as_deref() != Some(&turn.to_string()) {
                return;
            }
            let _ = el.remove_attribute("data-slide");
            let style = el.style();
            for p in ["transition", "overflow", "height", "opacity"] {
                let _ = style.remove_property(p);
            }
            done();
        },
        Duration::from_millis(FOLD_MS),
    );
}

/// Every `<details>` (but menus) folds open and shut when its summary is
/// clicked (or pressed: that's a click too).
pub fn install_details() {
    let on_click = Closure::<dyn Fn(web_sys::MouseEvent)>::new(|ev: web_sys::MouseEvent| {
        let Some(target) = ev.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) else { return };
        let Ok(Some(summary)) = target.closest("summary") else { return };
        // Links and buttons in a summary are their own.
        if target.closest("a, button, input, select, textarea").ok().flatten().is_some() {
            return;
        }
        let Some(details) =
            summary.parent_element().and_then(|p| p.dyn_into::<web_sys::HtmlDetailsElement>().ok())
        else {
            return;
        };
        if details.class_list().contains("menu") || !folds_move() {
            return;
        }
        ev.prevent_default();
        let el: &HtmlElement = &details;
        let from = el.offset_height();
        let shutting = details.open() && el.get_attribute("data-shutting").is_none();
        if shutting {
            // Its height shut: measured (no paint in between).
            details.set_open(false);
            let to = el.offset_height();
            details.set_open(true);
            let _ = el.set_attribute("data-shutting", "");
            let d = details.clone();
            slide(el, from, to, None, move || {
                let _ = d.remove_attribute("data-shutting");
                d.set_open(false);
            });
        } else {
            // Opening, or open again while still shutting.
            let _ = el.remove_attribute("data-shutting");
            details.set_open(true);
            let _ = el.style().remove_property("height");
            let to = full_height(el);
            slide(el, from, to, None, || {});
        }
    });
    let _ = document().add_event_listener_with_callback("click", on_click.as_ref().unchecked_ref());
    on_click.forget();
}

/// Its children while `open`, folding open and shut: made when it opens,
/// and kept while it folds shut.
#[component]
pub fn Fold(#[prop(into)] open: Signal<bool>, children: ChildrenFn) -> impl IntoView {
    let shown = RwSignal::new(open.get_untracked());
    let fold = NodeRef::<html::Div>::new();
    // Made by opening (not there from the start): it folds open.
    let unfold = StoredValue::new(false);
    Effect::new(move |was: Option<bool>| {
        let now = open.get();
        if was.is_none() || was == Some(now) {
            return now;
        }
        // Still there (shutting, or open): its element.
        let el = shown.get_untracked().then(|| fold.get_untracked()).flatten();
        match (now, el) {
            (true, Some(el)) if folds_move() => {
                // Open again while still shutting.
                let to = full_height(&el);
                slide(&el, el.offset_height(), to, Some((1.0, 1.0)), || {});
            }
            (true, _) => {
                unfold.set_value(folds_move());
                shown.set(true);
            }
            (false, Some(el)) if folds_move() => {
                slide(&el, el.offset_height(), 0, Some((1.0, 0.0)), move || {
                    if !open.get_untracked() {
                        shown.set(false);
                    }
                });
            }
            (false, _) => shown.set(false),
        }
        now
    });
    // Once made, from nothing to as tall as it is.
    Effect::new(move |_| {
        if let Some(el) = fold.get()
            && unfold.get_value()
        {
            unfold.set_value(false);
            let to = full_height(&el);
            slide(&el, 0, to, Some((0.0, 1.0)), || {});
        }
    });
    view! {
        {move || shown.get().then(|| {
            let children = children.clone();
            view! { <div class="fold" node_ref=fold>{children()}</div> }
        })}
    }
}
