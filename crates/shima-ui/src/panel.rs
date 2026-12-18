//! The side panel: pages opened beside a chat, at `/chat/:chat/<page>`.
//!
//! Every page can be shown on its own or in a chat's panel. Pages don't
//! know which: their links go through [`Links`], which keeps a link to
//! another page inside the panel when the page is in one, and a
//! [`PageHeader`](crate::ui::PageHeader) there also gets a close button.

use leptos::prelude::*;
use std::sync::Arc;

use leptos_router::NavigateOptions;
use leptos_router::components::Outlet;
use leptos_router::hooks::{use_location, use_navigate};
use wasm_bindgen::JsCast;

/// Whether `path` is a page that opens in a chat's panel (or a sub-page of
/// one), at the same path there: any section but the chats list, which is
/// at `/chats` in a panel (nav.rs).
fn is_page(path: &str) -> bool {
    crate::nav::is_panel_page(path)
}

/// Where the page at `path` (with its query) goes in a chat's panel, if it
/// can be shown there.
fn panel_path(path: &str) -> Option<String> {
    if path == "/" || path.starts_with("/?") {
        Some(format!("/chats{}", &path[1..]))
    } else {
        is_page(path).then(|| path.to_owned())
    }
}

/// The page a panel at `rest` (its path after `/chat/<id>`) shows, at its
/// own address; the chats list for the chat's own tools (Details, Prompt) and
/// for no panel.
pub fn page_path(rest: &str) -> String {
    match rest.strip_prefix("/chats") {
        Some(q) if q.is_empty() || q.starts_with('?') => format!("/{q}"),
        _ if is_page(rest) => rest.to_owned(),
        _ => "/".to_owned(),
    }
}

/// The page shown at `here` (a path with its query), at its own address:
/// the chat's panel's (the chats list for a chat alone), or the page itself.
pub fn page_shown(here: &str) -> String {
    match chat_base(here) {
        Some(base) => page_path(&here[base.len()..]),
        None => here.to_owned(),
    }
}

/// The page open at `here`, at its own address: the page itself, or the
/// page in the chat's panel. `None` for a chat with no page open beside it
/// (its own tools, Details and Prompt, aren't pages).
pub fn page_open(here: &str) -> Option<String> {
    match chat_base(here) {
        Some(base) => {
            let rest = &here[base.len()..];
            let chats = rest.strip_prefix("/chats").is_some_and(|q| q.is_empty() || q.starts_with('?'));
            (chats || is_page(rest)).then(|| page_path(rest))
        }
        None => Some(here.to_owned()),
    }
}

/// The page shown at `here` (a path with its query), as a panel path: the
/// panel of a chat, or the page itself. Empty if neither.
fn shown_page(here: &str) -> String {
    match chat_base(here) {
        Some(base) => here[base.len()..].to_owned(),
        None => panel_path(here).unwrap_or_default(),
    }
}

/// A link to the chat `id` from `here`: the page you're on (or the panel
/// you have open) comes along, as the chat's panel.
pub fn chat_href(id: impl std::fmt::Display, here: &str) -> String {
    let page = shown_page(here);
    let page = if page.starts_with("/details") || page.starts_with("/prompt") { String::new() } else { page };
    format!("/chat/{id}{page}")
}

/// A link to the chat `id`, just started, from `here`: if a panel would
/// be open beside it (a page comes along, or a chat's own panel is open
/// here), it shows the new chat's Details.
pub fn new_chat_href(id: impl std::fmt::Display, here: &str) -> String {
    let bare = format!("/chat/{id}");
    let panel_here = chat_base(here).is_some_and(|base| here[base.len()..].len() > 1);
    if chat_href(&id, here) == bare && !panel_here { bare } else { format!("{bare}/details") }
}

/// Where closing the chat at `here` goes: its panel's page, on its own, or
/// the chats list.
pub fn close_chat_href(here: &str) -> String {
    chat_base(here).map_or_else(|| "/".to_owned(), |base| page_path(&here[base.len()..]))
}

/// `here` (a path with its query) with the query parameter `key` set to
/// `value` (already URL-safe).
pub fn with_param(here: &str, key: &str, value: &str) -> String {
    let (path, query) = here.split_once('?').unwrap_or((here, ""));
    let mut parts: Vec<String> = query
        .split('&')
        .filter(|p| !p.is_empty() && p.split('=').next() != Some(key))
        .map(str::to_owned)
        .collect();
    parts.push(format!("{key}={value}"));
    format!("{path}?{}", parts.join("&"))
}

/// The current address: path and query.
#[derive(Clone, Copy)]
pub struct Here {
    path: Memo<String>,
    search: Memo<String>,
}

