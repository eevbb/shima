//! Shared building blocks, so every page gets the same spacing, icons and
//! controls. Pages compose these instead of styling their own versions:
//!
//! - [`PageHeader`]: the title row at the top of a page (back link, title, actions).
//! - [`Icon`]: SVG icons, centered in their button whatever the font.
//! - [`Info`]: an (i) button that explains a setting in a dialog.
//! - [`Combobox`]: a text input with a list of suggestions beside it.
//! - [`SearchList`]: a dropdown with its own search box, for picking from long lists.

use leptos::html;
use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen::JsCast;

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
    Plus,
    Chevron,
    Document,
    UserCircle,
    /// An AI connection.
    Plug,
    /// A key in the keyring.
    Key,
    Eye,
    EyeOff,
    /// A menu of more actions.
    More,
    /// Post a message without a reply.
    Post,
    /// Send a message and ask for a reply.
    Send,
    /// Add a message above this one.
    InsertAbove,
    /// Opens the list of sections (on a phone).
    Menu,
    /// Collapses or expands the sidebar.
    Sidebar,
    /// A new swipe.
    Regenerate,
    Swipes,
    /// Delete one swipe: the stack of cards, the front one crossed out.
    DeleteSwipe,
    /// A regex script: `.*`.
    Regex,
    /// Lines of text, one longer: logs.
    Logs,
    Palette,
    /// Layouts: a page split in parts.
    Layout,
    /// Stopped by you.
    Stop,
    /// Stopped by a safety filter.
    Shield,
    /// Cut at a stop sequence.
    Scissors,
    /// Cut off at the reply length.
    Ruler,
    /// Summaries: lines that get shorter.
    Summary,
    /// Go back to how it was: an arrow turning back.
    Undo,
    /// Attach files.
    Paperclip,
    /// A file to download.
    File,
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
            Ic::Plus => "M12 5v14M5 12h14",
            Ic::Chevron => "M6 9l6 6 6-6",
            Ic::Plug => "M12 22v-5M9 8V2M15 8V2M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8z",
            Ic::Key => "M15.5 7.5l3 3L22 7l-3-3M21 2l-9.6 9.6M7.5 21a5.5 5.5 0 1 0 0-11 5.5 5.5 0 0 0 0 11z",
            Ic::Eye => "M2 12s3-7 10-7 10 7 10 7-3 7-10 7-10-7-10-7zM12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z",
            Ic::EyeOff => {
                "M9.9 9.9a3 3 0 1 0 4.2 4.2M10.7 5.1A10.4 10.4 0 0 1 12 5c7 0 10 7 10 7a13.2 13.2 0 0 1-1.7 2.7M6.6 6.6A13.5 13.5 0 0 0 2 12s3 7 10 7a9.7 9.7 0 0 0 5.4-1.6M2 2l20 20"
            }
            Ic::More => "M12 12h.01M19 12h.01M5 12h.01",
            Ic::Post => "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2zM12 7v6M9 10h6",
            Ic::Send => "M22 2L11 13M22 2l-7 20-4-9-9-4z",
            Ic::InsertAbove => "M12 3v7M8.5 6.5h7M4 14h16M4 19h16",
            Ic::Menu => "M4 6h16M4 12h16M4 18h16",
            Ic::Sidebar => "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM9 3v18",
            // Two arrows chasing round a circle.
            // A stack of cards.
            Ic::Swipes => {
                "M8 4h12a1 1 0 0 1 1 1v12M4 8h12a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V9a1 1 0 0 1 1-1z"
            }
            Ic::DeleteSwipe => {
                "M8 4h12a1 1 0 0 1 1 1v12M4 8h12a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V9a1 1 0 0 1 1-1zM7.5 11.5l5 5M12.5 11.5l-5 5"
            }
            Ic::Regenerate => {
                "M3 12a9 9 0 0 1 15.36-6.36L21 8M21 3v5h-5M21 12a9 9 0 0 1-15.36 6.36L3 16M3 21v-5h5"
            }
            Ic::Stop => "M7 7h10v10H7z",
            Ic::Shield => "M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z",
            Ic::Scissors => {
                "M6 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM20 4L8.12 15.88M14.47 14.48L20 20M8.12 8.12L12 12"
            }
            Ic::Summary => "M4 6h16M4 12h11M4 18h6",
            Ic::Undo => "M9 14l-5-5 5-5M4 9h10.5a5.5 5.5 0 010 11H11",
            Ic::Paperclip => {
                "M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48"
            }
            Ic::File => "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6",
            Ic::Ruler => {
                "M21.3 15.3a2.4 2.4 0 0 1 0 3.4l-2.6 2.6a2.4 2.4 0 0 1-3.4 0L2.7 8.7a2.41 2.41 0 0 1 0-3.4l2.6-2.6a2.41 2.41 0 0 1 3.4 0zM14.5 12.5l2-2M11.5 9.5l2-2M8.5 6.5l2-2M17.5 15.5l2-2"
            }
            Ic::Regex => "M17 3v10M12.67 5.5l8.66 5M12.67 10.5l8.66-5M4 16h4v4H4z",
            Ic::Logs => "M4 5h2M10 5h10M4 10h2M10 10h7M4 15h2M10 15h10M4 20h2M10 20h5",
            Ic::Layout => "M3 4h18v16H3zM3 9h18M9 9v11",
            Ic::Palette => {
                "M12 3a9 9 0 1 0 0 18c1 0 1.5-.7 1.5-1.5 0-.9-.6-1.3-.6-2.1 0-.9.7-1.6 1.6-1.6H16a5 5 0 0 0 5-5c0-4.3-4-7.8-9-7.8zM7.5 12h.01M9 7.5h.01M14.5 7h.01M17 11h.01"
            }
            Ic::Document => {
                "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8zM14 2v6h6M16 13H8M16 17H8M10 9H8"
            }
            Ic::UserCircle => {
                "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20zM12 13a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM6.2 18.8a7 7 0 0 1 11.6 0"
            }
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
    let width = match icon {
        Ic::Grip => "3",
        Ic::More => "3.5",
        _ => "2",
    };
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

