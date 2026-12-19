//! Themes: colors and fonts. What every look has (the
//! list, the editor, applying the one in use) is in `looks.rs`.

use leptos::prelude::*;
use shima_protocol::settings::UserSettings;
use shima_protocol::themes::{self, BLUR, COLORS, Color, DEFAULT_THEME, FILLS, Style, TEXT_SIZES, Theme};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::color_picker::{ColorPicker, Swatch, over_checkers, parse_hex};
use crate::looks::{Look, NumberSetting};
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
    fn built_in_id(&self) -> Option<Uuid> {
        self.built_in
    }
    fn updated_at(&self) -> u64 {
        self.updated_at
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
        themes::built_in()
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
    /// Blurring costs something: only done when some fill blurs. With the
    /// character's picture behind the chat, its scrollbar has a track.
    const CLASSES: &'static [&'static str] = &["blurred", "picture-behind"];
    fn classes(&self) -> Vec<&'static str> {
        let mut classes = Vec::new();
        if FILLS.iter().any(|v| self.colors.blurs(v)) {
            classes.push("blurred");
        }
        if self.style.character_picture > 0 {
            classes.push("picture-behind");
        }
        classes
    }
    /// The browser's own controls (scrollbars, date pickers) to match.
    fn applied(&self) {
        if let Ok(Some(meta)) = document().query_selector("meta[name=color-scheme]") {
            let _ = meta.set_attribute("content", if self.colors.is_light() { "light" } else { "dark" });
        }
        crate::mark::set_icon(&self.colors.accent, &self.colors.text);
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

    fn editor(theme: RwSignal<Self>) -> AnyView {
        view! {
            <section class="card stack">
                <h2>"Colors"</h2>
                <div class="theme-colors">
                    {COLORS.iter().map(|c| view! { <ColorRow c theme /> }).collect_view()}
                </div>
            </section>
            <StyleCard theme />
        }
        .into_any()
    }
}

/// One color: a picker, what it's for, and a box for its hex. An optional
/// one can be unset: its box then says what it is instead, and its picker
/// shows the color it follows as a dot, or none.
#[component]
fn ColorRow(c: &'static Color, theme: RwSignal<Theme>) -> impl IntoView {
    let own = move || theme.with(|t| (c.get)(&t.colors).cloned());
    let start = move || theme.with(|t| t.colors.start(c.var));
    let set = move |color: Option<String>| theme.update(|t| (c.set)(&mut t.colors, color));
    let unset_text = c.unset_text();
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
                swatch=Signal::derive(move || match own() {
                    Some(_) => Swatch::Set,
                    None => theme.with(|t| t.colors.shown(c.var)).map_or(Swatch::Unset, Swatch::Follows),
                })
                on_change=move |hex| set(Some(hex)) />
            <span class="grow option-text">
                <span>{c.label}</span>
                {(!c.hint.is_empty()).then(|| view! { <span class="muted small">{c.hint}</span> })}
            </span>
            {FILLS.contains(&c.var).then(|| view! {
                <label class="blur-toggle" title="Blur what's behind it"
                    class:off=move || theme.with(|t| t.colors.shown(c.var).is_none())>
                    <input type="checkbox" aria-label=format!("Blur behind {}", c.label)
                        prop:checked=move || theme.with(|t| t.colors.blurred.contains(c.var))
                        on:change=move |ev| {
                            let on = event_target_checked(&ev);
                            theme.update(|t| {
                                if on {
                                    t.colors.blurred.insert(c.var.to_owned());
                                } else {
                                    t.colors.blurred.remove(c.var);
                                }
                            });
                        } />
                    "Blur"
                </label>
            })}
            // Before the box, so the boxes line up whether there's one or not;
            // where there isn't, the blur toggles line up with a space.
            {(!optional && FILLS.contains(&c.var)).then(|| view! { <span class="unset-space" /> })}
            {optional.then(|| view! {
                <button class="icon small" title="Unset" aria-label=format!("Unset {}", c.label)
                    disabled=move || own().is_none()
                    on:click=move |_| set(None)>
                    <Icon icon=Ic::Close />
                </button>
            })}
            <input class="mono theme-hex" spellcheck="false" aria-label=format!("{} as hex", c.label)
                placeholder=unset_text.unwrap_or_default()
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
        </div>
    }
}

/// Fonts offered by name, as CSS font lists; "" is the system's.
const FONTS: [(&str, &str); 4] = [
    ("", "System font"),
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
    /// What the first choice says ("System font", "Main font").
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
                    <input aria-label=format!("{label}: its name") placeholder="Font name"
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
            <FontSetting label="Main font" plain="System font"
                value=Signal::derive(move || theme.with(|t| t.style.font.clone()))
                on_change=move |f| edit(&|s| s.font.clone_from(&f)) />
            <FontSetting label="Message font" plain="Main font"
                value=Signal::derive(move || theme.with(|t| t.style.chat_font.clone()))
                on_change=move |f| edit(&|s| s.chat_font.clone_from(&f)) />
            <p class="muted small">"Any font installed on this device. Others fall back to the system font."</p>
            <NumberSetting label="Message text size" value=get(|s| s.text_size) unit="px"
                min=TEXT_SIZES.0 max=TEXT_SIZES.1
                on_change=move |n| edit(&|s| s.text_size = n) />
            <label class="look-setting">
                <span class="grow option-text">"Round corners"</span>
                <input type="checkbox" prop:checked=move || theme.with(|t| t.style.round_corners)
                    on:change=move |ev| {
                        let on = event_target_checked(&ev);
                        edit(&|s| s.round_corners = on);
                    } />
            </label>
            <NumberSetting label="Blur strength"
                value=get(|s| s.blur_strength) unit="px" min=BLUR.0 max=BLUR.1
                on_change=move |n| edit(&|s| s.blur_strength = n) />
            <NumberSetting label="Character avatar chat background"
                value=get(|s| s.character_picture) unit="%" min=0 max=100
                on_change=move |n| edit(&|s| s.character_picture = n) />
        </section>
    }
}
