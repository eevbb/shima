//! Themes: colors, fonts and the background. What every look has (the
//! list, the editor, applying the one in use) is in `looks.rs`.

use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::settings::UserSettings;
use shima_protocol::themes::{
    self, BLUR, COLORS, CORNERS, Color, DEFAULT_THEME, Style, TEXT_SIZES, Theme, Unset,
};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::color_picker::{ColorPicker, over_checkers, parse_hex};
use crate::looks::{Look, NumberSetting, picked_file};
use crate::ui::{Ic, Icon};

impl Look for Theme {
    const WHAT: &'static str = "theme";
    const TITLE: &'static str = "Themes";
    const PAGE: &'static str = "/themes";
    const RESOURCE: Resource = Resource::Themes;
    const DEFAULT: Uuid = DEFAULT_THEME;
    const KEY: &'static str = "theme";

    fn id(&self) -> Uuid {
        self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn set_name(&mut self, name: String) {
        self.name = name;
    }
    fn plain(name: &str) -> Self {
        Theme::new(name)
    }
    fn built_in() -> Vec<Self> {
        themes::built_in().into()
    }
    fn looks_like(&self, other: &Self) -> bool {
        Theme::looks_like(self, other)
    }
    fn chosen(settings: &UserSettings) -> Option<Uuid> {
        settings.theme_id
    }
    fn choose(settings: &mut UserSettings, id: Option<Uuid>) {
        settings.theme_id = id;
    }
    fn css(&self) -> String {
        Theme::css(self)
    }
    /// Blurring costs something: panels only do it when there's blur.
    const CLASSES: &'static [&'static str] = &["blurred"];
    fn classes(&self) -> Vec<&'static str> {
        if self.style.blur > 0 { vec!["blurred"] } else { Vec::new() }
    }
    /// The browser's own controls (scrollbars, date pickers) to match.
    fn applied(&self) {
        if let Ok(Some(meta)) = document().query_selector("meta[name=color-scheme]") {
            let _ = meta.set_attribute("content", if self.colors.is_light() { "light" } else { "dark" });
        }
    }

    /// A few of its colors, side by side.
    fn preview(&self) -> AnyView {
        let colors = &self.colors;
        let style = format!("background: {}; border-color: {}", colors.background, colors.border);
        let shown = ["--panel", "--text", "--accent", "--quote"].map(|var| colors.start(var));
        view! {
            <span class="theme-swatches" style=style aria-hidden="true">
                {shown.into_iter().map(|c| view! { <span style=format!("background: {}", over_checkers(&c)) /> }).collect_view()}
            </span>
        }
        .into_any()
    }

    fn editor(theme: RwSignal<Self>, error: RwSignal<Option<String>>) -> AnyView {
        view! {
            <section class="card stack">
                <h2>"Colors"</h2>
                <div class="theme-colors">
                    {COLORS.iter().map(|c| view! { <ColorRow c theme /> }).collect_view()}
                </div>
            </section>
            <StyleCard theme />
            <BackgroundCard theme error />
        }
        .into_any()
    }
}

/// One color: a picker, what it's for, and a box for its hex. An optional
/// one can be unset, and then says what it follows.
#[component]
fn ColorRow(c: &'static Color, theme: RwSignal<Theme>) -> impl IntoView {
    let own = move || theme.with(|t| (c.get)(&t.colors).cloned());
    let start = move || theme.with(|t| t.colors.start(c.var));
    let set = move |color: Option<String>| theme.update(|t| (c.set)(&mut t.colors, color));
    // What it is when unset.
    let unset_text = match c.unset {
        Unset::Never => None,
        Unset::Like(other) => {
            Some(format!("as {}", themes::color(other).map_or("", |o| o.label).to_lowercase()))
        }
        Unset::Own(says, _) => Some(says.to_owned()),
    };
    let optional = unset_text.is_some();
    // The theme's other colors, to pick from.
    let others = Signal::derive(move || {
        theme.with(|t| {
            COLORS.iter().filter(|o| o.var != c.var).filter_map(|o| t.colors.shown(o.var)).collect::<Vec<_>>()
        })
    });
    view! {
        <div class="theme-color" class:unset=move || own().is_none()>
            <ColorPicker value=Signal::derive(start) label=c.label swatches=others
                on_change=move |hex| set(Some(hex)) />
            <span class="grow option-text">
                <span>{c.label}</span>
                {(!c.hint.is_empty()).then(|| view! { <span class="muted small">{c.hint}</span> })}
                {move || own().is_none().then(|| unset_text.clone().map(|t| view! {
                    <span class="muted small">{format!("Unset: {t}")}</span>
                }))}
            </span>
            <input class="mono theme-hex" spellcheck="false" aria-label=format!("{} as hex", c.label)
                placeholder=if optional { "unset" } else { "" }
                prop:value=move || own().unwrap_or_default()
                on:change=move |ev| {
                    let input = event_target::<web_sys::HtmlInputElement>(&ev);
                    let text = input.value();
                    if optional && text.trim().is_empty() {
                        set(None);
                    } else if let Some(color) = parse_hex(&text) {
                        set(Some(color));
                    } else {
                        input.set_value(&own().unwrap_or_default());
                    }
                } />
            {optional.then(|| view! {
                <button class="icon small" title="Unset" aria-label=format!("Unset {}", c.label)
                    disabled=move || own().is_none()
                    on:click=move |_| set(None)>
                    <Icon icon=Ic::Close />
                </button>
            })}
        </div>
    }
}

/// Fonts offered by name, as CSS font lists; "" is the system's.
const FONTS: [(&str, &str); 4] = [
    ("", "The system's"),
    ("Georgia, \"Times New Roman\", serif", "Serif"),
    ("ui-rounded, \"SF Pro Rounded\", Nunito, sans-serif", "Rounded"),
    ("ui-monospace, \"Cascadia Code\", Consolas, monospace", "Monospace"),
];

