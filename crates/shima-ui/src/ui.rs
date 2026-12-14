//! Shared building blocks, so every page gets the same spacing, icons and
//! controls. Pages compose these instead of styling their own versions:
//!
//! - [`PageHeader`]: the title row at the top of a page (back link, title, actions).
//! - [`Icon`]: SVG icons, centered in their button whatever the font.
//! - [`Info`]: an (i) button that explains a setting in a dialog.
//! - [`Combobox`]: a text input with a searchable list of suggestions.

use leptos::prelude::*;

/// The icon set (24×24, stroked).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ic {
    Back,
    Forward,
    Close,
    Edit,
    Branch,
    Copy,
    Download,
    Up,
    Down,
    Grip,
    Info,
    Check,
    Refresh,
    Trash,
    Continue,
    Chats,
    Characters,
    Presets,
    Lorebooks,
    Settings,
}

impl Ic {
    fn path(self) -> &'static str {
        match self {
            Ic::Back => "M15 18l-6-6 6-6",
            Ic::Forward => "M9 18l6-6-6-6",
            Ic::Close => "M18 6L6 18M6 6l12 12",
            Ic::Edit => "M12 20h9M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4z",
            Ic::Branch => {
                "M6 3v12M18 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM18 9a9 9 0 0 1-9 9"
            }
            Ic::Copy => "M9 9h11v11H9zM5 15H4V4h11v1",
            Ic::Download => "M12 3v12M7 10l5 5 5-5M5 21h14",
            Ic::Up => "M12 19V5M5 12l7-7 7 7",
            Ic::Down => "M12 5v14M19 12l-7 7-7-7",
            Ic::Grip => "M9 6h.01M15 6h.01M9 12h.01M15 12h.01M9 18h.01M15 18h.01",
            Ic::Info => "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20zM12 16v-5M12 8h.01",
            Ic::Check => "M20 6L9 17l-5-5",
            Ic::Refresh => "M21 12a9 9 0 1 1-2.64-6.36L21 8M21 3v5h-5",
            Ic::Trash => "M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6",
            Ic::Continue => "M5 12h14M13 5l7 7-7 7",
            Ic::Chats => "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z",
            Ic::Characters => "M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2M12 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8z",
            Ic::Presets => "M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6",
            Ic::Lorebooks => {
                "M4 19.5A2.5 2.5 0 0 1 6.5 17H20M6.5 2H20v20H6.5A2.5 2.5 0 0 1 4 19.5v-15A2.5 2.5 0 0 1 6.5 2z"
            }
            Ic::Settings => {
                "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"
            }
        }
    }
}

#[component]
pub fn Icon(icon: Ic) -> impl IntoView {
    let width = if icon == Ic::Grip { "3" } else { "2" };
    view! {
        <svg class="ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width=width
            stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d=icon.path() />
        </svg>
    }
}

/// The buttons on the right of a [`PageHeader`].
#[slot]
pub struct Actions {
    children: ChildrenFn,
}

/// The top row of a page: an optional back link, the title (or anything in
/// its place), and `<Actions slot>` on the right.
#[component]
pub fn PageHeader(
    #[prop(optional, into)] back: Option<String>,
    #[prop(optional)] actions: Option<Actions>,
    children: Children,
) -> impl IntoView {
    view! {
        <header class="page-head">
            {back.map(|href| view! { <a class="icon" href=href title="Back"><Icon icon=Ic::Back /></a> })}
            <div class="page-title">{children()}</div>
            {actions.map(|a| view! { <div class="page-actions">{(a.children)()}</div> })}
        </header>
    }
}

/// "Saved." / an error / "Unsaved changes", next to an editor's Save button.
#[component]
pub fn SaveStatus(
    status: RwSignal<Option<Result<&'static str, String>>>,
    dirty: RwSignal<bool>,
) -> impl IntoView {
    move || match status.get() {
        Some(Ok(m)) => view! { <span class="ok small">{m}</span> }.into_any(),
        Some(Err(e)) => view! { <span class="error small">{e}</span> }.into_any(),
        None if dirty.get() => view! { <span class="muted small">"Unsaved changes"</span> }.into_any(),
        None => ().into_any(),
    }
}