impl Here {
    pub fn new() -> Self {
        let l = use_location();
        Self { path: l.pathname, search: l.search }
    }

    /// The path and query (tracked).
    pub fn get(self) -> String {
        let search = self.search.get();
        let path = self.path.get();
        if search.is_empty() { path } else { format!("{path}?{}", search.trim_start_matches('?')) }
    }
}

/// Where the panel's pages hang off: `/chat/<id>`.
#[derive(Clone, Copy)]
struct PanelBase(StoredValue<String>);

/// Links from a page, to other pages: kept in the chat's panel when the
/// page is in one. Get one with [`links`] when the component is created
/// (event handlers can't look up context).
#[derive(Clone, Copy)]
pub struct Links {
    base: Option<StoredValue<String>>,
    navigate: StoredValue<Navigate>,
    here: Here,
}

type Navigate = Arc<dyn Fn(&str, NavigateOptions) + Send + Sync>;

pub fn links() -> Links {
    Links {
        base: use_context::<PanelBase>().map(|b| b.0),
        navigate: StoredValue::new(Arc::new(use_navigate())),
        here: Here::new(),
    }
}

impl Links {
    /// Where `path` (a page's own path, e.g. `/presets/<id>`) is shown. A
    /// chat (`/chat/<id>`) opens as [`Links::chat`] does: what's open now
    /// comes along beside it.
    pub fn to(self, path: &str) -> String {
        if let Some(id) = path.strip_prefix("/chat/").filter(|id| !id.is_empty() && !id.contains(['/', '?']))
        {
            return self.chat(id);
        }
        match self.base.zip(panel_path(path)) {
            Some((base, page)) => format!("{}{page}", base.get_value()),
            None => path.to_owned(),
        }
    }

    /// A link to the chat `id`, taking the page you're on along as its
    /// panel (tracked: it follows the address). Not on a phone, where the
    /// panel would cover the chat.
    pub fn chat(self, id: impl std::fmt::Display) -> String {
        let here = self.here.get();
        chat_href(id, if crate::util::narrow_screen() { "" } else { &here })
    }

    /// Goes to `path`, as a link to it would.
    pub fn go(self, path: &str) {
        let href = untrack(|| self.to(path));
        self.navigate.get_value()(&href, NavigateOptions::default());
    }

    /// Goes to `path` in place of the current entry in the history (for
    /// what's kept in the address as it changes, like a search).
    pub fn replace(self, path: &str) {
        let href = untrack(|| self.to(path));
        self.navigate.get_value()(&href, NavigateOptions { replace: true, ..NavigateOptions::default() });
    }

    /// Back to the page before, as the browser's Back would, when that's
    /// one of the app's; else to `fallback` (in place of this page, which
    /// is often gone: deleted, or done with).
    pub fn back(self, fallback: &str) {
        if crate::history::can_go_back() {
            crate::history::go_back();
        } else {
            self.replace(fallback);
        }
    }

    /// Opens the chat `id`, taking the page you're on along as its panel.
    pub fn go_chat(self, id: impl std::fmt::Display) {
        let href = untrack(|| self.chat(id));
        self.navigate.get_value()(&href, NavigateOptions::default());
    }

    /// Opens the chat `id`, just started: with its Details beside it, where
    /// a panel would open.
    pub fn go_new_chat(self, id: impl std::fmt::Display) {
        let here = untrack(|| self.here.get());
        let href = new_chat_href(id, if crate::util::narrow_screen() { "" } else { &here });
        self.navigate.get_value()(&href, NavigateOptions::default());
    }

    /// The chat this page is beside, which closing the panel goes back to.
    pub fn close(self) -> Option<String> {
        self.base.map(|b| b.get_value())
    }
}

/// The chat whose panel `path` is in: `/chat/<id>` of `/chat/<id>/...`.
pub fn chat_base(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/chat/")?;
    let end = rest.find('/').map_or(path.len(), |i| "/chat/".len() + i);
    Some(&path[..end]).filter(|b| b.len() > "/chat/".len())
}

const WIDTH_KEY: &str = "shima.panel-width";
const MIN_WIDTH: f64 = 320.0;

fn storage() -> Option<web_sys::Storage> {
    window().local_storage().ok().flatten()
}

