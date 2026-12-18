//! What every list page has: a search, a choice of order, and pages.
//!
//! A page's list keeps its search and page in the address (`?q=`,
//! `?page=`), so Back comes back to them; a list within something else
//! (a dialog) keeps them to itself. The order and how many go on a page are
//! the user's settings, per list ([`UserSettings::lists`]).

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_query_map;
use shima_protocol::settings::{ListPrefs, UserSettings};
use shima_protocol::ws::Resource;

use crate::api;
use crate::panel::{Here, Links, links, page_shown, with_param};
use crate::socket::Socket;
use crate::tokens::format_count;
use crate::util::scroller_of;

/// The page sizes to choose from.
const PER_PAGE: [usize; 4] = [25, 50, 100, 200];

/// The users' list settings, loaded once (see [`provide`]).
#[derive(Clone, Copy)]
struct Prefs(RwSignal<std::collections::BTreeMap<String, ListPrefs>>);

/// Loads the list settings, for every page below (once, when logged in).
pub fn provide() {
    let socket = expect_context::<Socket>();
    let loaded = LocalResource::new(move || {
        socket.version(Resource::Settings);
        api::settings()
    });
    let prefs = RwSignal::new(std::collections::BTreeMap::default());
    Effect::new(move |_| {
        if let Some(Ok(s)) = loaded.get() {
            prefs.set(s.lists);
        }
    });
    provide_context(Prefs(prefs));
}

/// One way to order a list: its name (as saved) and how it's shown.
pub type Sort = (&'static str, &'static str);

/// What was used last first (see [`crate::recent`]), or by name.
pub const BY_USE: &[Sort] = &[("used", "Last used"), ("name", "Name")];

/// A list's search, order and page. Make one with [`Listing::new`] (or
/// [`Listing::local`]) when the list is made; show [`ListBar`] above the
/// list and [`Pager`] below it, and give the list's items to
/// [`Listing::page`].
#[derive(Clone, Copy)]
pub struct Listing {
    /// Its name in the settings.
    name: &'static str,
    /// The first is the default.
    sorts: &'static [Sort],
    per_page_default: usize,
    /// What's searched for.
    pub query: Signal<String>,
    /// The page shown, from 0.
    page: Signal<usize>,
    prefs: Prefs,
    kept: Kept,
}

/// Where a list's search and page are kept.
#[derive(Clone, Copy)]
enum Kept {
    Address { links: Links, here: Here },
    Local { query: RwSignal<String>, page: RwSignal<usize> },
}

impl Listing {
    /// A page's list, with its search and page in the address.
    pub fn new(name: &'static str, sorts: &'static [Sort], per_page: usize) -> Self {
        let query = use_query_map();
        Self {
            name,
            sorts,
            per_page_default: per_page,
            query: Memo::new(move |_| query.read().get("q").unwrap_or_default()).into(),
            page: Memo::new(move |_| {
                query
                    .read()
                    .get("page")
                    .and_then(|p| p.parse::<usize>().ok())
                    .map_or(0, |p| p.saturating_sub(1))
            })
            .into(),
            prefs: expect_context(),
            kept: Kept::Address { links: links(), here: Here::new() },
        }
    }

    /// A list within something else, keeping its search and page to
    /// itself.
    pub fn local(name: &'static str, sorts: &'static [Sort], per_page: usize) -> Self {
        let (query, page) = (RwSignal::new(String::new()), RwSignal::new(0));
        Self {
            name,
            sorts,
            per_page_default: per_page,
            query: query.into(),
            page: page.into(),
            prefs: expect_context(),
            kept: Kept::Local { query, page },
        }
    }

    fn saved<T>(self, f: impl FnOnce(Option<&ListPrefs>) -> T) -> T {
        self.prefs.0.with(|p| f(p.get(self.name)))
    }