/// Pick a font from [`FONTS`] or name one ("Other").
#[component]
fn FontSetting(
    label: &'static str,
    #[prop(into)] value: Signal<String>,
    on_change: impl Fn(String) + Copy + Send + Sync + 'static,
    /// What the first choice says ("The system's", "As the app's").
    plain: &'static str,
) -> impl IntoView {
    let offered = move |f: &str| FONTS.iter().any(|(css, _)| *css == f);
    let other = RwSignal::new(!offered(&value.get_untracked()));
    view! {
        <div class="look-setting">
            <span class="grow option-text">{label}</span>
            <div class="row tight font-setting">
                <select aria-label=label
                    on:change=move |ev| {
                        let picked = event_target_value(&ev);
                        if picked == "other" {
                            other.set(true);
                        } else {
                            other.set(false);
                            on_change(picked);
                        }
                    }>
                    {FONTS.iter().map(|(css, name)| {
                        let css = *css;
                        let name = if css.is_empty() { plain } else { name };
                        view! { <option value=css selected=move || !other.get() && value.get() == css>{name}</option> }
                    }).collect_view()}
                    <option value="other" selected=move || other.get()>"Other…"</option>
                </select>
                {move || other.get().then(|| view! {
                    <input aria-label=format!("{label}: its name") placeholder="A font's name"
                        prop:value=move || value.get()
                        on:change=move |ev| on_change(event_target_value(&ev)) />
                })}
            </div>
        </div>
    }
}

#[component]
fn StyleCard(theme: RwSignal<Theme>) -> impl IntoView {
    let get = move |f: fn(&Style) -> u32| Signal::derive(move || theme.with(|t| f(&t.style)));
    let edit = move |f: &dyn Fn(&mut Style)| theme.update(|t| f(&mut t.style));
    view! {
        <section class="card stack">
            <h2>"Style"</h2>
            <FontSetting label="Font" plain="The system's"
                value=Signal::derive(move || theme.with(|t| t.style.font.clone()))
                on_change=move |f| edit(&|s| s.font.clone_from(&f)) />
            <FontSetting label="Message font" plain="As the rest"
                value=Signal::derive(move || theme.with(|t| t.style.chat_font.clone()))
                on_change=move |f| edit(&|s| s.chat_font.clone_from(&f)) />
            <p class="muted small">"Fonts are named as your device knows them: one that isn't installed falls back to the system's."</p>
            <NumberSetting label="Message text size" value=get(|s| s.text_size) unit="px"
                min=TEXT_SIZES.0 max=TEXT_SIZES.1
                on_change=move |n| edit(&|s| s.text_size = n) />
            <NumberSetting label="Corners" hint="How round" value=get(|s| s.corners) unit="px"
                min=CORNERS.0 max=CORNERS.1
                on_change=move |n| edit(&|s| s.corners = n) />
            <NumberSetting label="Blur behind panels" hint="Seen through panels whose color is see-through (its A below 255)"
                value=get(|s| s.blur) unit="px" min=BLUR.0 max=BLUR.1
                on_change=move |n| edit(&|s| s.blur = n) />
        </section>
    }
}

#[component]
fn BackgroundCard(theme: RwSignal<Theme>, error: RwSignal<Option<String>>) -> impl IntoView {
    let get = move |f: fn(&Style) -> u32| Signal::derive(move || theme.with(|t| f(&t.style)));
    let edit = move |f: &dyn Fn(&mut Style)| theme.update(|t| f(&mut t.style));
    let id = theme.with_untracked(|t| t.id);
    let busy = RwSignal::new(false);
    // The server sets the picture; the theme comes back with its new
    // version (and the editor takes it as a change made elsewhere).
    let done = move |result: Result<Theme, String>| {
        busy.set(false);
        match result {
            Ok(saved) => theme.update(|t| t.background = saved.background),
            Err(e) => error.set(Some(e)),
        }
    };
    let upload = move |ev: leptos::ev::Event| {
        let Some(file) = picked_file(&ev) else { return };
        busy.set(true);
        spawn_local(async move { done(api::set_theme_background(id, &file).await) });
    };
    let remove = move |_| {
        busy.set(true);
        spawn_local(async move { done(api::delete_theme_background(id).await) });
    };
    let url = move || theme.with(Theme::background_url);
    view! {
        <section class="card stack">
            <h2>"Background"</h2>
            <div class="row theme-picture">
                {move || match url() {
                    Some(url) => view! { <img class="theme-picture-preview" src=url alt="The background picture" /> }.into_any(),
                    None => view! { <span class="theme-picture-preview muted small">"No picture"</span> }.into_any(),
                }}
                <div class="stack tight grow">
                    <label class="button secondary small" class:disabled=busy>
                        {move || if url().is_some() { "Change the picture" } else { "Add a picture" }}
                        <input type="file" accept="image/*" hidden on:change=upload disabled=busy />
                    </label>
                    {move || url().is_some().then(|| view! {
                        <button class="secondary small" disabled=busy on:click=remove>"Remove it"</button>
                    })}
                </div>
            </div>
            {move || url().is_some().then(|| view! {
                <NumberSetting label="Picture's opacity" hint="Over the background color"
                    value=get(|s| s.background_opacity) unit="%" min=0 max=100
                    on_change=move |n| edit(&|s| s.background_opacity = n) />
            })}
            <NumberSetting label="The character's picture" hint="Behind the chat, over the background; 0 hides it"
                value=get(|s| s.character_picture) unit="%" min=0 max=100
                on_change=move |n| edit(&|s| s.character_picture = n) />
        </section>
    }
}
