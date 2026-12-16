//! Themes: the app's colors, fonts and background.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A named look: colors, fonts and the like, and a background picture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Theme {
    #[serde(default)]
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub colors: Palette,
    #[serde(default)]
    pub style: Style,
    /// Changes when the background picture changes; 0 = none. Only the
    /// server sets it (when a picture is uploaded or removed).
    #[serde(default)]
    pub background: u64,
    #[serde(default)]
    pub updated_at: u64,
}

impl Theme {
    /// A new theme, with the default colors.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::nil(),
            name: name.into(),
            colors: Palette::default(),
            style: Style::default(),
            background: 0,
            updated_at: 0,
        }
    }

    /// Where its background picture is, if it has one.
    pub fn background_url(&self) -> Option<String> {
        (self.background != 0).then(|| format!("/api/themes/{}/background?v={}", self.id, self.background))
    }

    /// The stylesheet's variables set to this theme.
    pub fn css(&self) -> String {
        let image = self.background_url().map_or_else(|| "none".to_owned(), |url| format!("url(\"{url}\")"));
        format!("{} {} --bg-image: {image};", self.colors.css(), self.style.css())
    }

    /// Whether `other` looks the same (its name aside).
    pub fn looks_like(&self, other: &Theme) -> bool {
        self.colors == other.colors && self.style == other.style && self.background == other.background
    }
}

/// Every color of a theme, as `#rrggbb` or `#rrggbbaa`. The optional ones,
/// when unset, follow another (see [`COLORS`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Palette {
    pub background: String,
    pub panel: String,
    pub panel_raised: Option<String>,
    pub border: String,
    pub text: String,
    pub muted: Option<String>,
    pub accent: String,
    pub on_accent: Option<String>,
    pub error: String,
    pub ok: String,
    pub warn: String,
    pub quote: Option<String>,
    pub italic: Option<String>,
    pub bold: Option<String>,
    pub underline: Option<String>,
    pub user_text: Option<String>,
    pub character_text: Option<String>,
    pub user_background: Option<String>,
    pub character_background: Option<String>,
}

fn c(s: &str) -> String {
    s.to_owned()
}

impl Default for Palette {
    /// shima's own colors (as in its stylesheet).
    fn default() -> Self {
        Self {
            background: c("#15161a"),
            panel: c("#1f2026"),
            panel_raised: Some(c("#262730")),
            border: c("#33343c"),
            text: c("#e6e6ea"),
            muted: Some(c("#9a9ba5")),
            accent: c("#8fa8ff"),
            on_accent: Some(c("#111111")),
            error: c("#ff8a8a"),
            ok: c("#7ad69a"),
            warn: c("#e0b45c"),
            quote: Some(c("#e8c48a")),
            italic: None,
            bold: None,
            underline: None,
            user_text: None,
            character_text: None,
            user_background: None,
            character_background: None,
        }
    }
}

impl Palette {
    /// The colors of the built-in light theme.
    pub fn light() -> Self {
        Self {
            background: c("#f4f4f6"),
            panel: c("#ffffff"),
            panel_raised: Some(c("#ebebf0")),
            border: c("#d4d5dc"),
            text: c("#1c1d22"),
            muted: Some(c("#676873")),
            accent: c("#3d5bd1"),
            on_accent: Some(c("#ffffff")),
            error: c("#c23b3b"),
            ok: c("#2b8049"),
            warn: c("#996500"),
            quote: Some(c("#8a5713")),
            ..Self::default()
        }
    }
}

/// Fonts, sizes and the like.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    /// The font of everything; empty = the system's.
    pub font: String,
    /// The font of messages; empty = as `font`.
    pub chat_font: String,
    /// The size of message text, in px.
    pub text_size: u32,
    /// How round corners are, in px.
    pub corners: u32,
    /// How much what's behind panels is blurred, in px (seen where a
    /// panel's color is see-through).
    pub blur: u32,
    /// How opaque the background picture is, in percent.
    pub background_opacity: u32,
    /// How opaque the chat's character's picture is behind the chat, in
    /// percent; 0 = not shown.
    pub character_picture: u32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            font: String::new(),
            chat_font: String::new(),
            text_size: 16,
            corners: 8,
            blur: 0,
            background_opacity: 100,
            character_picture: 0,
        }
    }
}

/// The limits of [`Style`]'s numbers.
pub const TEXT_SIZES: (u32, u32) = (11, 28);
pub const CORNERS: (u32, u32) = (0, 20);
pub const BLUR: (u32, u32) = (0, 40);

/// Whether `s` can be a font name or list (as CSS's `font-family`): no
/// characters that would end it.
pub fn is_font(s: &str) -> bool {
    s.len() <= 200 && s.chars().all(|c| c.is_alphanumeric() || " ,-_'\".".contains(c))
}