/// The top row of a page: a back link, the title (or anything in
/// its place), and `<Actions slot>` on the right. In a chat's side panel it
/// ends with a button closing the panel.
#[component]
pub fn PageHeader(
    /// Where Back goes when the page before isn't the app's (it was opened
    /// directly); it may change while the page is open. By default, a
    /// section's own page goes to the section it's part of (nav.rs).
    #[prop(optional, into)]
    back: Option<Signal<String>>,
    /// Back closes part of this page (e.g. the character open beside the
    /// list) instead of going back a page: it always goes to `back`.
    #[prop(optional)]
    closes: bool,
    #[prop(optional)] actions: Option<Actions>,
    children: Children,
) -> impl IntoView {
    let links = crate::panel::links();
    let back = back.or_else(|| {
        let page = crate::panel::page_shown(&untrack(|| crate::panel::Here::new().get()));
        crate::nav::back_of(&page).map(|p| Signal::derive(move || p.to_owned()))
    });
    view! {
        <header class="page-head">
            // To the page before when it's the app's (see history.rs), else
            // to `back`.
            {back.map(|href| view! {
                <a
                    class="icon"
                    href=move || links.to(&href.get())
                    title="Back"
                    on:click=move |ev| if !closes && crate::history::can_go_back() {
                        ev.prevent_default();
                        crate::history::go_back();
                    }
                ><Icon icon=Ic::Back /></a>
            })}
            <div class="page-title">{children()}</div>
            {actions.map(|a| view! { <div class="page-actions">{(a.children)()}</div> })}
            {links.close().map(|href| view! {
                <a class="icon panel-close" href=href title="Close the panel"><Icon icon=Ic::Close /></a>
            })}
        </header>
    }
}

/// An (i) button that opens a dialog explaining a setting. `text` is plain
/// text; blank lines separate paragraphs.
///
/// Not a `<button>`: it often sits in a label, and a click on the label's
/// empty space goes to its first button or input, which should be the
/// field, not this.
#[component]
pub fn Info(#[prop(into)] title: String, text: &'static str) -> impl IntoView {
    let open = RwSignal::new(false);
    let title = StoredValue::new(title);
    view! {
        <span
            class="info"
            role="button"
            tabindex="0"
            aria-label=format!("About {}", title.get_value())
            on:click=move |ev| {
                ev.prevent_default();
                ev.stop_propagation();
                open.set(true);
            }
            on:keydown=move |ev| {
                if ev.key() == "Enter" || ev.key() == " " {
                    ev.prevent_default();
                    open.set(true);
                }
            }
        >
            <Icon icon=Ic::Info />
        </span>
        {move || open.get().then(|| view! {
            <Modal title=title.get_value() on_close=move || open.set(false)>
                {text.split("\n\n").map(info_paragraph).collect_view()}
            </Modal>
        })}
    }
}

/// A paragraph of an (i) explanation: lines starting with "- " are a list.
fn info_paragraph(text: &str) -> AnyView {
    let text = text.trim();
    if text.lines().all(|l| l.starts_with("- ")) {
        view! { <ul class="info-list">{text.lines().map(|l| view! { <li>{rich(&l[2..])}</li> }).collect_view()}</ul> }
            .into_any()
    } else {
        view! { <p>{rich(text)}</p> }.into_any()
    }
}

/// UI text, with `` `code` `` shown as code and `[text](https://…)` as a
/// link (opened in a new tab). Hints, (i) explanations and [`Hint`] go
/// through this.
pub fn rich(text: &str) -> Vec<AnyView> {
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some((start, end, span)) = next_span(rest) {
        if start > 0 {
            parts.push(rest[..start].to_owned().into_any());
        }
        parts.push(match span {
            Span::Code(code) => view! { <code class="ui">{code.to_owned()}</code> }.into_any(),
            Span::Link(label, href) => {
                view! { <a href=href.to_owned() target="_blank" rel="noopener">{label.to_owned()}</a> }
                    .into_any()
            }
        });
        rest = &rest[end..];
    }
    if !rest.is_empty() {
        parts.push(rest.to_owned().into_any());
    }
    parts
}

#[derive(Debug, PartialEq)]
enum Span<'a> {
    Code(&'a str),
    /// Its text and where it goes.
    Link(&'a str, &'a str),
}

/// The first code span or link in `text`: where it starts and ends, and
/// what it is.
fn next_span(text: &str) -> Option<(usize, usize, Span<'_>)> {
    let mut from = 0;
    while let Some(i) = text[from..].find(['`', '[']).map(|i| from + i) {
        if text[i..].starts_with('`') {
            if let Some(len) = text[i + 1..].find('`') {
                return Some((i, i + len + 2, Span::Code(&text[i + 1..i + 1 + len])));
            }
        } else if let Some(mid) = text[i..].find("](").map(|m| i + m)
            && let Some(close) = text[mid..].find(')').map(|c| mid + c)
            && !text[i + 1..mid].contains(['[', ']'])
        {
            return Some((i, close + 1, Span::Link(&text[i + 1..mid], &text[mid + 2..close])));
        }
        from = i + 1;
    }
    None
}

type DropFn = Box<dyn Fn(Vec<Uuid>)>;

/// A list whose rows are put in order by dragging their grips (mouse or
/// touch), as prompt blocks are: the row floats along with the pointer and
/// leaves a gap where it would land. Movable rows carry `data-sort`: their
/// place among the movable rows.
#[derive(Clone, Copy)]
pub struct Reorder {
    /// The row being dragged (its place before), and where it would go.
    moving: RwSignal<Option<(usize, usize)>>,
    list: NodeRef<html::Ul>,
    /// The movable rows' keys, in the order shown.
    shown: StoredValue<Vec<Uuid>>,
    /// The order just dropped, shown until the list comes back in it (or
    /// a while has passed): the list doesn't jump back meanwhile.
    held: StoredValue<Option<Vec<Uuid>>>,
    /// Shows the list again when a held order is given up.
    tick: RwSignal<u32>,
    /// What's done once a row is let go somewhere new: the new order.
    on_drop: StoredValue<Option<DropFn>, LocalStorage>,
    drag: StoredValue<Option<Drag>, LocalStorage>,
}

/// The non-reactive half of a drag.
struct Drag {
    ghost: Option<web_sys::HtmlElement>,
    /// Pointer y minus the row's top.
    grab_y: f64,
    stop: Box<dyn FnOnce()>,
}

impl Reorder {
    pub fn new() -> Self {
        Self {
            moving: RwSignal::new(None),
            list: NodeRef::new(),
            shown: StoredValue::new(Vec::new()),
            held: StoredValue::new(None),
            tick: RwSignal::new(0),
            on_drop: StoredValue::new_local(None),
            drag: StoredValue::new_local(None),
        }
    }

    /// For the list's `node_ref`.
    pub fn list(self) -> NodeRef<html::Ul> {
        self.list
    }

    /// The movable rows, each with its place, in the order to show them.
    pub fn arrange<T>(self, rows: Vec<T>, key: impl Fn(&T) -> Uuid) -> Vec<(usize, T)> {
        self.tick.track();
        let mut rows = rows;
        if let Some(order) = self.held.get_value() {
            let keys: Vec<Uuid> = rows.iter().map(&key).collect();
            let same_rows = keys.len() == order.len() && keys.iter().all(|k| order.contains(k));
            if keys == order || !same_rows {
                self.held.set_value(None);
            } else {
                rows.sort_by_key(|r| order.iter().position(|k| *k == key(r)));
            }
        }
        self.shown.set_value(rows.iter().map(&key).collect());
        let mut rows: Vec<(usize, T)> = rows.into_iter().enumerate().collect();
        if let Some((from, to)) = self.moving.get() {
            rows = moved(rows, from, to);
        }
        rows
    }