    /// The name of the order chosen (tracked).
    pub fn sort(self) -> &'static str {
        let saved = self.saved(|p| p.and_then(|p| p.sort.clone()));
        self.sorts.iter().find(|(name, _)| Some(*name) == saved.as_deref()).unwrap_or(&self.sorts[0]).0
    }

    /// How many go on a page (tracked).
    pub fn per_page(self) -> usize {
        self.saved(|p| p.and_then(|p| p.per_page))
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| PER_PAGE.contains(n))
            .unwrap_or(self.per_page_default)
    }

    /// A new search, from the first page.
    pub fn set_query(self, q: &str) {
        match self.kept {
            Kept::Address { links, here } => {
                let here = page_shown(&untrack(|| here.get()));
                let here = without_param(&without_param(&here, "page"), "q");
                let href = if q.is_empty() {
                    here
                } else {
                    with_param(&here, "q", &String::from(js_sys::encode_uri_component(q)))
                };
                links.replace(&href);
            }
            Kept::Local { query, page } => {
                query.set(q.to_owned());
                page.set(0);
            }
        }
    }

    fn set_page(self, page: usize) {
        match self.kept {
            Kept::Address { links, here } => {
                let here = without_param(&page_shown(&untrack(|| here.get())), "page");
                let href = if page > 0 { with_param(&here, "page", &(page + 1).to_string()) } else { here };
                links.replace(&href);
            }
            Kept::Local { page: shown, .. } => shown.set(page),
        }
    }

    /// Change the saved settings for this list; back to the first page.
    fn save(self, change: impl Fn(&mut ListPrefs) + Copy + 'static) {
        let name = self.name;
        let apply = move |lists: &mut std::collections::BTreeMap<String, ListPrefs>| {
            let prefs = lists.entry(name.to_owned()).or_default();
            change(prefs);
            if *prefs == ListPrefs::default() {
                lists.remove(name);
            }
        };
        self.prefs.0.update(apply);
        self.set_page(0);
        spawn_local(async move {
            let _ = api::update_settings(|s: &mut UserSettings| apply(&mut s.lists)).await;
        });
    }

    fn set_sort(self, sort: &'static str) {
        let default = self.sorts[0].0;
        self.save(move |p| p.sort = (sort != default).then(|| sort.to_owned()));
    }

    fn set_per_page(self, n: usize) {
        let default = self.per_page_default;
        self.save(move |p| p.per_page = (n != default).then(|| u32::try_from(n).unwrap_or(100)));
    }

    /// Keeps those of `items` with the search's words in their `fields`
    /// (tracked).
    pub fn search<T>(self, items: &mut Vec<T>, fields: impl Fn(&T) -> Vec<String>) {
        let q = self.query.get();
        if !q.trim().is_empty() {
            items.retain(|t| matches(&q, fields(t).iter().map(String::as_str)));
        }
    }

    /// The page shown of `items` (searched and sorted already), and how
    /// many there are in all (tracked).
    pub fn page<T>(self, items: Vec<T>) -> (Vec<T>, usize) {
        let total = items.len();
        let per_page = self.per_page();
        let last = total.saturating_sub(1) / per_page;
        let page = self.page.get().min(last);
        (items.into_iter().skip(page * per_page).take(per_page).collect(), total)
    }
}

/// `here` (a path with its query) without the query parameter `key`.
fn without_param(here: &str, key: &str) -> String {
    let (path, query) = here.split_once('?').unwrap_or((here, ""));
    let parts: Vec<&str> =
        query.split('&').filter(|p| !p.is_empty() && p.split('=').next() != Some(key)).collect();
    if parts.is_empty() { path.to_owned() } else { format!("{path}?{}", parts.join("&")) }
}

/// Whether every word of `query` is in one of `fields` (case aside).
pub fn matches<'a>(query: &str, fields: impl IntoIterator<Item = &'a str>) -> bool {
    let fields: Vec<String> = fields.into_iter().map(str::to_lowercase).collect();
    query.to_lowercase().split_whitespace().all(|word| fields.iter().any(|f| f.contains(word)))
}

