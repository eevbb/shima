//! The app's sections, and the sidebar that lists them.
//!
//! [`SECTIONS`] is the one list of them: the sidebar shows it, the side
//! panel (panel.rs) takes its pages from it, and a section's own page gets
//! its Back link from it. A new section is an entry here plus its routes
//! (main.rs).

use leptos::prelude::*;
use leptos_router::hooks::use_location;

use crate::panel::{self, Here};
use crate::socket::{ConnState, Socket};
use crate::ui::{Ic, Icon};

/// Where a section sits in the sidebar, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Story,
    Generation,
    /// At the bottom.
    App,
}

impl Group {
    fn heading(self) -> Option<&'static str> {
        match self {
            Group::Generation => Some("Generation"),
            Group::Story | Group::App => None,
        }
    }
}

#[derive(Debug)]
pub struct Section {
    /// Its page, e.g. `/connections`; its sub-pages are under it.
    pub path: &'static str,
    pub label: &'static str,
    pub icon: Ic,
    pub group: Group,
    /// The section it's part of, which its Back link goes to. A section
    /// with one isn't listed in the sidebar: its parent is marked instead.
    pub parent: Option<&'static str>,
}

/// The chats list, at `/`.
const CHATS: &str = "/";

pub const SECTIONS: &[Section] = &[
    Section { path: CHATS, label: "Chats", icon: Ic::Chats, group: Group::Story, parent: None },
    Section {
        path: "/characters",
        label: "Characters",
        icon: Ic::Characters,
        group: Group::Story,
        parent: None,
    },
    Section { path: "/personas", label: "Personas", icon: Ic::UserCircle, group: Group::Story, parent: None },
    Section {
        path: "/lorebooks",
        label: "Lorebooks",
        icon: Ic::Lorebooks,
        group: Group::Story,
        parent: None,
    },
    Section {
        path: "/connections",
        label: "Connections",
        icon: Ic::Plug,
        group: Group::Generation,
        parent: None,
    },
    Section {
        path: "/keys",
        label: "Keys",
        icon: Ic::Key,
        group: Group::Generation,
        parent: Some("/connections"),
    },
    Section { path: "/presets", label: "Presets", icon: Ic::Presets, group: Group::Generation, parent: None },
    Section { path: "/regexes", label: "Regexes", icon: Ic::Regex, group: Group::Generation, parent: None },
    Section { path: "/themes", label: "Themes", icon: Ic::Palette, group: Group::App, parent: None },
    Section { path: "/layouts", label: "Layouts", icon: Ic::Layout, group: Group::App, parent: None },
    Section { path: "/settings", label: "Settings", icon: Ic::Settings, group: Group::App, parent: None },
];

/// Whether `page` (a path, maybe with a query) is `section`'s page or one
/// under it.
fn within(section: &str, page: &str) -> bool {
    if section == CHATS {
        return page == "/" || page.starts_with("/?");
    }
    page.strip_prefix(section).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
}

/// The section `page` (a page's own path) is in.
pub fn section_of(page: &str) -> Option<&'static Section> {
    SECTIONS.iter().filter(|s| within(s.path, page)).max_by_key(|s| s.path.len())
}

fn by_path(path: &str) -> Option<&'static Section> {
    SECTIONS.iter().find(|s| s.path == path)
}

/// Whether `page` is one a chat's panel can show at the same path: in any
/// section but the chats list, which is at `/chats` there.
pub fn is_panel_page(page: &str) -> bool {
    section_of(page).is_some_and(|s| s.path != CHATS)
}

/// Where Back goes from `page`, by the sections alone: a section's own
/// page goes to the section it's part of, if any.
pub fn back_of(page: &str) -> Option<&'static str> {
    let path = page.split(['?', '#']).next().unwrap_or(page);
    by_path(path).and_then(|s| s.parent)
}

/// The sidebar entry to mark for `page`: its section, or the one that's
/// part of.
fn listed_of(page: &str) -> Option<&'static Section> {
    let mut s = section_of(page)?;
    while let Some(p) = s.parent.and_then(by_path) {
        s = p;
    }
    Some(s)
}

const COLLAPSED_KEY: &str = "shima.sidebar-collapsed";

fn storage() -> Option<web_sys::Storage> {
    window().local_storage().ok().flatten()
}

/// The dot showing the live connection to the server.
#[component]
fn LiveDot() -> impl IntoView {
    let socket = expect_context::<Socket>();
    move || match socket.state.get() {
        ConnState::Connected(_) => {
            view! { <span class="dot ok" title="Live connection to the server"></span> }
        }
        ConnState::Connecting => view! { <span class="dot" title="Connecting…"></span> },
        ConnState::Disconnected { .. } => {
            view! { <span class="dot bad" title="Disconnected, reconnecting…"></span> }
        }
    }
}

/// shima's mark (as `favicon.svg`), in the theme's colors: as the icon has
/// them in light and dark, by the theme's (not the system's).
#[component]
fn Logo() -> impl IntoView {
    const SHAPE: &str =
        "M35 0H283A35 35 0 0 1 283 70H55C48 80 38 88 22 92C29 84 31 76 30 69A35 35 0 0 1 35 0Z";
    view! {
        <svg class="logo" viewBox="-6.5 0 382 382" aria-hidden="true">
            <path class="a" d=SHAPE />
            <path class="b" d=SHAPE transform="translate(369 96) scale(-1 1)" />
            <path class="a" d=SHAPE transform="translate(0 193)" />
            <path class="b" d=SHAPE transform="translate(369 290) scale(-1 1)" />
        </svg>
    }
}