    /// Whether the row whose place is `i` is being dragged.
    pub fn is_moving(self, i: usize) -> Signal<bool> {
        let moving = self.moving;
        Signal::derive(move || moving.with(|m| m.is_some_and(|(from, _)| from == i)))
    }

    /// The grip of the row whose place is `i`. `on_drop` gets the new order
    /// when a row is let go somewhere new.
    pub fn grip(self, i: usize, on_drop: impl Fn(Vec<Uuid>) + Clone + 'static) -> impl IntoView {
        view! {
            <span class="handle" title="Drag to reorder" on:pointerdown=move |ev| {
                if ev.button() != 0 || self.moving.get_untracked().is_some() {
                    return;
                }
                ev.prevent_default();
                let row = ev
                    .current_target()
                    .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                    .and_then(|t| t.closest("li").ok().flatten())
                    .and_then(|r| r.dyn_into::<web_sys::HtmlElement>().ok());
                self.on_drop.set_value(Some(Box::new(on_drop.clone())));
                self.start(i, row.as_ref(), f64::from(ev.client_y()));
            }>
                <Icon icon=Ic::Grip />
            </span>
        }
    }

    /// In place of a grip, for rows that can't move.
    pub fn no_grip() -> impl IntoView {
        view! { <span class="handle" aria-hidden="true"></span> }
    }

    fn start(self, i: usize, row: Option<&web_sys::HtmlElement>, y: f64) {
        // A copy of the row floats with the pointer; the row itself leaves
        // a gap where it would land.
        let mut grab_y = 0.0;
        let ghost = row.and_then(|row| {
            let rect = row.get_bounding_client_rect();
            grab_y = y - rect.top();
            let ghost = row.clone_node_with_deep(true).ok()?.dyn_into::<web_sys::HtmlElement>().ok()?;
            let _ = ghost.class_list().add_1("drag-ghost");
            let style = ghost.style();
            let _ = style.set_property("left", &format!("{}px", rect.left()));
            let _ = style.set_property("top", &format!("{}px", rect.top()));
            let _ = style.set_property("width", &format!("{}px", rect.width()));
            document().body()?.append_child(&ghost).ok()?;
            Some(ghost)
        });
        if let Some(body) = document().body() {
            let _ = body.class_list().add_1("dragging");
        }
        let moved =
            window_event_listener(leptos::ev::pointermove, move |ev| self.over(f64::from(ev.client_y())));
        let up = window_event_listener(leptos::ev::pointerup, move |_| self.end(true));
        let cancel = window_event_listener(leptos::ev::pointercancel, move |_| self.end(false));
        self.drag.set_value(Some(Drag {
            ghost,
            grab_y,
            stop: Box::new(move || {
                moved.remove();
                up.remove();
                cancel.remove();
            }),
        }));
        self.moving.set(Some((i, i)));
    }

    /// Where the dragged row goes with the pointer at `y`: after every other
    /// movable row whose middle is above it.
    fn over(self, y: f64) {
        self.drag.with_value(|d| {
            if let Some(Drag { ghost: Some(g), grab_y, .. }) = d {
                let _ = g.style().set_property("top", &format!("{}px", y - grab_y));
            }
        });
        let Some((from, to)) = self.moving.get_untracked() else { return };
        let Some(rows) = self.list.get_untracked().and_then(|l| l.query_selector_all("[data-sort]").ok())
        else {
            return;
        };
        let mut place = 0;
        for i in 0..rows.length() {
            let Some(row) = rows.item(i).and_then(|n| n.dyn_into::<web_sys::Element>().ok()) else {
                continue;
            };
            let sort = row.get_attribute("data-sort").and_then(|s| s.parse::<usize>().ok());
            if sort == Some(from) {
                continue;
            }
            let rect = row.get_bounding_client_rect();
            if rect.top() + rect.height() / 2.0 < y {
                place += 1;
            }
        }
        if place != to {
            self.moving.set(Some((from, place)));
        }
    }

    fn end(self, drop: bool) {
        if let Some(d) = self.drag.try_update_value(Option::take).flatten() {
            (d.stop)();
            if let Some(g) = d.ghost {
                g.remove();
            }
        }
        if let Some(body) = document().body() {
            let _ = body.class_list().remove_1("dragging");
        }
        let Some((from, to)) = self.moving.get_untracked() else { return };
        if drop && from != to {
            let order = moved(self.shown.get_value(), from, to);
            self.held.set_value(Some(order.clone()));
            let tick = self.tick;
            set_timeout(
                move || {
                    if self.held.try_update_value(Option::take).flatten().is_some() {
                        tick.update(|t| *t += 1);
                    }
                },
                std::time::Duration::from_secs(3),
            );
            self.on_drop.with_value(|f| {
                if let Some(f) = f {
                    f(order);
                }
            });
        }
        self.moving.set(None);
    }
}

/// `items` with the one at `from` moved to `to`.
pub fn moved<T>(mut items: Vec<T>, from: usize, to: usize) -> Vec<T> {
    if from < items.len() && to < items.len() {
        let item = items.remove(from);
        items.insert(to, item);
    }
    items
}

/// A paragraph of help text (see [`rich`]).
#[component]
pub fn Hint(text: &'static str) -> impl IntoView {
    view! { <p class="hint">{rich(text)}</p> }
}

/// A centered dialog over a dimmed page. Closes on the ✕, a click outside, or Escape.
///
/// It's put at the end of the page (a portal), whatever opens it: inside a
/// heading or a label it would take on their font, and clicks in it would
/// reach them.
#[component]
pub fn Modal(
    #[prop(into)] title: String,
    on_close: impl Fn() + Copy + Send + Sync + 'static,
    /// Extra classes for the dialog, e.g. `wide`.
    #[prop(optional)]
    class: &'static str,
    children: ChildrenFn,
) -> impl IntoView {
    let title = StoredValue::new(title);
    let handle = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape" {
            on_close();
        }
    });
    on_cleanup(move || handle.remove());
    view! {
        <leptos::portal::Portal>
            <div class="modal-backdrop" on:click=move |_| on_close()>
                <div class=format!("modal card {class}") role="dialog" aria-modal="true" aria-label=title.get_value() on:click=|ev| ev.stop_propagation()>
                    <div class="row">
                        <h2 class="grow">{title.get_value()}</h2>
                        <button type="button" class="icon" title="Close" on:click=move |_| on_close()>
                            <Icon icon=Ic::Close />
                        </button>
                    </div>
                    <div class="modal-body stack">{children()}</div>
                </div>
            </div>
        </leptos::portal::Portal>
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
    /// A `div`, not a `label`: for a control that's a button with a popup
    /// ([`Choose`]), which a label would click whenever its popup is.
    #[prop(optional)]
    group: bool,
    children: Children,
) -> impl IntoView {
    let explain = info.map(|text| view! { <Info title=label.clone() text /> });
    let hint = hint
        .map(|h| move || h.with(|t| (!t.is_empty()).then(|| view! { <span class="hint">{rich(t)}</span> })));
    let head = view! {
        <span class="field-head">
            <span class="field-label">{label}{explain}</span>
            {badge.map(|b| move || b.run())}
        </span>
    };
    if group {
        view! { <div class=format!("field {class}") role="group">{head}{children()}{hint}</div> }.into_any()
    } else {
        view! { <label class=format!("field {class}")>{head}{children()}{hint}</label> }.into_any()
    }
}

