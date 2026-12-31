//! Themes and layouts: how the app looks. Each kind has a list of its own,
//! one in use (from the settings), and an editor that shows the app as
//! it's edited. This is what the two kinds share; `theme.rs` and
//! `layout.rs` are what each has of its own.
//!
//! The one in use is applied by a `<style>` element of its own, and
//! classes on the page's root. They're also kept in localStorage,
//! so index.html can apply them before anything is drawn.

use futures::FutureExt;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_params_map;
use serde::{Deserialize, Serialize};
use shima_protocol::settings::UserSettings;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::autosave::{Autosave, AutosaveBar, Spec};
use crate::dialog::{Yes, confirm};
use crate::list::{ListBar, Listing, Pager, Sort, no_match};
use crate::panel::links;
use crate::socket::Socket;
use crate::ui::{Actions, Ic, Icon, Menu, MenuItem, PageHeader};

/// A kind of look: themes or layouts.
pub trait Look: api::Library + PartialEq + Send + Sync {
    /// What one is called: "theme".
    const WHAT: &'static str;
    /// The list's title: "Themes".
    const TITLE: &'static str;
    /// The list's page: "/themes".
    const PAGE: &'static str;
    const RESOURCE: Resource;
    /// The one used when none is chosen.
    const DEFAULT: Uuid;
    /// Where it's applied: the `<style>` element's id and the localStorage
    /// key's end.
    const KEY: &'static str;

    fn id(&self) -> Uuid;
    fn name(&self) -> &str;
    fn set_name(&mut self, name: String);
    /// A new one, as shima looks without one.
    fn plain(name: &str) -> Self;
    fn built_in() -> Vec<Self>;
    /// The built-in one it's exactly, if any (the server links them).
    fn built_in_id(&self) -> Option<Uuid>;
    /// When it was last changed.
    fn updated_at(&self) -> u64;
    fn chosen(settings: &UserSettings) -> Option<Uuid>;
    fn choose(settings: &mut UserSettings, id: Option<Uuid>);
    /// The stylesheet's variables it sets.
    fn css(&self) -> String;
    /// Every class one can give the page's root.
    const CLASSES: &'static [&'static str];
    /// The classes it gives the page's root.
    fn classes(&self) -> Vec<&'static str>;
    /// Done after it's applied (themes set the browser's color scheme).
    fn applied(&self) {}
    /// A small picture of it, for its row in the list.
    fn preview(&self) -> AnyView;
    /// Its settings, in the editor (its name aside).
    fn editor(item: RwSignal<Self>) -> AnyView;
}

/// One kind's list, the one in use, and the one being edited (shown
/// instead).
pub struct Looks<T: Look> {
    /// None until they're loaded.
    list: Memo<Option<Vec<T>>>,
    /// The chosen one's id from the settings; none until they're loaded.
    chosen: Memo<Option<Uuid>>,
    /// Shown while it's edited.
    preview: RwSignal<Option<T>>,
}

// By hand: deriving would ask for `T: Copy`, which signals don't need.
#[allow(clippy::expl_impl_clone_on_copy)]
impl<T: Look> Clone for Looks<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: Look> Copy for Looks<T> {}

impl<T: Look> Looks<T> {
    pub fn list(self) -> Vec<T> {
        self.list.get().unwrap_or_default()
    }

    /// The one in use, if it (still) exists; without one, the stylesheet's
    /// own look is.
    pub fn in_use(self) -> Option<T> {
        let chosen = self.chosen.get().unwrap_or(T::DEFAULT);
        self.list.with(|l| l.as_ref().and_then(|l| l.iter().find(|t| t.id() == chosen).cloned()))
    }

    /// What's shown: the one being edited, else the one in use.
    pub fn shown(self) -> Option<T> {
        self.preview.get().or_else(|| self.in_use())
    }

    fn in_use_id(self) -> Option<Uuid> {
        self.in_use().map(|t| t.id())
    }
}