/// The sections down the side, and the page beside them. On a wide screen
/// the sidebar collapses to icons (remembered); on a phone it's a drawer
/// opened from a bar at the top. While a chat is open, a section opens in
/// its panel.
#[component]
pub fn Shell(children: Children) -> impl IntoView {
    let location = use_location();
    let here = Here::new();
    let character = expect_context::<crate::OpenChatCharacter>().0;
    let base = Memo::new(move |_| location.pathname.with(|p| panel::chat_base(p).map(str::to_owned)));
    // The page shown: the chat's panel's (the chats list for a chat alone),
    // or the page itself.
    let page = Memo::new(move |_| panel::page_shown(&here.get()));
    // A chat alone isn't in a section: nothing is marked.
    let current =
        Memo::new(move |_| panel::page_open(&here.get()).and_then(|p| listed_of(&p)).map(|s| s.path));
    let href = move |path: &'static str| match base.get() {
        Some(base) if path == CHATS => match character.get() {
            Some(c) => format!("{base}/chats?character={c}"),
            None => format!("{base}/chats"),
        },
        Some(base) => format!("{base}{path}"),
        None => path.to_owned(),
    };
    let collapsed = RwSignal::new(
        storage().and_then(|s| s.get_item(COLLAPSED_KEY).ok().flatten()).is_some_and(|v| v == "1"),
    );
    let toggle = move |_| {
        collapsed.update(|c| *c = !*c);
        if let Some(s) = storage() {
            let _ = s.set_item(COLLAPSED_KEY, if collapsed.get_untracked() { "1" } else { "0" });
        }
    };
    let drawer = RwSignal::new(false);
    // Any move closes the drawer: a pick, or the browser's back.
    Effect::new(move |_| {
        here.get();
        drawer.set(false);
    });
    let close_on_esc = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape" && drawer.get_untracked() {
            drawer.set(false);
        }
    });
    on_cleanup(move || close_on_esc.remove());

    let entry = move |s: &'static Section| {
        view! {
            <a
                href=move || href(s.path)
                title=s.label
                aria-current=move || (current.get() == Some(s.path)).then_some("page")
                on:click=move |_| drawer.set(false)
            >
                <Icon icon=s.icon />
                <span class="label">{s.label}</span>
            </a>
        }
    };
    let group = move |g: Group| {
        let entries: Vec<_> =
            SECTIONS.iter().filter(|s| s.group == g && s.parent.is_none()).map(entry).collect();
        view! {
            <div class="sidebar-group" class:bottom={g == Group::App}>
                {g.heading().map(|h| view! { <div class="sidebar-heading">{h}</div> })}
                {entries}
            </div>
        }
    };
    let title = move || listed_of(&page.get()).map_or("shima", |s| s.label);

    view! {
        <div class="shell" class:drawer-open=drawer>
            <nav class="sidebar" class:collapsed=collapsed aria-label="Sections">
                <div class="sidebar-top">
                    <a class="brand" href="/"><Logo />"shima"</a>
                    <button
                        type="button"
                        class="icon sidebar-toggle"
                        title=move || if collapsed.get() { "Expand the sidebar" } else { "Collapse the sidebar" }
                        aria-expanded=move || (!collapsed.get()).to_string()
                        on:click=toggle
                    >
                        <Icon icon=Ic::Sidebar />
                    </button>
                </div>
                {group(Group::Story)}
                {group(Group::Generation)}
                {group(Group::App)}
                <div class="sidebar-status"><LiveDot /></div>
            </nav>
            <div class="drawer-backdrop" on:click=move |_| drawer.set(false)></div>
            <div class="main">
                <header class="phone-bar">
                    <button
                        type="button"
                        class="icon"
                        title="Sections"
                        aria-label="Sections"
                        on:click=move |_| drawer.set(true)
                    >
                        <Icon icon=Ic::Menu />
                    </button>
                    <span class="phone-title">{title}</span>
                    <LiveDot />
                </header>
                {children()}
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_by_path() {
        let path = |p: &str| section_of(p).map(|s| s.path);
        assert_eq!(path("/"), Some("/"));
        assert_eq!(path("/?character=1"), Some("/"));
        assert_eq!(path("/connections/abc"), Some("/connections"));
        assert_eq!(path("/keys"), Some("/keys"));
        assert_eq!(path("/characters/1/lorebook?back=x"), Some("/characters"));
        assert_eq!(path("/presetsx"), None);
        assert_eq!(path("/chat/1"), None);
        assert_eq!(listed_of("/keys").map(|s| s.path), Some("/connections"));
    }

    #[test]
    fn parents_exist_and_back_follows_them() {
        for s in SECTIONS {
            if let Some(p) = s.parent {
                assert!(
                    by_path(p).is_some_and(|p| p.parent.is_none()),
                    "{} has a parent that isn't a section",
                    s.path
                );
            }
        }
        assert_eq!(back_of("/keys"), Some("/connections"));
        assert_eq!(back_of("/connections"), None);
        assert_eq!(back_of("/connections/abc"), None);
        assert_eq!(back_of("/personas"), None);
    }

    #[test]
    fn panel_pages() {
        assert!(is_panel_page("/presets"));
        assert!(is_panel_page("/keys"));
        assert!(!is_panel_page("/"));
        assert!(!is_panel_page("/?character=1"));
    }
}