/// A list of short texts (tags, keywords, stop sequences): each shown on
/// its own, with × to remove it, and a box to add more (Enter or +, or
/// when leaving the box). Clicking one puts it back in the box to edit.
/// Put it in a `Field` with `group`: a label would click its buttons.
#[component]
pub fn ListInput(
    #[prop(into)] items: Signal<Vec<String>>,
    on_change: impl Fn(Vec<String>) + Copy + Send + Sync + 'static,
    /// What one item is, for labels: "tag", "keyword".
    noun: &'static str,
    /// Splits what's typed or pasted into items (e.g. at commas); by
    /// default it's one item.
    #[prop(optional)]
    split: Option<fn(&str) -> Vec<String>>,
) -> impl IntoView {
    let draft = RwSignal::new(String::new());
    let input = NodeRef::<leptos::html::Input>::new();
    let add = move || {
        let text = draft.get_untracked();
        let new = match split {
            Some(split) => split(&text),
            None => vec![text.trim().to_owned()],
        };
        let new: Vec<String> = new.into_iter().filter(|t| !t.trim().is_empty()).collect();
        if new.is_empty() {
            return;
        }
        let mut list = items.get_untracked();
        for item in new {
            if !list.contains(&item) {
                list.push(item);
            }
        }
        on_change(list);
        draft.set(String::new());
    };
    let remove = move |i: usize| {
        let mut list = items.get_untracked();
        if i < list.len() {
            list.remove(i);
            on_change(list);
        }
    };
    let edit = move |i: usize| {
        add();
        let mut list = items.get_untracked();
        if i < list.len() {
            draft.set(list.remove(i));
            on_change(list);
            if let Some(el) = input.get_untracked() {
                let _ = el.focus();
            }
        }
    };
    view! {
        <div class="list-input">
            {move || items.get().into_iter().enumerate().map(|(i, item)| view! {
                <span class="list-item-chip">
                    <button type="button" class="chip-text" title=format!("Edit this {noun}") on:click=move |_| edit(i)>
                        {item.clone()}
                    </button>
                    <button type="button" class="icon chip-remove" title="Remove" aria-label=format!("Remove {noun} {item}") on:click=move |_| remove(i)>
                        <Icon icon=Ic::Close />
                    </button>
                </span>
            }).collect_view()}
            <span class="list-add">
                <input
                    node_ref=input
                    aria-label=format!("Add a {noun}")
                    placeholder=format!("Add a {noun}")
                    bind:value=draft
                    on:keydown=move |ev| {
                        if ev.key() == "Enter" {
                            ev.prevent_default();
                            add();
                        }
                    }
                    on:blur=move |_| add()
                />
                <button type="button" class="icon" title=format!("Add this {noun}") disabled=move || draft.with(|d| d.trim().is_empty()) on:click=move |_| add()>
                    <Icon icon=Ic::Plus />
                </button>
            </span>
        </div>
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
    (qi == query.len()).then_some(score - i32::try_from(text.len() / 8).unwrap_or(i32::MAX))
}

/// One suggestion in a [`Combobox`].
#[derive(Debug, Clone, PartialEq)]
pub struct ComboOption {
    pub value: String,
    pub label: Option<String>,
}

/// A text input with a list of suggestions beside it. The input holds the
/// value (any text is allowed); the list, opened with the arrow button (or
/// ArrowDown), has its own search box, so searching never changes the value.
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
    #[prop(optional, into)] placeholder: Signal<String>,
    /// The list's search box placeholder.
    #[prop(default = "Search")]
    search: &'static str,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let root = NodeRef::<html::Div>::new();
    let input = NodeRef::<html::Input>::new();
    let show = move || {
        if !open.get_untracked() {
            open.set(true);
            if let Some(cb) = on_open {
                cb.run(());
            }
        }
    };
    let close = move || {
        open.set(false);
        if let Some(el) = input.get_untracked() {
            let _ = el.focus();
        }
    };
    let items = Signal::derive(move || {
        options
            .get()
            .into_iter()
            .map(|o| Pick { key: o.value.clone(), title: o.value, detail: o.label, lead: None })
            .collect()
    });
    view! {
        <div class="combobox" node_ref=root>
            <input
                class="mono"
                node_ref=input
                prop:value=value
                placeholder=placeholder
                autocapitalize="none"
                autocomplete="off"
                spellcheck="false"
                on:input=move |ev| value.set(event_target_value(&ev))
                on:keydown=move |ev| {
                    if ev.key() == "ArrowDown" {
                        ev.prevent_default();
                        show();
                    }
                }
            />
            <button
                type="button"
                class="icon combobox-toggle"
                title="Choose from the list"
                aria-expanded=move || open.get().to_string()
                on:click=move |_| if open.get_untracked() { open.set(false) } else { show() }
            >
                <Icon icon=Ic::Chevron />
            </button>
            {move || open.get().then(|| view! {
                <SearchList
                    options=items
                    current=Signal::derive(move || value.get())
                    mono=true
                    placeholder=search
                    empty=empty.unwrap_or_else(|| Signal::derive(|| "Nothing to choose from.".to_owned()))
                    within=root
                    on_pick=move |v| {
                        value.set(v);
                        close();
                    }
                    on_close=close
                />
            })}
        </div>
    }
}