/// An (i) button that opens a dialog explaining a setting. `text` is plain
/// text; blank lines separate paragraphs.
#[component]
pub fn Info(#[prop(into)] title: String, text: &'static str) -> impl IntoView {
    let open = RwSignal::new(false);
    let title = StoredValue::new(title);
    view! {
        <button
            type="button"
            class="info"
            title=format!("About {}", title.get_value())
            aria-label=format!("About {}", title.get_value())
            on:click=move |ev| {
                ev.prevent_default();
                ev.stop_propagation();
                open.set(true);
            }
        >
            <Icon icon=Ic::Info />
        </button>
        {move || open.get().then(|| view! {
            <Modal title=title.get_value() on_close=move || open.set(false)>
                {text.split("\n\n").map(|p| view! { <p>{p.trim().to_owned()}</p> }).collect_view()}
            </Modal>
        })}
    }
}

/// A centered dialog over a dimmed page. Closes on the ✕, a click outside, or Escape.
#[component]
pub fn Modal(
    #[prop(into)] title: String,
    on_close: impl Fn() + Copy + Send + Sync + 'static,
    children: Children,
) -> impl IntoView {
    let handle = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape" {
            on_close();
        }
    });
    on_cleanup(move || handle.remove());
    view! {
        <div class="modal-backdrop" on:click=move |_| on_close()>
            <div class="modal card" role="dialog" aria-modal="true" on:click=|ev| ev.stop_propagation()>
                <div class="row">
                    <h2 class="grow">{title}</h2>
                    <button type="button" class="icon" title="Close" on:click=move |_| on_close()>
                        <Icon icon=Ic::Close />
                    </button>
                </div>
                <div class="modal-body stack">{children()}</div>
            </div>
        </div>
    }
}

/// One form field: a label row (text, optional (i) explanation and badge),
/// the control (`children`), then an optional hint under it.
///
/// Put fields that sit side by side in a `<div class="fields">`: it's a
/// grid whose rows are shared by every field in them (CSS subgrid), so the
/// controls line up whatever the length of each label or hint.
#[component]
pub fn Field(
    #[prop(into)] label: String,
    #[prop(optional)] info: Option<&'static str>,
    #[prop(optional, into)] hint: Option<Signal<String>>,
    /// Shown after the label, e.g. a tag.
    #[prop(optional, into)]
    badge: Option<ViewFn>,
    /// Extra classes: `wide` spans every column of a `.fields` grid.
    #[prop(optional)]
    class: &'static str,
    children: Children,
) -> impl IntoView {
    let explain = info.map(|text| view! { <Info title=label.clone() text /> });
    let hint = hint.map(|h| {
        move || h.with(|t| (!t.is_empty()).then(|| view! { <span class="hint">{t.clone()}</span> }))
    });
    view! {
        <label class=format!("field {class}")>
            <span class="field-head">
                <span class="field-label">{label}{explain}</span>
                {badge.map(|b| b.run())}
            </span>
            {children()}
            {hint}
        </label>
    }
}

/// The label text of a form field, with an optional (i) explanation.
#[component]
pub fn FieldLabel(#[prop(into)] text: String, #[prop(optional)] info: Option<&'static str>) -> impl IntoView {
    let explain = info.map(|info| view! { <Info title=text.clone() text=info /> });
    view! { <span class="field-label">{text}{explain}</span> }
}

/// How well `query` matches `text` as a subsequence (case-insensitive):
/// `None` if it doesn't; higher is better (runs of letters and word starts count most).
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    let query: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if query.is_empty() {
        return Some(0);
    }
    let text: Vec<char> = text.to_lowercase().chars().collect();
    let (mut qi, mut score, mut run, mut prev) = (0, 0, 0, None::<char>);
    for (i, c) in text.iter().enumerate() {
        if qi < query.len() && *c == query[qi] {
            run += 1;
            score += 1 + run * 2;
            if i == 0 || prev.is_some_and(|p| !p.is_alphanumeric()) {
                score += 6;
            }
            qi += 1;
        } else {
            run = 0;
        }
        prev = Some(*c);
    }
    (qi == query.len()).then_some(score - text.len() as i32 / 8)
}

/// One suggestion in a [`Combobox`].
#[derive(Debug, Clone, PartialEq)]
pub struct ComboOption {
    pub value: String,
    pub label: Option<String>,
}