/// The search and the order, above a list. `children` go after them
/// (more ways to narrow the list, like the chats' character).
#[component]
pub fn ListBar(
    listing: Listing,
    /// What's listed, for the search's label: "characters".
    what: &'static str,
    #[prop(optional)] input: Option<NodeRef<leptos::html::Input>>,
    #[prop(optional, into)] on_key: Option<Callback<leptos::ev::KeyboardEvent>>,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    let input = input.unwrap_or_default();
    view! {
        <div class="list-bar">
            <input
                class="search"
                type="search"
                placeholder="Search"
                aria-label=format!("Search {}", what.to_lowercase())
                node_ref=input
                prop:value=move || listing.query.get()
                on:input=move |ev| listing.set_query(&event_target_value(&ev))
                on:keydown=move |ev| {
                    if let Some(f) = on_key {
                        f.run(ev);
                    }
                }
            />
            {children.map(|c| c())}
            {(listing.sorts.len() > 1).then(|| view! {
                <select class="list-sort" aria-label="Order" title="Order"
                    on:change=move |ev| {
                        let picked = event_target_value(&ev);
                        if let Some((name, _)) = listing.sorts.iter().find(|(n, _)| *n == picked) {
                            listing.set_sort(name);
                        }
                    }>
                    {listing.sorts.iter().map(|(name, label)| view! {
                        <option value=*name selected=move || listing.sort() == *name>{*label}</option>
                    }).collect_view()}
                </select>
            })}
        </div>
    }
}

/// Below a list: which of them are shown, the way to the others, and how
/// many go on a page. Nothing for a list that fits on the smallest page.
#[component]
pub fn Pager(listing: Listing, total: usize) -> impl IntoView {
    (total > PER_PAGE[0]).then(|| {
        let nav = NodeRef::<leptos::html::Nav>::new();
        // To another page, seen from its top.
        let turn = move |to: usize| {
            let scroller = nav.get_untracked().and_then(|n| scroller_of(&n));
            listing.set_page(to);
            if let Some(s) = scroller {
                s.set_scroll_top(0);
            }
        };
        let per_page = move || listing.per_page();
        let page = move || listing.page.get().min(total.saturating_sub(1) / per_page());
        let pages = move || total.div_ceil(per_page());
        let shown = move || {
            let first = page() * per_page();
            format!(
                "{}–{} of {}",
                format_count(first + 1),
                format_count((first + per_page()).min(total)),
                format_count(total)
            )
        };
        view! {
            <nav class="pager" aria-label="Pages" node_ref=nav>
                {move || (pages() > 1).then(|| view! {
                    <button class="secondary small" disabled=move || page() == 0
                        on:click=move |_| turn(page() - 1)>"Previous"</button>
                })}
                <span class="muted small">{shown}</span>
                {move || (pages() > 1).then(|| view! {
                    <button class="secondary small" disabled={move || page() + 1 >= pages()}
                        on:click=move |_| turn(page() + 1)>"Next"</button>
                })}
                <label class="muted small pager-size">
                    "Per page"
                    <select on:change=move |ev| {
                        if let Ok(n) = event_target_value(&ev).parse() {
                            listing.set_per_page(n);
                        }
                    }>
                        {PER_PAGE.map(|n| view! { <option value=n selected=move || per_page() == n>{n}</option> }).collect_view()}
                    </select>
                </label>
            </nav>
        }
    })
}

/// For a search that finds nothing.
pub fn no_match(listing: Listing) -> impl IntoView {
    view! { <p class="muted center">{move || format!("Nothing matches “{}”.", listing.query.get())}</p> }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_is_somewhere() {
        assert!(matches("aki tea", ["Aki", "Tea time"]));
        assert!(matches("", ["Aki"]));
        assert!(!matches("aki coffee", ["Aki", "Tea time"]));
    }

    #[test]
    fn a_parameter_comes_out() {
        assert_eq!(without_param("/x?q=a&page=2", "page"), "/x?q=a");
        assert_eq!(without_param("/x?page=2", "page"), "/x");
        assert_eq!(without_param("/x", "page"), "/x");
    }
}