/// Use `id` from now on.
fn use_look<T: Look>(id: Uuid, error: RwSignal<Option<String>>) {
    spawn_local(async move {
        if let Err(e) = api::update_settings(move |s| T::choose(s, (id != T::DEFAULT).then_some(id))).await {
            error.set(Some(e));
        }
    });
}

/// Loads `T`'s list and keeps the one in use applied.
pub fn provide<T: Look>() {
    let socket = expect_context::<Socket>();
    let list = LocalResource::new(move || {
        socket.version(T::RESOURCE);
        api::list_of::<T>()
    });
    let settings = LocalResource::new(move || {
        socket.version(Resource::Settings);
        api::settings()
    });
    let looks = Looks::<T> {
        list: Memo::new(move |_| list.get().and_then(Result::ok)),
        chosen: Memo::new(move |_| {
            settings.get().and_then(Result::ok).map(|s| T::chosen(&s).unwrap_or(T::DEFAULT))
        }),
        preview: RwSignal::new(None),
    };
    provide_context(looks);
    Effect::new(move |_| {
        if let Some(it) = looks.preview.get() {
            apply(&it, false);
        } else if looks.list.with(Option::is_some) && looks.chosen.with(Option::is_some) {
            apply(&looks.in_use().unwrap_or_else(|| T::plain("")), true);
        }
    });
}

/// What index.html applies before anything is drawn.
#[derive(Serialize, Deserialize)]
struct Stored {
    css: String,
    classes: String,
}

/// Show the page in `it`; `keep` also keeps it for the next load.
fn apply<T: Look>(it: &T, keep: bool) {
    let document = document();
    let id = format!("shima-{}", T::KEY);
    let style = document.get_element_by_id(&id).or_else(|| {
        let el = document.create_element("style").ok()?;
        el.set_id(&id);
        document.head()?.append_child(&el).ok()?;
        Some(el)
    });
    let css = it.css();
    if let Some(style) = style {
        // `html:root` outdoes the stylesheet's own `:root`.
        style.set_text_content(Some(&format!("html:root {{ {css} }}")));
    }
    let classes = it.classes();
    if let Some(root) = document.document_element() {
        let list = root.class_list();
        for class in T::CLASSES {
            let _ = list.toggle_with_force(class, classes.contains(class));
        }
    }
    it.applied();
    if keep && let Ok(Some(storage)) = window().local_storage() {
        let stored = serde_json::to_string(&Stored { css, classes: classes.join(" ") }).unwrap_or_default();
        let _ = storage.set_item(&format!("shima.{}", T::KEY), &stored);
    }
}

const LOOK_SORTS: &[Sort] = &[("name", "Name"), ("changed", "Last changed")];