/// A text input with a dropdown of suggestions, searched as you type. Any
/// text is allowed; the option equal to it is shown ticked.
#[component]
pub fn Combobox(
    value: RwSignal<String>,
    #[prop(into)] options: Signal<Vec<ComboOption>>,
    /// Called when the list opens (e.g. to fetch options).
    #[prop(optional)]
    on_open: Option<Callback<()>>,
    /// Shown in the list when there are no options.
    #[prop(optional, into)]
    empty: Option<Signal<String>>,
    #[prop(optional, into)] placeholder: String,
) -> impl IntoView {
    let open = RwSignal::new(false);
    // What's typed since the list opened (the list isn't filtered by the old value).
    let query = RwSignal::new(String::new());
    let highlight = RwSignal::new(None::<usize>);
    let shown = Memo::new(move |_| {
        let q = query.get();
        let mut list: Vec<(i32, ComboOption)> = options
            .get()
            .into_iter()
            .filter_map(|o| {
                let best = [Some(o.value.as_str()), o.label.as_deref()]
                    .into_iter()
                    .flatten()
                    .filter_map(|t| fuzzy_score(&q, t))
                    .max()?;
                Some((best, o))
            })
            .collect();
        if !q.trim().is_empty() {
            list.sort_by_key(|(score, _)| -score);
        }
        list.into_iter().map(|(_, o)| o).take(200).collect::<Vec<_>>()
    });
    let show = move || {
        if !open.get_untracked() {
            query.set(String::new());
            highlight.set(None);
            open.set(true);
            if let Some(cb) = on_open {
                cb.run(());
            }
        }
    };
    let choose = move |v: String| {
        value.set(v);
        open.set(false);
    };
    let on_keydown = move |ev: leptos::ev::KeyboardEvent| {
        let len = shown.with_untracked(Vec::len);
        match ev.key().as_str() {
            "ArrowDown" | "ArrowUp" => {
                ev.prevent_default();
                if !open.get_untracked() {
                    show();
                    return;
                }
                if len == 0 {
                    return;
                }
                let down = ev.key() == "ArrowDown";
                highlight.update(|h| {
                    *h = Some(match *h {
                        None if down => 0,
                        None => len - 1,
                        Some(i) if down => (i + 1) % len,
                        Some(i) => (i + len - 1) % len,
                    })
                });
            }
            "Enter" if open.get_untracked() => {
                if let Some(i) = highlight.get_untracked() {
                    ev.prevent_default();
                    if let Some(o) = shown.with_untracked(|s| s.get(i).cloned()) {
                        choose(o.value);
                    }
                } else {
                    open.set(false);
                }
            }
            "Escape" if open.get_untracked() => {
                ev.prevent_default();
                open.set(false);
            }
            "Tab" => open.set(false),
            _ => {}
        }
    };

    view! {
        <div class="combobox">
            <input
                class="mono"
                prop:value=value
                placeholder=placeholder
                autocapitalize="none"
                autocomplete="off"
                spellcheck="false"
                role="combobox"
                aria-expanded=move || open.get().to_string()
                on:focus=move |_| show()
                on:click=move |_| show()
                on:blur=move |_| open.set(false)
                on:keydown=on_keydown
                on:input=move |ev| {
                    let v = event_target_value(&ev);
                    value.set(v.clone());
                    query.set(v);
                    highlight.set(None);
                    open.set(true);
                }
            />
            <span class="combobox-chevron" aria-hidden="true"><Icon icon=Ic::Down /></span>
            {move || open.get().then(|| view! {
                // Keep focus in the input while clicking the list.
                <ul class="combobox-list" role="listbox" on:pointerdown=|ev| ev.prevent_default()>
                    {move || {
                        let list = shown.get();
                        if list.is_empty() {
                            let text = empty.map(|e| e.get()).unwrap_or_else(|| "No matches; your text is used as is.".into());
                            return view! { <li class="combobox-empty">{text}</li> }.into_any();
                        }
                        let current = value.get();
                        list.into_iter().enumerate().map(|(i, o)| {
                            let checked = o.value == current;
                            let v = o.value.clone();
                            view! {
                                <li
                                    role="option"
                                    aria-selected=checked.to_string()
                                    class:highlight=move || highlight.get() == Some(i)
                                    on:click=move |_| choose(v.clone())
                                >
                                    <span class="check" class:on=checked>{checked.then(|| view! { <Icon icon=Ic::Check /> })}</span>
                                    <span class="grow clamp mono">{o.value.clone()}</span>
                                    {o.label.filter(|l| *l != o.value).map(|l| view! { <span class="muted small clamp">{l}</span> })}
                                </li>
                            }
                        }).collect_view().into_any()
                    }}
                </ul>
            })}
        </div>
    }
}

