//! Our own dialogs, in place of the browser's `confirm()` and `alert()`:
//! they look like the rest of the app and don't block the page.
//!
//! [`confirm`] and [`notify`] can be called from anywhere, an event handler
//! or after an `await`; the one [`Dialogs`] host shows them.

use std::cell::RefCell;

use leptos::html;
use leptos::prelude::*;

use crate::panel::Here;

/// The button that says yes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Yes {
    /// Something that can't be taken back, like deleting.
    Danger(&'static str),
    Plain(&'static str),
}

#[derive(Debug, Clone)]
struct Ask {
    message: String,
    /// `None` for a notice, which only has OK.
    yes: Option<Yes>,
}

thread_local! {
    static ASKING: ArcRwSignal<Option<Ask>> = ArcRwSignal::new(None);
    /// What yes does, for the dialog shown.
    static ON_YES: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

fn show(ask: Ask, on_yes: Option<Box<dyn FnOnce()>>) {
    ON_YES.with(|c| *c.borrow_mut() = on_yes);
    ASKING.with(|s| s.set(Some(ask)));
}

/// Asks `message`, a question; `on_yes` runs if the answer is yes.
pub fn confirm(message: impl Into<String>, yes: Yes, on_yes: impl FnOnce() + 'static) {
    show(Ask { message: message.into(), yes: Some(yes) }, Some(Box::new(on_yes)));
}

/// Tells `message`, with an OK button.
pub fn notify(message: impl Into<String>) {
    show(Ask { message: message.into(), yes: None }, None);
}

/// Closes the dialog; `answer` says whether yes was picked.
fn close(answer: bool) {
    let on_yes = ON_YES.with(|c| c.borrow_mut().take());
    ASKING.with(|s| s.set(None));
    if answer && let Some(f) = on_yes {
        f();
    }
}

/// Shows the dialog asked for, if any. Moving to another page closes it,
/// as a no: what it asked about may not be on the page any more.
#[component]
pub fn Dialogs() -> impl IntoView {
    let asking = ASKING.with(Clone::clone);
    let here = Here::new();
    Effect::new(move |first: Option<()>| {
        here.get();
        if first.is_some() {
            close(false);
        }
    });
    let handle = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape" && ASKING.with(|s| s.with_untracked(Option::is_some)) {
            close(false);
        }
    });
    on_cleanup(move || handle.remove());
    move || asking.get().map(|ask| view! { <Dialog ask /> })
}

#[component]
fn Dialog(ask: Ask) -> impl IntoView {
    let button = NodeRef::<html::Button>::new();
    // The answer most likely wanted, ready for Enter.
    Effect::new(move |_| {
        if let Some(b) = button.get() {
            let _ = b.focus();
        }
    });
    let message = ask.message;
    let label = match ask.yes {
        Some(Yes::Danger(l) | Yes::Plain(l)) => l,
        None => "OK",
    };
    let danger = matches!(ask.yes, Some(Yes::Danger(_)));
    let asking = ask.yes.is_some();
    view! {
        <leptos::portal::Portal>
            <div class="modal-backdrop" on:click=move |_| close(false)>
                <div
                    class="modal card dialog"
                    role="alertdialog"
                    aria-modal="true"
                    aria-label=message.clone()
                    on:click=|ev| ev.stop_propagation()
                >
                    <p>{message.clone()}</p>
                    <div class="dialog-buttons">
                        {asking.then(|| view! {
                            <button type="button" class="secondary" on:click=move |_| close(false)>"Cancel"</button>
                        })}
                        <button type="button" class:danger=danger node_ref=button on:click=move |_| close(asking)>
                            {label}
                        </button>
                    </div>
                </div>
            </div>
        </leptos::portal::Portal>
    }
}