/// Choosing one of the things you've made (a persona, a preset, a
/// connection...): a button showing the current one, which opens a
/// [`SearchList`] of them. Every "pick one" in shima is this, so they look
/// and work alike; picking several is a list with an "Add" [`SearchList`]
/// (see `LorebookPicker`).
#[component]
pub fn Choose(
    #[prop(into)] items: Signal<Vec<Pick>>,
    /// The chosen item's key.
    #[prop(into)]
    current: Signal<Option<String>>,
    on_pick: impl Fn(String) + Copy + Send + Sync + 'static,
    /// Names the button for screen readers (and the browser checks).
    label: &'static str,
    /// The search box placeholder.
    search: &'static str,
    /// Shown on the button when nothing is chosen.
    #[prop(default = "Choose…")]
    none: &'static str,
    #[prop(optional, into)] empty: Option<Signal<String>>,
    /// `plain`: looks like text (a name beside a picture that's already
    /// shown, like a message's author) until hovered, so the button leaves
    /// out the chosen item's picture; the list still shows them.
    #[prop(optional)]
    class: &'static str,
    #[prop(optional, into)] title: Option<String>,
    /// Called when the list opens (e.g. to fetch the items).
    #[prop(optional)]
    on_open: Option<Callback<()>>,
    /// Said under the list while it's open.
    #[prop(optional)]
    footer: Option<PickNote>,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let root = NodeRef::<html::Div>::new();
    let show_lead = !class.split_whitespace().any(|c| c == "plain");
    let chosen = Memo::new(move |_| {
        let key = current.get()?;
        items.with(|list| list.iter().find(|p| p.key == key).cloned())
    });
    let button = NodeRef::<html::Button>::new();
    let close = move || {
        open.set(false);
        if let Some(b) = button.get_untracked() {
            let _ = b.focus();
        }
    };
    view! {
        <div class=format!("choose {class}") node_ref=root>
            <button
                type="button"
                class="choose-button"
                node_ref=button
                aria-label=label
                title=title
                aria-haspopup="listbox"
                aria-expanded=move || open.get().to_string()
                on:click=move |_| {
                    open.update(|o| *o = !*o);
                    if open.get_untracked() && let Some(cb) = on_open {
                        cb.run(());
                    }
                }
            >
                {move || match chosen.get() {
                    Some(p) => view! {
                        {show_lead.then(|| lead_view(p.lead))}
                        <span class="clamp grow">{p.title}</span>
                    }.into_any(),
                    None => view! { <span class="clamp grow muted">{none}</span> }.into_any(),
                }}
                <Icon icon=Ic::Chevron />
            </button>
            {move || open.get().then(|| view! {
                <SearchList
                    options=items
                    footer=footer.clone()
                    current=Signal::derive(move || current.get().unwrap_or_default())
                    placeholder=search
                    empty=empty.unwrap_or_else(|| Signal::derive(|| "Nothing to choose from.".to_owned()))
                    within=root
                    on_pick=move |key| {
                        on_pick(key);
                        close();
                    }
                    on_close=close
                />
            })}
        </div>
    }
}

/// Gives the hovered element `full` as its tooltip if any of its text is
/// cut off (`.clamp`), and none otherwise.
fn title_if_cut(ev: &leptos::ev::MouseEvent, full: &str) {
    let Some(el) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) else { return };
    let clamps = el.query_selector_all(".clamp").ok();
    let cut = clamps.is_some_and(|list| {
        (0..list.length())
            .filter_map(|i| list.item(i)?.dyn_into::<web_sys::Element>().ok())
            .any(|c| c.scroll_width() > c.client_width())
    });
    if cut {
        let _ = el.set_attribute("title", full);
    } else {
        let _ = el.remove_attribute("title");
    }
}

/// Something said under a picker's list, while `shown`.
#[derive(Clone)]
pub struct PickNote {
    pub shown: Signal<bool>,
    pub view: ViewFn,
}

/// One item in a [`SearchList`] or [`Choose`].
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pick {
    /// What picking it gives back.
    pub key: String,
    pub title: String,
    pub detail: Option<String>,
    /// Shown before the title.
    pub lead: Option<Lead>,
}

/// What a [`Pick`] shows before its title.
#[derive(Debug, Clone, PartialEq)]
pub enum Lead {
    Icon(Ic),
    /// A picture (or the name's initial).
    Avatar {
        name: String,
        url: Option<String>,
    },
}

fn lead_view(lead: Option<Lead>) -> Option<AnyView> {
    lead.map(|l| match l {
        Lead::Icon(icon) => view! { <span class="lead"><Icon icon /></span> }.into_any(),
        Lead::Avatar { name, url } => {
            view! { <span class="lead"><crate::chats::Avatar name url /></span> }.into_any()
        }
    })
}

/// One action in a [`Menu`].
#[derive(Clone)]
pub struct MenuItem {
    pub label: String,
    pub icon: Ic,
    pub danger: bool,
    /// Shown, but can't be picked (the note can say why).
    pub disabled: bool,
    /// A short note at the right, like a count, with an optional icon after
    /// it saying what's counted.
    pub note: Option<(String, Option<Ic>)>,
    pub action: Callback<()>,
}

