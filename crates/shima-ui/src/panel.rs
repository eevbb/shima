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

/// The pages that open in a chat's panel (and their sub-pages).
/// Elsewhere (the chats list, another chat) a link leaves the chat.
const PAGES: [&str; 5] = ["/characters", "/presets", "/lorebooks", "/settings", "/connections"];

fn is_page(path: &str) -> bool {
    PAGES.iter().any(|p| {
        path.strip_prefix(p).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
    })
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
}

type Navigate = Arc<dyn Fn(&str, NavigateOptions) + Send + Sync>;

pub fn links() -> Links {
    Links {
        base: use_context::<PanelBase>().map(|b| b.0),
        navigate: StoredValue::new(Arc::new(use_navigate())),
    }
}

impl Links {
    /// Where `path` (a page's own path, e.g. `/presets/<id>`) is shown.
    pub fn to(self, path: &str) -> String {
        match self.base {
            Some(base) if is_page(path) => format!("{}{path}", base.get_value()),
            _ => path.to_owned(),
        }
    }

    /// Goes to `path`, as a link to it would.
    pub fn go(self, path: &str) {
        self.navigate.get_value()(&self.to(path), NavigateOptions::default());
    }

    /// Goes to `path` in place of the current entry in the history (for
    /// what's kept in the address as it changes, like a search).
    pub fn replace(self, path: &str) {
        self.navigate.get_value()(
            &self.to(path),
            NavigateOptions { replace: true, ..NavigateOptions::default() },
        );
    }

    /// Whether the page is in a chat's panel.
    pub fn in_panel(self) -> bool {
        self.base.is_some()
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
    }
}
