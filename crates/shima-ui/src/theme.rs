//! Themes: the one in use is applied to the whole app, and the pages to
//! make, change and choose them.
//!
//! A theme sets the stylesheet's color variables on the page's root. They
//! are also kept in localStorage, so index.html can set them before
//! anything is drawn.

use futures::FutureExt;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_params_map;
use shima_protocol::themes::{self, COLORS, DEFAULT_THEME, Palette, Theme};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::autosave::{Autosave, AutosaveBar, Spec};
use crate::color_picker::ColorPicker;
use crate::dialog::{Yes, confirm};
use crate::panel::links;
use crate::socket::Socket;
use crate::ui::{Actions, Ic, Icon, Menu, MenuItem, PageHeader};

const STORED_KEY: &str = "shima.theme";

/// The themes, the one in use, and the one being edited (shown instead).
#[derive(Clone, Copy)]
pub struct Themes {
    /// None until they're loaded.
    list: Memo<Option<Vec<Theme>>>,
    /// The chosen theme's id from the settings; none until they're loaded.
    chosen: Memo<Option<Uuid>>,
    /// Colors shown while a theme is edited.
    preview: RwSignal<Option<Palette>>,
}

impl Themes {
    pub fn list(self) -> Vec<Theme> {
        self.list.get().unwrap_or_default()
    }

    /// The theme in use, if it (still) exists; without one, the
    /// stylesheet's own colors are.
    pub fn in_use(self) -> Option<Theme> {
        let chosen = self.chosen.get().unwrap_or(DEFAULT_THEME);
        self.list().into_iter().find(|t| t.id == chosen)
    }

    fn in_use_id(self) -> Option<Uuid> {
        self.in_use().map(|t| t.id)
    }

    fn colors_in_use(self) -> Palette {
        self.in_use().map(|t| t.colors).unwrap_or_default()
    }
}

/// Use the theme `id` from now on.
fn use_theme(id: Uuid, error: RwSignal<Option<String>>) {
    spawn_local(async move {
        if let Err(e) = api::update_settings(move |s| s.theme_id = (id != DEFAULT_THEME).then_some(id)).await
        {
            error.set(Some(e));
        }
    });
}

/// Loads the themes and keeps the one in use applied.
pub fn provide() {
    let socket = expect_context::<Socket>();
    let list = LocalResource::new(move || {
        socket.version(Resource::Themes);
        api::list_themes()
    });
    let settings = LocalResource::new(move || {
        socket.version(Resource::Settings);
        api::settings()
    });
    let themes = Themes {
        list: Memo::new(move |_| list.get().and_then(Result::ok)),
        chosen: Memo::new(move |_| {
            settings.get().and_then(Result::ok).map(|s| s.theme_id.unwrap_or(DEFAULT_THEME))
        }),
        preview: RwSignal::new(None),
    };
    provide_context(themes);
    Effect::new(move |_| {
        if let Some(palette) = themes.preview.get() {
            apply(&palette, false);
        } else if themes.list.with(Option::is_some) && themes.chosen.with(Option::is_some) {
            apply(&themes.colors_in_use(), true);
        }
    });
}

/// Set the page's colors; `keep` also keeps them for the next load.
fn apply(palette: &Palette, keep: bool) {
    let css = palette.css();
    let document = document();
    if let Some(root) = document.document_element() {
        let _ = root.set_attribute("style", &css);
    }
    if let Ok(Some(meta)) = document.query_selector("meta[name=color-scheme]") {
        let _ = meta.set_attribute("content", if palette.is_light() { "light" } else { "dark" });
    }
    if keep && let Ok(Some(storage)) = window().local_storage() {
        let _ = storage.set_item(STORED_KEY, &css);
    }
}

/// A color as typed: `#abc`, `abc`, `#aabbcc` or `aabbcc`, any case.
fn parse_color(text: &str) -> Option<String> {
    let hex = text.trim().trim_start_matches('#').to_ascii_lowercase();
    let hex = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 => hex,
        _ => return None,
    };
    let color = format!("#{hex}");
    themes::is_color(&color).then_some(color)
}

/// A few of a theme's colors, side by side.
#[component]
fn Swatches(colors: Palette) -> impl IntoView {
    let style = format!("background: {}; border-color: {}", colors.background, colors.border);
    view! {
        <span class="theme-swatches" style=style aria-hidden="true">
            {[&colors.panel, &colors.text, &colors.accent, &colors.quote]
                .into_iter()
                .map(|c| view! { <span style=format!("background: {c}") /> })
                .collect_view()}
        </span>
    }
}