impl MenuItem {
    pub fn new(label: impl Into<String>, icon: Ic, action: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            label: label.into(),
            icon,
            danger: false,
            disabled: false,
            note: None,
            action: Callback::new(move |()| action()),
        }
    }

    pub fn note(mut self, note: impl Into<String>, icon: Option<Ic>) -> Self {
        self.note = Some((note.into(), icon));
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

/// A "more actions" button that opens a list of actions under it. The list
/// is fixed-position, so scrolling areas can't cut it off. It follows the
/// button as the page scrolls (opening it can itself scroll the button into
/// view), and closes on a pick, a click elsewhere, Escape, or when the button
/// scrolls out of sight.
#[component]
pub fn Menu(
    /// The items, worked out when the menu opens.
    items: impl Fn() -> Vec<MenuItem> + Send + Sync + 'static,
    #[prop(default = "More")] title: &'static str,
    /// The button's icon: ⋯ by default.
    #[prop(default = Ic::More)]
    icon: Ic,
    /// The button's classes: an icon button by default.
    #[prop(default = "icon")]
    class: &'static str,
    /// Text after the button's icon (for a button that isn't just one).
    #[prop(optional)]
    label: Option<&'static str>,
    /// What the button shows instead of the icon and label.
    #[prop(optional, into)]
    face: Option<ViewFn>,
    /// Shown above the actions, worked out when the menu opens.
    #[prop(optional, into)]
    head: Option<ViewFn>,
    #[prop(optional, into)] disabled: Signal<bool>,
) -> impl IntoView {
    let head = StoredValue::new(head);
    let open = RwSignal::new(None::<Placed>);
    let button = NodeRef::<html::Button>::new();
    let list = NodeRef::<html::Ul>::new();
    let items = StoredValue::new(items);
    // Where the list goes for the button as it is now, or `None` if the
    // button can't be seen (scrolled away, or under something else). Until
    // the list is shown, its height is a guess; once it is, it's measured.
    let place = move || {
        let b = button.get_untracked()?;
        let r = b.get_bounding_client_rect();
        let vh = window().inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(800.0);
        let vw = window().inner_width().ok().and_then(|v| v.as_f64()).unwrap_or(800.0);
        let (cx, cy) = (r.left() + r.width() / 2.0, r.top() + r.height() / 2.0);
        // The topmost thing at its middle, not counting the list itself
        // (which, until it is moved, may lie over the button).
        let own = list.get_untracked();
        #[allow(clippy::cast_possible_truncation)] // pixel coordinates
        let seen = document()
            .elements_from_point(cx as f32, cy as f32)
            .iter()
            .filter_map(|e| e.dyn_into::<web_sys::Node>().ok())
            .find(|e| !own.as_ref().is_some_and(|l| l.contains(Some(e))))
            .is_some_and(|e| b.contains(Some(&e)));
        if !seen {
            return None;
        }
        // Under the button, or above if it only fits there or there's
        // more room there; past both, it scrolls. Lined up with the
        // button's right edge, or its left one on the left of the window,
        // so it runs off neither.
        let height = list.get_untracked().map_or(220.0, |l| f64::from(l.scroll_height()));
        let (room_below, room_above) = (vh - r.bottom() - 8.0, r.top() - 8.0);
        let below = height <= room_below || (height > room_above && room_below >= room_above);
        let (y, room) = if below { (r.bottom() + 4.0, room_below) } else { (vh - r.top() + 4.0, room_above) };
        let (side, x) = if cx < vw / 2.0 { ("left", r.left()) } else { ("right", vw - r.right()) };
        let x = x.max(4.0);
        Some(Placed { side, x, y, below, room: room.max(80.0), width: vw - x - 4.0 })
    };
    // Measured once shown.
    Effect::new(move |_| {
        if list.get().is_some() && open.get_untracked().is_some() {
            let placed = place();
            if placed != open.get_untracked() {
                open.set(placed);
            }
        }
    });
    let toggle = move |_| {
        if open.get_untracked().is_some() {
            open.set(None);
        } else {
            open.set(place());
        }
    };
    let close = move || open.set(None);
    let keydown = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape" && open.get_untracked().is_some() {
            open.set(None);
            if let Some(b) = button.get_untracked() {
                let _ = b.focus();
            }
        }
    });
    let pointer = window_event_listener(leptos::ev::pointerdown, move |ev| {
        if open.get_untracked().is_none() {
            return;
        }
        let target = ev.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok());
        let inside =
            |el: Option<web_sys::Element>| el.zip(target.as_ref()).is_some_and(|(e, t)| e.contains(Some(t)));
        if !inside(button.get_untracked().map(Into::into)) && !inside(list.get_untracked().map(Into::into)) {
            open.set(None);
        }
    });
    let scroll =
        wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
            // Scrolling the list itself is fine.
            let in_list = ev
                .target()
                .and_then(|t| t.dyn_into::<web_sys::Node>().ok())
                .zip(list.get_untracked())
                .is_some_and(|(t, l)| l.contains(Some(&t)));
            if !in_list && open.get_untracked().is_some() {
                open.set(place());
            }
        });
    let options = web_sys::AddEventListenerOptions::new();
    options.set_capture(true);
    let _ = document().add_event_listener_with_callback_and_add_event_listener_options(
        "scroll",
        scroll.as_ref().unchecked_ref(),
        &options,
    );
    let scroll = StoredValue::new_local(scroll);
    on_cleanup(move || {
        keydown.remove();
        pointer.remove();
        scroll.with_value(|s| {
            let _ = document().remove_event_listener_with_callback_and_bool(
                "scroll",
                s.as_ref().unchecked_ref(),
                true,
            );
        });
    });
    view! {
        <button
            type="button"
            class=class
            title=title
            aria-label=title
            aria-haspopup="menu"
            aria-expanded=move || open.get().is_some().to_string()
            disabled=disabled
            node_ref=button
            on:click=toggle
        >
            {match face {
                Some(face) => face.run(),
                None => view! { <Icon icon />{label} }.into_any(),
            }}
        </button>
        {move || open.get().map(|p| {
            let style = format!(
                "{}: {}px; {}: {}px; max-height: {}px; max-width: {}px",
                p.side,
                p.x,
                if p.below { "top" } else { "bottom" },
                p.y,
                p.room,
                p.width
            );
            view! {
                <leptos::portal::Portal>
                    <ul class="action-menu" role="menu" node_ref=list style=style.clone()>
                        {head.with_value(|h| h.as_ref().map(|h| view! { <li role="none" class="menu-head">{h.run()}</li> }))}
                        {items.with_value(|f| f()).into_iter().map(|item| {
                            let action = item.action;
                            view! {
                                <li role="none">
                                    <button
                                        type="button"
                                        role="menuitem"
                                        class:danger=item.danger
                                        disabled=item.disabled
                                        on:click=move |_| { close(); action.run(()); }
                                    >
                                        <Icon icon=item.icon />
                                        <span class="grow">{item.label.clone()}</span>
                                        {item.note.map(|(text, icon)| view! {
                                            <span class="note">{text}{icon.map(|icon| view! { <Icon icon /> })}</span>
                                        })}
                                    </button>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                </leptos::portal::Portal>
            }
        })}
    }
}

/// Where a [`Menu`]'s list is: its side (left or right) and how far in from
/// that edge of the window, its top (below the button) or bottom (above)
/// and how far, and the most it may take each way.
#[derive(Clone, Copy, PartialEq)]
struct Placed {
    side: &'static str,
    x: f64,
    y: f64,
    below: bool,
    room: f64,
    width: f64,
}

/// A password-style box for a secret, with an eye button to show what's
/// been typed.
#[component]
pub fn SecretInput(
    value: RwSignal<String>,
    #[prop(optional, into)] placeholder: Signal<String>,
    #[prop(optional)] label: &'static str,
) -> impl IntoView {
    let shown = RwSignal::new(false);
    view! {
        <div class="secret-input">
            <input
                type=move || if shown.get() { "text" } else { "password" }
                bind:value=value
                placeholder=placeholder
                aria-label=label
                autocomplete="off"
                autocapitalize="none"
                spellcheck="false"
                class="mono"
            />
            <button
                type="button"
                class="icon"
                title=move || if shown.get() { "Hide" } else { "Show" }
                aria-pressed=move || shown.get().to_string()
                on:click=move |_| shown.update(|s| *s = !*s)
            >
                {move || view! { <Icon icon=if shown.get() { Ic::EyeOff } else { Ic::Eye } /> }}
            </button>
        </div>
    }
}

/// A dropdown with a search box and the items matching it (fuzzy), opened
/// under whatever holds it (`within`, which must be `position: relative`).
/// It closes on Escape and on a click outside `within`. Only `limit` items
/// show at once: past that, the search narrows them down.
#[component]
pub fn SearchList(
    #[prop(into)] options: Signal<Vec<Pick>>,
    on_pick: impl Fn(String) + Copy + Send + Sync + 'static,
    on_close: impl Fn() + Copy + Send + Sync + 'static,
    within: NodeRef<html::Div>,
    /// The key shown ticked.
    #[prop(optional, into)]
    current: Option<Signal<String>>,
    /// More keys shown ticked, when several are chosen.
    #[prop(optional, into)]
    ticked: Option<Signal<Vec<String>>>,
    #[prop(optional, into)] empty: Option<Signal<String>>,
    placeholder: &'static str,
    #[prop(default = 200)] limit: usize,
    #[prop(optional)] mono: bool,
    /// Said under the list.
    #[prop(optional_no_strip)]
    footer: Option<PickNote>,
) -> impl IntoView {
    let query = RwSignal::new(String::new());
    let highlight = RwSignal::new(None::<usize>);
    let matches = Memo::new(move |_| {
        let q = query.get();
        let mut list: Vec<(i32, Pick)> = options
            .get()
            .into_iter()
            .filter_map(|o| {
                let best = [Some(o.title.as_str()), o.detail.as_deref()]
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
        list.into_iter().map(|(_, o)| o).collect::<Vec<_>>()
    });
    // Unsearched, the window of `limit` options is the one around the
    // ticked option, so it is there to see even in a long list.
    let shown = Memo::new(move |_| {
        matches.with(|m| {
            let at = query.with(|q| q.trim().is_empty()).then(|| current.map(|c| c.get())).flatten();
            let at = at.and_then(|key| m.iter().position(|o| o.key == key)).unwrap_or(0);
            let start = at.saturating_sub(limit / 2).min(m.len().saturating_sub(limit));
            m.iter().skip(start).take(limit).cloned().collect::<Vec<_>>()
        })
    });
    let hidden = move || matches.with(Vec::len).saturating_sub(limit);
    let search = NodeRef::<html::Input>::new();
    let pop = NodeRef::<html::Div>::new();
    let list_ref = NodeRef::<html::Ul>::new();
    // Opened with options, and whenever they change (the full list
    // arriving after a placeholder) until the list is searched, scrolled or
    // moved through: the ticked option is highlighted and scrolled to the
    // middle of the list (or as near as the list's ends allow).
    let touched = StoredValue::new(false);
    Effect::new(move |_| {
        options.track();
        if touched.get_value() {
            return;
        }
        let Some(key) = current.map(|c| c.get_untracked()) else { return };
        let Some(i) = shown.with_untracked(|s| s.iter().position(|o| o.key == key)) else { return };
        highlight.set(Some(i));
        request_animation_frame(move || {
            // The list may have closed within the frame.
            let Some(ul) = list_ref.try_get_untracked().flatten() else { return };
            let Some(li) = ul.children().item(u32::try_from(i).unwrap_or(u32::MAX)) else { return };
            let (l, u) = (li.get_bounding_client_rect(), ul.get_bounding_client_rect());
            let mid = l.top() - u.top() + f64::from(ul.scroll_top())
                - (f64::from(ul.client_height()) - l.height()) / 2.0;
            let to = web_sys::ScrollToOptions::new();
            to.set_top(mid.max(0.0));
            ul.scroll_to_with_scroll_to_options(&to);
        });
    });
    Effect::new(move |_| {
        if let Some(el) = search.get() {
            let _ = el.focus();
        }
    });
    // Over the page, next to what opened it: a scrolling panel it's in can't
    // clip it (or grow scrollbars around it). Below, or above when there's
    // more room there; kept in place as the page scrolls or resizes.
    let place = move || {
        const MARGIN: f64 = 8.0;
        let (Some(pop), Some(anchor)) = (pop.get_untracked(), within.get_untracked()) else { return };
        let a = anchor.get_bounding_client_rect();
        let win = window();
        let vw = f64::from(document().document_element().map_or(0, |d| d.client_width()));
        let vh = win
            .visual_viewport()
            .map(|v| v.height())
            .or_else(|| win.inner_height().ok().and_then(|h| h.as_f64()))
            .unwrap_or(600.0);
        let width = a.width().max(340.0).min(vw - 2.0 * MARGIN);
        let left = a.left().min(vw - width - MARGIN).max(MARGIN);
        let below = vh - a.bottom() - MARGIN;
        let above = a.top() - MARGIN;
        let style = web_sys::HtmlElement::style(&pop);
        let _ = style.set_property("left", &format!("{left}px"));
        let _ = style.set_property("width", &format!("{width}px"));
        if below >= 260.0 || below >= above {
            let _ = style.set_property("top", &format!("{}px", a.bottom() + 4.0));
            let _ = style.remove_property("bottom");
            let _ = style.set_property("max-height", &format!("{}px", below.max(120.0) - 4.0));
        } else {
            let _ = style.set_property("bottom", &format!("{}px", vh - a.top() + 4.0));
            let _ = style.remove_property("top");
            let _ = style.set_property("max-height", &format!("{}px", above.max(120.0) - 4.0));
        }
    };
    Effect::new(move |_| {
        if pop.get().is_some() {
            place();
        }
    });
    let follow = StoredValue::new_local(None::<wasm_bindgen::closure::Closure<dyn FnMut()>>);
    {
        let callback = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(place);
        let f = callback.as_ref().unchecked_ref::<js_sys::Function>().clone();
        let _ = document().add_event_listener_with_callback_and_bool("scroll", &f, true);
        let _ = window().add_event_listener_with_callback("resize", &f);
        if let Some(vv) = window().visual_viewport() {
            let _ = vv.add_event_listener_with_callback("resize", &f);
        }
        follow.set_value(Some(callback));
    }
    on_cleanup(move || {
        if let Some(Some(cb)) = follow.try_update_value(Option::take) {
            let f = cb.as_ref().unchecked_ref::<js_sys::Function>();
            let _ = document().remove_event_listener_with_callback_and_bool("scroll", f, true);
            let _ = window().remove_event_listener_with_callback("resize", f);
            if let Some(vv) = window().visual_viewport() {
                let _ = vv.remove_event_listener_with_callback("resize", f);
            }
        }
    });
    let outside = window_event_listener(leptos::ev::pointerdown, move |ev| {
        let inside = within.get_untracked().zip(ev.target()).is_some_and(|(root, target)| {
            target.dyn_into::<web_sys::Node>().is_ok_and(|node| root.contains(Some(&node)))
        });
        if !inside {
            on_close();
        }
    });
    on_cleanup(move || outside.remove());
    let on_keydown = move |ev: leptos::ev::KeyboardEvent| {
        let len = shown.with_untracked(Vec::len);
        match ev.key().as_str() {
            "ArrowDown" | "ArrowUp" if len > 0 => {
                ev.prevent_default();
                touched.set_value(true);
                let down = ev.key() == "ArrowDown";
                highlight.update(|h| {
                    *h = Some(match *h {
                        None if down => 0,
                        None => len - 1,
                        Some(i) if down => (i + 1) % len,
                        Some(i) => (i + len - 1) % len,
                    });
                });
            }
            "Enter" => {
                ev.prevent_default();
                // The highlighted one, or the best match.
                let i = highlight.get_untracked().unwrap_or(0);
                if let Some(o) = shown.with_untracked(|s| s.get(i).cloned()) {
                    on_pick(o.key);
                }
            }
            "Escape" => {
                ev.prevent_default();
                ev.stop_propagation();
                on_close();
            }
            _ => {}
        }
    };
    view! {
        <div class="search-pop" node_ref=pop>
            <input
                type="search"
                node_ref=search
                placeholder=placeholder
                aria-label=placeholder
                autocapitalize="none"
                autocomplete="off"
                spellcheck="false"
                prop:value=query
                on:input=move |ev| {
                    touched.set_value(true);
                    query.set(event_target_value(&ev));
                    highlight.set(None);
                }
                on:keydown=on_keydown
            />
            // Keep focus in the search box while clicking the list.
            <ul
                class="combobox-list"
                role="listbox"
                node_ref=list_ref
                on:pointerdown=move |ev| {
                    touched.set_value(true);
                    ev.prevent_default();
                }
                on:wheel=move |_| touched.set_value(true)
                on:touchstart=move |_| touched.set_value(true)
            >
                {move || {
                    let list = shown.get();
                    if list.is_empty() {
                        let text = if query.with(|q| q.trim().is_empty()) {
                            empty.map_or_else(|| "Nothing to choose from.".into(), |e| e.get())
                        } else {
                            "No matches.".to_owned()
                        };
                        return view! { <li class="combobox-empty">{text}</li> }.into_any();
                    }
                    let now = current.map(|c| c.get());
                    let also = ticked.map(|t| t.get()).unwrap_or_default();
                    list.into_iter().enumerate().map(|(i, o)| {
                        let checked = now.as_deref() == Some(o.key.as_str()) || also.contains(&o.key);
                        let key = o.key.clone();
                        let detail = o.detail.clone().filter(|d| *d != o.title);
                        let full = match &detail {
                            Some(d) => format!("{}\n{d}", o.title),
                            None => o.title.clone(),
                        };
                        view! {
                            <li
                                role="option"
                                aria-selected=checked.to_string()
                                class:highlight=move || highlight.get() == Some(i)
                                on:click=move |_| on_pick(key.clone())
                                on:mouseenter=move |ev| title_if_cut(&ev, &full)
                            >
                                {(current.is_some() || ticked.is_some()).then(|| view! {
                                    <span class="check" class:on=checked>{checked.then(|| view! { <Icon icon=Ic::Check /> })}</span>
                                })}
                                {lead_view(o.lead.clone())}
                                // The name, and under it what it is: each with the
                                // whole width.
                                <span class="grow option-text">
                                    <span class="clamp" class:mono=mono>{o.title.clone()}</span>
                                    {detail.map(|d| view! { <span class="muted small clamp">{d}</span> })}
                                </span>
                            </li>
                        }
                    }).collect_view().into_any()
                }}
            </ul>
            {move || (hidden() > 0).then(|| view! {
                <p class="hint search-more">{format!("{} more: search to find them", hidden())}</p>
            })}
            {footer.map(|n| move || n.shown.get().then(|| view! { <div class="search-note">{n.view.run()}</div> }))}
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
    #[prop(default = None)] aria_label: Option<String>,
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
            aria-label=aria_label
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

/// An optional number with a known range: a slider, the number to type in,
/// and a button to clear it. Empty means "the provider's default"; the
/// slider then rests at its lowest value, greyed out.
#[component]
pub fn RangeField(
    #[prop(into)] value: Signal<Option<f64>>,
    /// The values the slider covers.
    #[prop(into)]
    range: Signal<(f64, f64)>,
    on_change: impl Fn(Option<f64>) + Copy + Send + Sync + 'static,
    #[prop(default = None)] label: Option<String>,
) -> impl IntoView {
    let at = move || {
        let (lo, hi) = range.get();
        value.get().unwrap_or(lo).clamp(lo, hi).to_string()
    };
    // What's sent when the value is outside the range.
    let sent_as = move || {
        let (lo, hi) = range.get();
        value.get().filter(|v| !(lo..=hi).contains(v)).map(|v| format!("Sent as {}", v.clamp(lo, hi)))
    };
    let slider_label = label.clone();
    view! {
        <span class="range-field" class:unset=move || value.get().is_none()>
            <input
                type="range"
                min=move || range.get().0
                max=move || range.get().1
                step="0.01"
                prop:value=at
                aria-label=slider_label
                on:input=move |ev| {
                    if let Ok(v) = event_target_value(&ev).parse::<f64>() {
                        on_change(Some((v * 100.0).round() / 100.0));
                    }
                }
            />
            <span class="range-number">
                <ParsedInput
                    value
                    format=num::show_opt
                    parse=num::opt
                    on_change
                    placeholder="default"
                    inputmode="decimal"
                    aria_label=label
                />
                <button type="button" class="icon" title="Clear (use the default)" disabled=move || value.get().is_none()
                    on:click=move |_| on_change(None)><Icon icon=Ic::Close /></button>
            </span>
            {move || sent_as().map(|text| view! { <span class="hint warn-text">{text}</span> })}
        </span>
    }
}

/// A whole number with up/down arrows (and the arrow keys) beside it.
#[component]
pub fn Stepper(
    #[prop(into)] value: Signal<u32>,
    on_change: impl Fn(u32) + Copy + Send + Sync + 'static,
    #[prop(default = 0)] min: u32,
    #[prop(default = u32::MAX)] max: u32,
    #[prop(optional, into)] disabled: Signal<bool>,
    #[prop(default = None)] label: Option<String>,
) -> impl IntoView {
    let step = move |by: i64| {
        let next = (i64::from(value.get_untracked()) + by).clamp(i64::from(min), i64::from(max));
        if let Ok(next) = u32::try_from(next) {
            on_change(next);
        }
    };
    let on_keydown = move |ev: leptos::ev::KeyboardEvent| match ev.key().as_str() {
        "ArrowUp" => {
            ev.prevent_default();
            step(1);
        }
        "ArrowDown" => {
            ev.prevent_default();
            step(-1);
        }
        _ => {}
    };
    view! {
        <span class="stepper" class:disabled=disabled on:keydown=on_keydown>
            <ParsedInput
                value
                format=num::show
                parse={num::req::<u32>}
                on_change=move |v: u32| on_change(v.clamp(min, max))
                disabled
                inputmode="numeric"
                aria_label=label
            />
            <span class="stepper-arrows">
                <button type="button" tabindex="-1" title="More" disabled={move || disabled.get() || value.get() >= max}
                    on:click=move |_| step(1)><Icon icon=Ic::Up /></button>
                <button type="button" tabindex="-1" title="Less" disabled={move || disabled.get() || value.get() <= min}
                    on:click=move |_| step(-1)><Icon icon=Ic::Down /></button>
            </span>
        </span>
    }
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
    #[allow(clippy::ref_option)] // the `format` prop takes `fn(&T)`
    pub fn show_opt<T: ToString>(v: &Option<T>) -> String {
        v.as_ref().map(ToString::to_string).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_are_code_and_links() {
        assert_eq!(next_span("a `{{user}}` b"), Some((2, 12, Span::Code("{{user}}"))));
        assert_eq!(
            next_span("see [the docs](https://x.y/z) now"),
            Some((4, 29, Span::Link("the docs", "https://x.y/z")))
        );
        // Not spans: a lone backtick or bracket, a list in brackets.
        assert_eq!(next_span("a ` b [c] d"), None);
        assert_eq!(next_span("[a] [b](u)"), Some((4, 10, Span::Link("b", "u"))));
        assert_eq!(next_span("{{char}} stays plain"), None);
    }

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