/// A text input for a value that isn't a string (a number, a list of
/// keywords...), bound to where the value lives.
///
/// Editors in shima never render inputs from a snapshot: text inputs read
/// the live value (`prop:value=move || ...`) and write it back on input.
/// Parsed values can't do that directly (typing "0." would snap back to
/// "0", "a, " to "a"), so this keeps the typed text and resyncs it only
/// when the value changes to something the text doesn't mean (a save that
/// clamped it, a reset...). `parse` returns `Err` for text that isn't a
/// valid value; the field is then marked invalid.
#[component]
pub fn ParsedInput<T>(
    #[prop(into)] value: Signal<T>,
    format: fn(&T) -> String,
    parse: fn(&str) -> Result<T, ()>,
    on_change: impl Fn(T) + Copy + Send + Sync + 'static,
    #[prop(optional, into)] placeholder: String,
    #[prop(optional, into)] disabled: Signal<bool>,
    #[prop(optional)] class: &'static str,
    #[prop(optional)] inputmode: Option<&'static str>,
) -> impl IntoView
where
    T: PartialEq + Clone + Send + Sync + 'static,
{
    let text = RwSignal::new(value.with_untracked(format));
    let invalid = RwSignal::new(false);
    Effect::new(move |_| {
        let v = value.get();
        let typed = text.with_untracked(|t| parse(t));
        if typed.as_ref().ok() != Some(&v) {
            text.set(format(&v));
            invalid.set(false);
        }
    });
    view! {
        <input
            class=class
            inputmode=inputmode
            placeholder=placeholder
            prop:value=text
            class:invalid=invalid
            disabled=disabled
            on:input=move |ev| {
                let t = event_target_value(&ev);
                text.set(t.clone());
                match parse(&t) {
                    Ok(v) => {
                        invalid.set(false);
                        on_change(v);
                    }
                    Err(()) => invalid.set(true),
                }
            }
        />
    }
}

/// A [`ParsedInput`] for numbers (see [`num`] for `format` and `parse`).
#[component]
pub fn NumberField<T>(
    #[prop(into)] value: Signal<T>,
    format: fn(&T) -> String,
    parse: fn(&str) -> Result<T, ()>,
    on_change: impl Fn(T) + Copy + Send + Sync + 'static,
    #[prop(optional, into)] placeholder: String,
    #[prop(optional, into)] disabled: Signal<bool>,
    #[prop(optional)] class: &'static str,
) -> impl IntoView
where
    T: PartialEq + Clone + Send + Sync + 'static,
{
    view! { <ParsedInput value format parse on_change placeholder disabled class inputmode="decimal" /> }
}

/// Parsers and formatters for [`NumberField`].
pub mod num {
    pub fn req<T: std::str::FromStr>(s: &str) -> Result<T, ()> {
        s.trim().parse().map_err(|_| ())
    }
    pub fn opt<T: std::str::FromStr>(s: &str) -> Result<Option<T>, ()> {
        match s.trim() {
            "" => Ok(None),
            s => s.parse().map(Some).map_err(|_| ()),
        }
    }
    pub fn show<T: ToString>(v: &T) -> String {
        v.to_string()
    }
    pub fn show_opt<T: ToString>(v: &Option<T>) -> String {
        v.as_ref().map(ToString::to_string).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_prefers_word_starts_and_runs() {
        assert!(fuzzy_score("g4o", "gpt-4o").is_some());
        assert!(fuzzy_score("xyz", "gpt-4o").is_none());
        assert_eq!(fuzzy_score("", "anything"), Some(0));
        let sonnet = fuzzy_score("sonnet", "claude-sonnet-5-5").unwrap();
        let scattered = fuzzy_score("sonnet", "some-other-nonsense-net").unwrap();
        assert!(sonnet > scattered);
    }
}