#[component]
pub fn ThemesPage() -> impl IntoView {
    let themes = expect_context::<Themes>();
    let error = RwSignal::new(None::<String>);
    let links = links();
    let copy = move |from: Theme, name: String| {
        spawn_local(async move {
            let theme = Theme { name, ..from };
            match api::create_theme(&theme).await {
                Ok(t) => links.go(&format!("/themes/{}", t.id)),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let create = move |_| {
        copy(Theme { colors: themes.colors_in_use(), ..Theme::new("") }, "New theme".into());
    };
    // Each built-in theme, to put back as it came.
    let restore_items = move || {
        let list = themes.list();
        themes::built_in()
            .into_iter()
            .map(|original| {
                let id = original.id;
                let current = list.iter().find(|t| t.id == id);
                let changed = current.is_some_and(|t| t.name != original.name || t.colors != original.colors);
                let restore = move || {
                    spawn_local(async move {
                        if let Err(e) = api::restore_theme(id).await {
                            error.set(Some(e));
                        }
                    });
                };
                let name = original.name.clone();
                let item = MenuItem::new(format!("Restore {}", original.name), Ic::Regenerate, move || {
                    if changed {
                        let question =
                            format!("Put {name} back as it came? Your changes to it will be lost.");
                        confirm(question, Yes::Danger("Restore"), restore);
                    } else {
                        restore();
                    }
                });
                match current {
                    None => item.note("deleted", None),
                    Some(_) if changed => item.note("changed", None),
                    Some(_) => item.note("as it came", None),
                }
            })
            .collect()
    };

    view! {
        <div class="stack narrow">
            <PageHeader>
                <h1>"Themes"</h1>
                <Actions slot>
                    <button on:click=create title="A new theme, starting from the colors in use">"New theme"</button>
                    <Menu items=restore_items title="Built-in themes" />
                </Actions>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            {move || {
                if themes.list.with(Option::is_none) {
                    return view! { <p class="muted">"Loading…"</p> }.into_any();
                }
                let list = themes.list();
                if list.is_empty() {
                    return view! {
                        <p class="muted center">"No themes. The built-in ones can be restored from the menu at the top."</p>
                    }.into_any();
                }
                let in_use = themes.in_use_id();
                view! {
                    <ul class="list card flush themes">
                        {list.into_iter().map(|t| {
                            let id = t.id;
                            let name = t.name.clone();
                            let copy_it = {
                                let t = t.clone();
                                move |_| copy(t.clone(), format!("{} (copy)", t.name))
                            };
                            let delete = move |_| {
                                confirm("Delete this theme?", Yes::Danger("Delete"), move || {
                                    spawn_local(async move {
                                        if let Err(e) = api::delete_theme(id).await {
                                            error.set(Some(e));
                                        }
                                    });
                                });
                            };
                            view! {
                                <li>
                                    <div class="list-item" data-theme=name.clone()>
                                        <a class="grow row theme-name" href=links.to(&format!("/themes/{id}"))>
                                            <Swatches colors=t.colors.clone() />
                                            <span class="grow row tight theme-text">
                                                <strong class="clamp">{t.name.clone()}</strong>
                                                {(Some(id) == in_use).then(|| view! { <span class="tag">"in use"</span> })}
                                            </span>
                                        </a>
                                        {(Some(id) != in_use).then(|| view! {
                                            <button class="secondary small" on:click=move |_| use_theme(id, error)>"Use"</button>
                                        })}
                                        <button class="icon" title="Copy" on:click=copy_it><Icon icon=Ic::Copy /></button>
                                        <button class="icon" title="Delete" on:click=delete><Icon icon=Ic::Trash /></button>
                                    </div>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                }.into_any()
            }}
        </div>
    }
}

#[component]
pub fn ThemePage() -> impl IntoView {
    let params = use_params_map();
    let id = Memo::new(move |_| params.read().get("id").and_then(|s| Uuid::parse_str(&s).ok()));
    move || match id.get() {
        Some(id) => {
            // Loaded once: the editor keeps its own copy, saved as it changes.
            let theme = LocalResource::new(move || api::theme(id));
            view! {
                <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                    {move || theme.get().map(|r| match r {
                        Ok(t) => view! { <ThemeEditor initial=t.value version=t.version /> }.into_any(),
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    })}
                </Transition>
            }
            .into_any()
        }
        None => view! { <p class="muted center">"No such theme."</p> }.into_any(),
    }
}

#[component]
fn ThemeEditor(initial: Theme, version: Option<String>) -> impl IntoView {
    let themes = expect_context::<Themes>();
    let links = links();
    let id = initial.id;
    let theme = RwSignal::new(initial);
    let error = RwSignal::new(None::<String>);
    let auto = Autosave::new(Spec {
        label: "the theme".into(),
        resource: Resource::Themes,
        version,
        read: Box::new(move || theme.get()),
        write: Box::new(move |t| {
            let _ = theme.try_set(t);
        }),
        save: Box::new(move |t, version| {
            async move { api::update_theme(id, &t, version.as_deref()).await }.boxed_local()
        }),
        load: Box::new(move || api::theme(id).boxed_local()),
    });
    // The app is shown in this theme while it's edited.
    Effect::new(move |_| themes.preview.set(Some(theme.with(|t| t.colors.clone()))));
    on_cleanup(move || {
        let _ = themes.preview.try_set(None);
    });
    let edit = move |f: &dyn Fn(&mut Theme)| theme.update(|t| f(t));
    let in_use = move || themes.in_use_id() == Some(id);
    let delete = move |_| {
        confirm("Delete this theme?", Yes::Danger("Delete"), move || {
            spawn_local(async move {
                match api::delete_theme(id).await {
                    Ok(()) => links.back("/themes"),
                    Err(e) => error.set(Some(e)),
                }
            });
        });
    };

    view! {
        <div class="stack narrow">
            <PageHeader back="/themes">
                <input
                    class="grow title-input"
                    aria-label="Theme name"
                    prop:value=move || theme.with(|t| t.name.clone())
                    on:input=move |ev| {
                        let name = event_target_value(&ev);
                        edit(&|t| t.name.clone_from(&name));
                    }
                />
                <Actions slot>
                    <AutosaveBar auto />
                </Actions>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            {move || (!in_use()).then(|| view! {
                <div class="row theme-use">
                    <p class="muted small grow">"You're seeing this theme while you edit it."</p>
                    <button class="small" on:click=move |_| use_theme(id, error)>"Use this theme"</button>
                </div>
            })}

            <section class="card stack">
                <h2>"Colors"</h2>
                <div class="theme-colors">
                    {COLORS.iter().map(|c| {
                        let value = move || theme.with(|t| (c.get)(&t.colors).clone());
                        let set = move |text: &str| {
                            let Some(color) = parse_color(text) else { return false };
                            edit(&|t| (c.get_mut)(&mut t.colors).clone_from(&color));
                            true
                        };
                        // The theme's other colors, to pick from.
                        let others = Signal::derive(move || theme.with(|t| {
                            COLORS.iter().filter(|o| o.var != c.var).map(|o| (o.get)(&t.colors).clone()).collect::<Vec<_>>()
                        }));
                        view! {
                            <div class="theme-color">
                                <ColorPicker value=Signal::derive(value) label=c.label swatches=others
                                    on_change=move |hex| { set(&hex); } />
                                <span class="grow option-text">
                                    <span>{c.label}</span>
                                    {(!c.hint.is_empty()).then(|| view! { <span class="muted small">{c.hint}</span> })}
                                </span>
                                <input class="mono theme-hex" spellcheck="false" aria-label=format!("{} as hex", c.label)
                                    prop:value=value
                                    on:change=move |ev| {
                                        let input = event_target::<web_sys::HtmlInputElement>(&ev);
                                        if !set(&input.value()) {
                                            input.set_value(&value());
                                        }
                                    } />
                            </div>
                        }
                    }).collect_view()}
                </div>
            </section>

            <div class="row">
                <button class="danger secondary" on:click=delete>"Delete"</button>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_as_typed() {
        assert_eq!(parse_color("#ABC").as_deref(), Some("#aabbcc"));
        assert_eq!(parse_color(" 12ab9F ").as_deref(), Some("#12ab9f"));
        assert_eq!(parse_color("#12ab9"), None);
        assert_eq!(parse_color("red"), None);
    }
}