/// The panel beside the chat at `base`, showing the nested route. Hidden
/// while the URL is the chat's own. On a phone it's a sheet over the chat;
/// on a wider screen it sits beside it, its width dragged from its edge and
/// remembered.
#[component]
pub fn SidePanel(base: String) -> impl IntoView {
    let location = use_location();
    let open = {
        let base = base.clone();
        Memo::new(move |_| location.pathname.with(|p| p.trim_end_matches('/') != base))
    };
    provide_context(PanelBase(StoredValue::new(base)));
    let width = RwSignal::new(
        storage()
            .and_then(|s| s.get_item(WIDTH_KEY).ok().flatten())
            .and_then(|w| w.parse::<f64>().ok())
            .unwrap_or(480.0),
    );
    let panel = NodeRef::<leptos::html::Aside>::new();
    let dragging = RwSignal::new(false);
    let resize = move |ev: leptos::ev::PointerEvent| {
        let Some(panel) = panel.get_untracked() else { return };
        let Some(split) = panel.parent_element() else { return };
        let room = split.get_bounding_client_rect();
        let w = (room.right() - f64::from(ev.client_x())).min(room.width() - MIN_WIDTH).max(MIN_WIDTH);
        width.set(w.round());
    };
    view! {
        <aside
            class="side-panel"
            class:open=open
            node_ref=panel
            aria-label="Side panel"
            style:--panel-w=move || format!("{}px", width.get())
        >
            <div
                class="panel-resize"
                class:dragging=dragging
                title="Drag to resize"
                on:pointerdown=move |ev| {
                    ev.prevent_default();
                    if let Some(el) = ev.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
                        let _ = el.set_pointer_capture(ev.pointer_id());
                    }
                    dragging.set(true);
                }
                on:pointermove=move |ev| if dragging.get_untracked() { resize(ev) }
                on:pointerup=move |_| {
                    dragging.set(false);
                    if let Some(s) = storage() {
                        let _ = s.set_item(WIDTH_KEY, &width.get_untracked().to_string());
                    }
                }
            ></div>
            <div class="panel-body">
                <Outlet />
            </div>
        </aside>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_and_bases() {
        assert!(is_page("/presets"));
        assert!(is_page("/presets/abc"));
        assert!(is_page("/characters?c=1"));
        assert!(!is_page("/presetsx"));
        assert!(!is_page("/"));
        assert!(!is_page("/?character=1"));
        assert!(!is_page("/chat/1"));
        assert_eq!(chat_base("/chat/abc"), Some("/chat/abc"));
        assert_eq!(chat_base("/chat/abc/presets/1"), Some("/chat/abc"));
        assert_eq!(chat_base("/chat/"), None);
        assert_eq!(chat_base("/presets"), None);
        assert_eq!(page_open("/chat/abc"), None);
        assert_eq!(page_open("/chat/abc/details"), None);
        assert_eq!(page_open("/chat/abc/chats?character=1").as_deref(), Some("/?character=1"));
        assert_eq!(page_open("/chat/abc/presets/1").as_deref(), Some("/presets/1"));
        assert_eq!(page_open("/presets").as_deref(), Some("/presets"));
    }

    #[test]
    fn params() {
        assert_eq!(with_param("/characters/1", "tab", "card"), "/characters/1?tab=card");
        assert_eq!(
            with_param("/characters?q=a&tab=chats&c=1", "tab", "card"),
            "/characters?q=a&c=1&tab=card"
        );
    }

    #[test]
    fn chats_carry_the_page_along() {
        assert_eq!(chat_href("b", "/"), "/chat/b/chats");
        assert_eq!(chat_href("b", "/?character=1"), "/chat/b/chats?character=1");
        assert_eq!(chat_href("b", "/characters?q=ak&c=1"), "/chat/b/characters?q=ak&c=1");
        assert_eq!(chat_href("b", "/chat/a"), "/chat/b");
        assert_eq!(chat_href("b", "/chat/a/presets/3"), "/chat/b/presets/3");
        assert_eq!(chat_href("b", "/chat/a/details"), "/chat/b");
        assert_eq!(new_chat_href("b", "/characters?c=1"), "/chat/b/details");
        assert_eq!(new_chat_href("b", "/chat/a/chats"), "/chat/b/details");
        assert_eq!(new_chat_href("b", "/chat/a/details"), "/chat/b/details");
        assert_eq!(new_chat_href("b", "/chat/a"), "/chat/b");
        assert_eq!(new_chat_href("b", ""), "/chat/b");
        assert_eq!(close_chat_href("/chat/a"), "/");
        assert_eq!(close_chat_href("/chat/a/chats?character=1"), "/?character=1");
        assert_eq!(close_chat_href("/chat/a/chats"), "/");
        assert_eq!(close_chat_href("/chat/a/characters?c=1"), "/characters?c=1");
        assert_eq!(close_chat_href("/chat/a/prompt"), "/");
    }
}