/// A kind's list (a page of its own).
pub fn looks_page<T: Look>() -> impl IntoView {
    let looks = expect_context::<Looks<T>>();
    let error = RwSignal::new(None::<String>);
    let links = links();
    let listing = Listing::new(T::PAGE.trim_start_matches('/'), LOOK_SORTS, 100);
    let opened = move |made: Result<T, String>| match made {
        Ok(t) => links.go(&format!("{}/{}", T::PAGE, t.id())),
        Err(e) => error.set(Some(e)),
    };
    let copy = move |id: Uuid, name: String| {
        spawn_local(async move { opened(api::copy_in::<T>(id, &name).await) });
    };
    // A new one: a copy of the one in use, or shima's own look.
    let create = move |_| {
        let name = format!("New {}", T::WHAT);
        match looks.in_use_id() {
            Some(id) => copy(id, name),
            None => spawn_local(async move { opened(api::create_in(&T::plain(&name)).await) }),
        }
    };
    // Each built-in one, to import again; not while one just like it is
    // here.
    let import_items = move || {
        let list = looks.list();
        T::built_in()
            .into_iter()
            .map(|original| {
                let id = original.id();
                let here = list.iter().any(|t| t.built_in_id() == Some(id));
                MenuItem::new(format!("Import {}", original.name()), Ic::Download, move || {
                    spawn_local(async move {
                        if let Err(e) = api::restore_in::<T>(id).await {
                            error.set(Some(e));
                        }
                    });
                })
                .disabled(here)
                .note(if here { "already here" } else { "built in" }, None)
            })
            .collect()
    };
    let new_title = format!("A new {}, starting from the one in use", T::WHAT);
    let empty = format!(
        "No {}. The built-in ones can be imported from the menu at the top.",
        T::TITLE.to_lowercase()
    );

    view! {
        <div class="stack narrow">
            <PageHeader>
                <h1>{T::TITLE}</h1>
                <Actions slot>
                    <button on:click=create title=new_title.clone()>{format!("New {}", T::WHAT)}</button>
                    <Menu items=import_items title="Built-in ones" />
                </Actions>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            {move || looks.list.with(|l| l.as_ref().is_some_and(|l| !l.is_empty())).then(|| view! {
                <ListBar listing what=T::TITLE />
            })}
            {move || {
                if looks.list.with(Option::is_none) {
                    return view! { <p class="muted">"Loading…"</p> }.into_any();
                }
                let mut list = looks.list();
                if list.is_empty() {
                    return view! { <p class="muted center">{empty.clone()}</p> }.into_any();
                }
                // By name, as they come.
                if listing.sort() == "changed" {
                    list.sort_by_key(|t| std::cmp::Reverse(t.updated_at()));
                }
                listing.search(&mut list, |t| vec![t.name().to_owned()]);
                if list.is_empty() {
                    return no_match(listing).into_any();
                }
                let (list, total) = listing.page(list);
                let in_use = looks.in_use_id();
                view! {
                    <ul class="list card flush looks">
                        {list.into_iter().map(|t| {
                            let id = t.id();
                            let name = t.name().to_owned();
                            let built_in = t.built_in_id().is_some();
                            let copy_it = {
                                let name = name.clone();
                                move |_| copy(id, format!("{name} (copy)"))
                            };
                            let delete = move |_| {
                                confirm(format!("Delete this {}?", T::WHAT), Yes::Danger("Delete"), move || {
                                    spawn_local(async move {
                                        if let Err(e) = api::delete_in::<T>(id).await {
                                            error.set(Some(e));
                                        }
                                    });
                                });
                            };
                            view! {
                                <li>
                                    <div class="list-item" data-look=name.clone()>
                                        <a class="grow row look-name" href=links.to(&format!("{}/{id}", T::PAGE))>
                                            {t.preview()}
                                            <span class="grow look-text">
                                                <span class="row tight look-title">
                                                    <strong class="clamp">{name.clone()}</strong>
                                                    {(Some(id) == in_use).then(|| view! { <span class="tag">"in use"</span> })}
                                                </span>
                                                {built_in.then(|| view! { <span class="muted small">"Built in"</span> })}
                                            </span>
                                        </a>
                                        {(Some(id) != in_use).then(|| view! {
                                            <button class="secondary small" on:click={move |_| use_look::<T>(id, error)}>"Use"</button>
                                        })}
                                        <button class="icon" title="Copy" on:click=copy_it><Icon icon=Ic::Copy /></button>
                                        <button class="icon" title="Delete" on:click=delete><Icon icon=Ic::Trash /></button>
                                    </div>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                    <Pager listing total />
                }.into_any()
            }}
        </div>
    }
}

/// One's editor (a page of its own).
pub fn look_page<T: Look>() -> impl IntoView {
    let params = use_params_map();
    let id = Memo::new(move |_| params.read().get("id").and_then(|s| Uuid::parse_str(&s).ok()));
    move || match id.get() {
        Some(id) => {
            // Loaded once: the editor keeps its own copy, saved as it changes.
            let item = LocalResource::new(move || api::one_of::<T>(id));
            view! {
                <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                    {move || item.get().map(|r| match r {
                        Ok(t) => view! { <LookEditor<T> initial=t.value version=t.version /> }.into_any(),
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    })}
                </Transition>
            }
            .into_any()
        }
        None => view! { <p class="muted center">{format!("No such {}.", T::WHAT)}</p> }.into_any(),
    }
}

#[component]
fn LookEditor<T: Look>(initial: T, version: Option<String>) -> impl IntoView {
    let looks = expect_context::<Looks<T>>();
    let links = links();
    let id = initial.id();
    let item = RwSignal::new(initial);
    let error = RwSignal::new(None::<String>);
    let auto = Autosave::new(Spec {
        label: format!("the {}", T::WHAT),
        resource: Some(T::RESOURCE),
        version,
        read: Box::new(move || item.get()),
        write: Box::new(move |t| {
            let _ = item.try_set(t);
        }),
        save: Box::new(move |t, version| {
            async move { api::update_in(id, &t, version.as_deref()).await }.boxed_local()
        }),
        load: Box::new(move || api::one_of::<T>(id).boxed_local()),
    });
    // The app is shown this way while it's edited.
    Effect::new(move |_| looks.preview.set(Some(item.get())));
    on_cleanup(move || {
        let _ = looks.preview.try_set(None);
    });
    let in_use = move || looks.in_use_id() == Some(id);
    let delete = move |_| {
        confirm(format!("Delete this {}?", T::WHAT), Yes::Danger("Delete"), move || {
            spawn_local(async move {
                match api::delete_in::<T>(id).await {
                    Ok(()) => links.back(T::PAGE),
                    Err(e) => error.set(Some(e)),
                }
            });
        });
    };

    view! {
        <div class="stack narrow">
            <PageHeader back=T::PAGE>
                <input
                    class="grow title-input"
                    aria-label=format!("{} name", T::WHAT)
                    prop:value=move || item.with(|t| t.name().to_owned())
                    on:input=move |ev| {
                        let name = event_target_value(&ev);
                        item.update(|t| t.set_name(name));
                    }
                />
                <Actions slot>
                    <AutosaveBar auto />
                </Actions>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            {move || (!in_use()).then(|| view! {
                <div class="row look-use">
                    <p class="muted small grow">{format!("You're seeing this {} while you edit it.", T::WHAT)}</p>
                    <button class="small" on:click={move |_| use_look::<T>(id, error)}>{format!("Use this {}", T::WHAT)}</button>
                </div>
            })}
            {T::editor(item)}
            <div class="row">
                <button class="danger secondary" on:click=delete>"Delete"</button>
            </div>
        </div>
    }
}

/// A number setting with a slider and a box beside it.
#[component]
pub fn NumberSetting(
    label: &'static str,
    #[prop(optional)] hint: &'static str,
    #[prop(into)] value: Signal<u32>,
    on_change: impl Fn(u32) + Copy + Send + Sync + 'static,
    min: u32,
    max: u32,
    #[prop(optional)] step: Option<u32>,
    /// After the number: "px", "%".
    unit: &'static str,
) -> impl IntoView {
    let set = move |text: String| {
        if let Ok(n) = text.trim().parse::<u32>() {
            on_change(n.clamp(min, max));
        }
    };
    view! {
        <label class="look-setting">
            <span class="grow option-text">
                <span>{label}</span>
                {(!hint.is_empty()).then(|| view! { <span class="muted small">{hint}</span> })}
            </span>
            <input type="range" min=min max=max step=step.unwrap_or(1) aria-label=label
                prop:value=move || value.get()
                on:input=move |ev| set(event_target_value(&ev)) />
            <span class="look-number">
                <input class="mono" inputmode="numeric" aria-label=format!("{label} as a number")
                    prop:value=move || value.get()
                    on:change=move |ev| {
                        let input = event_target::<web_sys::HtmlInputElement>(&ev);
                        set(input.value());
                        input.set_value(&value.get_untracked().to_string());
                    } />
                <span class="muted small">{unit}</span>
            </span>
        </label>
    }
}