impl Style {
    /// It with every number within its limits.
    #[must_use]
    pub fn clamped(mut self) -> Self {
        self.text_size = self.text_size.clamp(TEXT_SIZES.0, TEXT_SIZES.1);
        self.corners = self.corners.clamp(CORNERS.0, CORNERS.1);
        self.blur = self.blur.clamp(BLUR.0, BLUR.1);
        self.background_opacity = self.background_opacity.min(100);
        self.character_picture = self.character_picture.min(100);
        self
    }

    pub fn css(&self) -> String {
        let fonts =
            |f: &str, or: &str| if f.trim().is_empty() { or.to_owned() } else { format!("{f}, {or}") };
        let font = fonts(&self.font, "system-ui, -apple-system, \"Segoe UI\", sans-serif");
        let chat_font = if self.chat_font.trim().is_empty() {
            "var(--font)".into()
        } else {
            fonts(&self.chat_font, "var(--font)")
        };
        format!(
            "--font: {font}; --chat-font: {chat_font}; --chat-size: {}px; --radius: {}px; --radius-lg: {}px; \
             --blur: {}px; --bg-image-opacity: {}; --character-picture: {};",
            self.text_size,
            self.corners,
            self.corners * 3 / 2,
            self.blur,
            f64::from(self.background_opacity) / 100.0,
            f64::from(self.character_picture) / 100.0,
        )
    }
}

/// The id of the built-in dark theme, used when none is chosen.
pub const DEFAULT_THEME: Uuid = Uuid::nil();
/// The id of the built-in light theme.
pub const LIGHT_THEME: Uuid = Uuid::from_u128(1);

/// The themes that come with shima. They're added once, then changed and
/// deleted like any other; each can be imported again as a new theme.
pub fn built_in() -> [Theme; 2] {
    [
        Theme { id: DEFAULT_THEME, ..Theme::new("Dark") },
        Theme { id: LIGHT_THEME, colors: Palette::light(), ..Theme::new("Light") },
    ]
}

/// What an optional color is when it's unset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unset {
    /// It must be set.
    Never,
    /// The same as another color (by its variable).
    Like(&'static str),
    /// Not set at all: the stylesheet decides. Says what that is, and the
    /// color (by its variable) to start from when it's picked.
    Own(&'static str, &'static str),
}

/// One color of a palette: what it's for, and the stylesheet's variable.
pub struct Color {
    pub label: &'static str,
    pub hint: &'static str,
    pub var: &'static str,
    pub unset: Unset,
    pub get: fn(&Palette) -> Option<&String>,
    pub set: fn(&mut Palette, Option<String>),
}

macro_rules! required {
    ($label:expr, $hint:expr, $var:expr, $field:ident) => {
        Color {
            label: $label,
            hint: $hint,
            var: $var,
            unset: Unset::Never,
            get: |p| Some(&p.$field),
            set: |p, v| {
                if let Some(v) = v {
                    p.$field = v;
                }
            },
        }
    };
}

macro_rules! optional {
    ($label:expr, $hint:expr, $var:expr, $field:ident, $unset:expr) => {
        Color {
            label: $label,
            hint: $hint,
            var: $var,
            unset: $unset,
            get: |p| p.$field.as_ref(),
            set: |p, v| p.$field = v,
        }
    };
}

/// Every color, in the order they're edited.
pub const COLORS: [Color; 19] = [
    required!("Background", "", "--bg", background),
    required!("Panels", "Cards, the sidebar, menus", "--panel", panel),
    optional!("Raised", "Fields, hovered rows, pop-ups", "--panel-2", panel_raised, Unset::Like("--panel")),
    required!("Borders", "Lines around and between elements", "--border", border),
    required!("Text", "", "--text", text),
    optional!("Muted text", "Details and hints", "--muted", muted, Unset::Like("--text")),
    required!("Accent", "Links, buttons, what's chosen", "--accent", accent),
    optional!("Text on accent", "On accent-colored buttons", "--on-accent", on_accent, Unset::Like("--bg")),
    optional!("Quotes", "Quoted speech in messages", "--quote", quote, Unset::Like("--accent")),
    optional!("Italics", "In messages", "--italic", italic, Unset::Like("--muted")),
    optional!("Bold", "In messages", "--bold", bold, Unset::Own("as the text around it", "--text")),
    optional!(
        "Underlined",
        "In messages",
        "--underline",
        underline,
        Unset::Own("as the text around it", "--text")
    ),
    optional!("Your messages", "Their text", "--user-text", user_text, Unset::Like("--text")),
    optional!(
        "Character's messages",
        "Their text",
        "--character-text",
        character_text,
        Unset::Like("--text")
    ),
    optional!(
        "Behind your messages",
        "",
        "--user-bg",
        user_background,
        Unset::Own("none, or the panel color in bubbles", "--panel")
    ),
    optional!(
        "Behind the character's messages",
        "",
        "--character-bg",
        character_background,
        Unset::Own("none, or the panel color in bubbles", "--panel")
    ),
    required!("Success", "", "--ok", ok),
    required!("Warnings", "", "--warn", warn),
    required!("Errors", "", "--error", error),
];

