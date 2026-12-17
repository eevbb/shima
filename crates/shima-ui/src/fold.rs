//! Foldouts fold open and shut: `<details>` (all of them, by one listener)
//! and [`Fold`]. Heights are animated from code, measured each frame, so it
//! works in every browser (CSS can't move to or from `auto` in all of them)
//! and follows content still growing as it opens.

use leptos::html;
use leptos::prelude::*;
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

/// Where a slide goes.
#[derive(Clone, Copy)]
enum To {
    Height(i32),
    /// As tall as its content, measured each frame: it may still be
    /// growing (text boxes fit their text once shown).
    Content,
}

/// Moves `el`'s height from `from` (px) to `to`, fading from `fade.0` to
/// `fade.1` if given, then calls `done`, its own height again. A later
/// slide of the same element takes over (the earlier one's `done` isn't
/// called).
fn slide(el: &HtmlElement, from: i32, to: To, fade: Option<(f64, f64)>, done: impl FnOnce() + 'static) {
    let turn = el.get_attribute("data-slide").and_then(|n| n.parse::<u32>().ok()).unwrap_or(0) + 1;
    let _ = el.set_attribute("data-slide", &turn.to_string());
    let style = el.style();
    let _ = style.set_property("overflow", "clip");
    let _ = style.set_property("height", &format!("{from}px"));
    if let Some((start, _)) = fade {
        let _ = style.set_property("opacity", &start.to_string());
    }
    let step = Step { el: el.clone(), turn, start: js_sys::Date::now(), from: f64::from(from), to, fade };
    step.next(Box::new(done));
}

/// A slide under way.
struct Step {
    el: HtmlElement,
    turn: u32,
    start: f64,
    from: f64,
    to: To,
    fade: Option<(f64, f64)>,
}

impl Step {
    fn next(self, done: Box<dyn FnOnce()>) {
        request_animation_frame(move || {
            let el = &self.el;
            if el.get_attribute("data-slide").as_deref() != Some(&self.turn.to_string()) {
                return;
            }
            #[allow(clippy::cast_precision_loss)] // FOLD_MS is small
            let t = ((js_sys::Date::now() - self.start) / FOLD_MS as f64).min(1.0);
            // Easing out: quick, then settling.
            let eased = 1.0 - (1.0 - t).powi(3);
            let style = el.style();
            if t >= 1.0 {
                let _ = el.remove_attribute("data-slide");
                for p in ["overflow", "height", "opacity"] {
                    let _ = style.remove_property(p);
                }
                done();
                return;
            }
            let to = match self.to {
                To::Height(h) => f64::from(h),
                To::Content => f64::from(full_height(el)),
            };
            let _ = style.set_property("height", &format!("{:.1}px", self.from + (to - self.from) * eased));
            if let Some((a, b)) = self.fade {
                let _ = style.set_property("opacity", &format!("{:.3}", a + (b - a) * eased));
            }
            self.next(done);
        });
    }
}

/// Every `<details>` folds open and shut when its summary is clicked (or
/// pressed: that's a click too).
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
        if !folds_move() {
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
            slide(el, from, To::Height(to), None, move || {
                let _ = d.remove_attribute("data-shutting");
                d.set_open(false);
            });
        } else {
            // Opening, or open again while still shutting.
            let _ = el.remove_attribute("data-shutting");
            details.set_open(true);
            slide(el, from, To::Content, None, || {});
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
                slide(&el, el.offset_height(), To::Content, Some((1.0, 1.0)), || {});
            }
            (true, _) => {
                unfold.set_value(folds_move());
                shown.set(true);
            }
            (false, Some(el)) if folds_move() => {
                slide(&el, el.offset_height(), To::Height(0), Some((1.0, 0.0)), move || {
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
            slide(&el, 0, To::Content, Some((0.0, 1.0)), || {});
        }
    });
    view! {
        {move || shown.get().then(|| {
            let children = children.clone();
            view! { <div class="fold" node_ref=fold>{children()}</div> }
        })}
    }
}