/// The color whose variable is `var`.
pub fn color(var: &str) -> Option<&'static Color> {
    COLORS.iter().find(|c| c.var == var)
}

/// Whether `s` is a color as themes keep them: `#rrggbb`, or `#rrggbbaa`
/// with its opacity.
pub fn is_color(s: &str) -> bool {
    (s.len() == 7 || s.len() == 9) && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

impl Palette {
    /// The first color that isn't `#rrggbb` or `#rrggbbaa`, by its label.
    pub fn invalid(&self) -> Option<&'static str> {
        COLORS.iter().find(|c| (c.get)(self).is_some_and(|v| !is_color(v))).map(|c| c.label)
    }

    /// What the color `var` is shown as: its own, or what it follows when
    /// it's unset. `None` if it's unset and follows no other.
    pub fn shown(&self, var: &str) -> Option<String> {
        let c = color(var)?;
        match ((c.get)(self), c.unset) {
            (Some(v), _) => Some(v.clone()),
            (None, Unset::Like(other)) => self.shown(other),
            (None, _) => None,
        }
    }

    /// What the color `var` starts from when it's picked: what it's shown
    /// as, or for one that isn't, the color it'd start from.
    pub fn start(&self, var: &str) -> String {
        self.shown(var)
            .or_else(|| match color(var)?.unset {
                Unset::Own(_, from) => self.shown(from),
                _ => None,
            })
            .unwrap_or_else(|| "#000000".into())
    }

    /// Whether the background is light (for the browser's own controls).
    pub fn is_light(&self) -> bool {
        let hex =
            |i: usize| u8::from_str_radix(self.background.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
        let (r, g, b) = (f64::from(hex(1)), f64::from(hex(3)), f64::from(hex(5)));
        0.299 * r + 0.587 * g + 0.114 * b > 140.0
    }

    /// The stylesheet's variables set to these colors.
    pub fn css(&self) -> String {
        let mut out: Vec<String> = COLORS
            .iter()
            .filter_map(|c| match ((c.get)(self), c.unset) {
                (Some(v), _) => Some(format!("{}: {v};", c.var)),
                (None, Unset::Like(other)) => Some(format!("{}: var({other});", c.var)),
                (None, _) => None,
            })
            .collect();
        out.push(if self.is_light() { "color-scheme: light;".into() } else { "color-scheme: dark;".into() });
        out.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_and_lightness() {
        assert!(built_in().iter().all(|t| t.colors.invalid().is_none()));
        assert!(Palette::light().is_light());
        let mut p = Palette::default();
        assert_eq!(p.invalid(), None);
        assert!(!p.is_light());
        p.background = "#fafafa80".into();
        assert!(p.is_light());
        assert_eq!(p.invalid(), None);
        p.accent = "blue".into();
        assert_eq!(p.invalid(), Some("Accent"));
        assert!(p.css().starts_with("--bg: #fafafa80; --panel: #1f2026;"));
    }

    #[test]
    fn unset_colors_follow_others() {
        let p = Palette { muted: None, ..Palette::default() };
        assert_eq!(p.shown("--muted").as_deref(), Some("#e6e6ea"));
        // Italics follow muted text, which follows the text.
        assert_eq!(p.shown("--italic").as_deref(), Some("#e6e6ea"));
        assert_eq!(p.shown("--bold"), None);
        assert_eq!(p.start("--bold"), "#e6e6ea");
        let css = p.css();
        assert!(css.contains("--muted: var(--text);"));
        assert!(!css.contains("--bold"));
        assert!(COLORS.iter().all(|c| match c.unset {
            Unset::Like(other) => color(other).is_some(),
            _ => true,
        }));
    }

    #[test]
    fn missing_colors_are_the_defaults_and_unset_ones_stay_unset() {
        let t: Theme =
            serde_json::from_str(r##"{"name": "Mine", "colors": {"accent": "#ff0000"}}"##).unwrap();
        assert_eq!(t.colors.accent, "#ff0000");
        assert_eq!(t.colors.background, Palette::default().background);
        assert_eq!(t.style, Style::default());
        let mut t = t;
        t.colors.muted = None;
        let back: Theme = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
        assert_eq!(back.colors.muted, None);
    }

    #[test]
    fn style() {
        assert!(is_font("\"Fira Sans\", Georgia, serif"));
        assert!(!is_font("x; } body { display: none"));
        let s = Style { text_size: 99, blur: 1000, ..Style::default() }.clamped();
        assert_eq!((s.text_size, s.blur), (TEXT_SIZES.1, BLUR.1));
        let css = Style { font: "Georgia".into(), ..Style::default() }.css();
        assert!(css.contains("--font: Georgia, system-ui"));
        assert!(css.contains("--chat-font: var(--font);"));
    }
}
