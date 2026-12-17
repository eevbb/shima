//! Themes: the app's colors and fonts.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A named look: colors, fonts and the like.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Theme {
    #[serde(default)]
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub colors: Palette,
    #[serde(default)]
    pub style: Style,
    #[serde(default)]
    pub updated_at: u64,
    /// The built-in theme it is, exactly (`built_in()`'s id), so a later
    /// version of shima updates it. Set by the server, as it's saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built_in: Option<Uuid>,
}

impl Theme {
    /// A new theme, with the default colors.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::nil(),
            name: name.into(),
            colors: Palette::default(),
            style: Style::default(),
            updated_at: 0,
            built_in: None,
        }
    }

    /// The stylesheet's variables set to this theme.
    pub fn css(&self) -> String {
        format!("{} {}", self.colors.css(), self.style.css())
    }

    /// Whether `other` looks the same (its name aside).
    pub fn looks_like(&self, other: &Theme) -> bool {
        self.colors == other.colors && self.style == other.style
    }
}

/// Every color of a theme, as `#rrggbb` or `#rrggbbaa`. The optional ones,
/// when unset, follow another (see [`COLORS`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Palette {
    pub background: String,
    pub chat_background: Option<String>,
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
    /// The fills (by their variables, of [`FILLS`]) that blur what's behind
    /// them.
    pub blurred: BTreeSet<String>,
}

fn c(s: &str) -> String {
    s.to_owned()
}

impl Default for Palette {
    /// shima's own colors (as in its stylesheet).
    fn default() -> Self {
        Self {
            background: c("#15161a"),
            chat_background: None,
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
            blurred: BTreeSet::new(),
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
    /// Whether corners are round.
    pub round_corners: bool,
    /// How much what's behind a blurring fill is blurred, in px.
    pub blur_strength: u32,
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
            round_corners: true,
            blur_strength: 10,
            character_picture: 0,
        }
    }
}

/// The limits of [`Style`]'s numbers.
pub const TEXT_SIZES: (u32, u32) = (11, 28);
pub const BLUR: (u32, u32) = (1, 40);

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
        self.blur_strength = self.blur_strength.clamp(BLUR.0, BLUR.1);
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
             --blur: {}px; --character-picture: {};",
            self.text_size,
            if self.round_corners { 8 } else { 0 },
            if self.round_corners { 12 } else { 0 },
            self.blur_strength,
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
pub fn built_in() -> Vec<Theme> {
    let theme = |n: u128, name: &str, colors: Palette, style: Style| Theme {
        id: Uuid::from_u128(n),
        colors,
        style,
        ..Theme::new(name)
    };
    let s = |v: &str| Some(c(v));
    let blurred = |vars: &[&str]| vars.iter().map(|v| (*v).to_owned()).collect::<BTreeSet<_>>();
    let mono = "ui-monospace, \"Cascadia Code\", Consolas, monospace";
    let rounded = "ui-rounded, \"SF Pro Rounded\", Nunito, sans-serif";
    vec![
        Theme { id: DEFAULT_THEME, ..Theme::new("Dark") },
        Theme { id: LIGHT_THEME, colors: Palette::light(), ..Theme::new("Light") },
        // The character's picture behind the chat, frosted over.
        theme(
            2,
            "Glass Dark",
            Palette {
                background: c("#0e1116"),
                panel: c("#161a22b3"),
                panel_raised: s("#262c3ab3"),
                border: c("#ffffff1f"),
                text: c("#eef1f6"),
                muted: s("#a7afbf"),
                accent: c("#9ab8ff"),
                on_accent: s("#0b0e14"),
                quote: s("#f2c98a"),
                user_background: s("#20242c99"),
                character_background: s("#05070a8c"),
                blurred: blurred(&["--panel", "--panel-2", "--user-bg", "--character-bg"]),
                ..Palette::default()
            },
            Style { blur_strength: 10, character_picture: 100, ..Style::default() },
        ),
        theme(
            3,
            "Glass Light",
            Palette {
                background: c("#e9edf3"),
                panel: c("#ffffffb3"),
                panel_raised: s("#eef1f6cc"),
                border: c("#1b22301f"),
                text: c("#1b2230"),
                muted: s("#5a6375"),
                accent: c("#3767d6"),
                on_accent: s("#ffffff"),
                error: c("#c23b3b"),
                ok: c("#2b8049"),
                warn: c("#996500"),
                quote: s("#8a5713"),
                user_background: s("#e8ecf2b3"),
                character_background: s("#ffffffbf"),
                blurred: blurred(&["--panel", "--panel-2", "--user-bg", "--character-bg"]),
                ..Palette::default()
            },
            Style { blur_strength: 10, character_picture: 100, ..Style::default() },
        ),
        // Like the green messaging apps: dark, green bubbles for you.
        theme(
            4,
            "Evergreen",
            Palette {
                background: c("#111b21"),
                chat_background: s("#0b141a"),
                panel: c("#202c33"),
                panel_raised: s("#2a3942"),
                border: c("#2f3b43"),
                text: c("#e9edef"),
                muted: s("#8696a0"),
                accent: c("#00a884"),
                on_accent: s("#111b21"),
                quote: s("#53bdeb"),
                user_background: s("#005c4b"),
                character_background: s("#202c33"),
                ..Palette::default()
            },
            Style::default(),
        ),
        // Like the blue messaging apps: light, a green-gray chat.
        theme(
            5,
            "Paper Plane",
            Palette {
                background: c("#f4f4f5"),
                chat_background: s("#c9d9b8"),
                panel: c("#ffffff"),
                panel_raised: s("#f0f2f5"),
                border: c("#dadce0"),
                text: c("#0f1419"),
                muted: s("#707579"),
                accent: c("#3390ec"),
                on_accent: s("#ffffff"),
                error: c("#c23b3b"),
                ok: c("#2b8049"),
                warn: c("#996500"),
                quote: s("#2b6cb0"),
                user_background: s("#e3fecd"),
                character_background: s("#ffffff"),
                ..Palette::default()
            },
            Style::default(),
        ),
        // Like a phone's texts: your messages blue, theirs gray.
        theme(
            6,
            "Texts",
            Palette {
                background: c("#ffffff"),
                panel: c("#f2f2f7"),
                panel_raised: s("#e5e5ea"),
                border: c("#d1d1d6"),
                text: c("#000000"),
                muted: s("#636366"),
                accent: c("#0060df"),
                on_accent: s("#ffffff"),
                error: c("#d70015"),
                ok: c("#248a3d"),
                warn: c("#b25000"),
                quote: s("#6e3fc9"),
                user_background: s("#cfe3ff"),
                character_background: s("#e9e9eb"),
                ..Palette::default()
            },
            Style { font: "-apple-system, \"Segoe UI\", sans-serif".into(), ..Style::default() },
        ),
        // Green on black, in a monospace font, square.
        theme(
            7,
            "Terminal",
            Palette {
                background: c("#0a0d09"),
                panel: c("#10150e"),
                panel_raised: s("#182016"),
                border: c("#25361f"),
                text: c("#b6f7a6"),
                muted: s("#6a9a5e"),
                accent: c("#39ff6a"),
                on_accent: s("#0a0d09"),
                error: c("#ff6b6b"),
                ok: c("#39ff6a"),
                warn: c("#f0c674"),
                quote: s("#f0c674"),
                italic: s("#7fd8e8"),
                bold: s("#e8ffe0"),
                ..Palette::default()
            },
            Style { font: mono.into(), round_corners: false, text_size: 15, ..Style::default() },
        ),
        // Low-contrast blues and teals, warm highlights.
        theme(
            8,
            "Deep Sea",
            Palette {
                background: c("#002b36"),
                panel: c("#073642"),
                panel_raised: s("#0c4352"),
                border: c("#16505f"),
                text: c("#c5d1d1"),
                muted: s("#7f9497"),
                accent: c("#268bd2"),
                on_accent: s("#fdf6e3"),
                error: c("#dc322f"),
                ok: c("#859900"),
                warn: c("#cb4b16"),
                quote: s("#b58900"),
                italic: s("#2aa198"),
                ..Palette::default()
            },
            Style::default(),
        ),
        // A book: cream paper, brown ink, a serif.
        theme(
            9,
            "Parchment",
            Palette {
                background: c("#efe6d0"),
                panel: c("#f9f3e3"),
                panel_raised: s("#ece0c2"),
                border: c("#d6c49c"),
                text: c("#3b2f20"),
                muted: s("#7a674b"),
                accent: c("#8b3a1a"),
                on_accent: s("#f9f3e3"),
                error: c("#a8321e"),
                ok: c("#4f6f2a"),
                warn: c("#9a5a00"),
                quote: s("#7a2e5a"),
                italic: s("#5a4a7a"),
                ..Palette::default()
            },
            Style { font: "Georgia, \"Times New Roman\", serif".into(), text_size: 17, ..Style::default() },
        ),
        // Synthwave: pink and cyan on deep purple.
        theme(
            10,
            "Neon",
            Palette {
                background: c("#170e25"),
                panel: c("#221436"),
                panel_raised: s("#2e1b48"),
                border: c("#47296b"),
                text: c("#f5e9ff"),
                muted: s("#b39ad3"),
                accent: c("#ff4fd8"),
                on_accent: s("#170e25"),
                error: c("#ff5c7a"),
                ok: c("#5cffb0"),
                warn: c("#ffd166"),
                quote: s("#3ef2ff"),
                italic: s("#ffd166"),
                user_background: s("#ff4fd81f"),
                character_background: s("#3ef2ff12"),
                ..Palette::default()
            },
            Style::default(),
        ),
        // Soft pinks on cream, rounded.
        theme(
            11,
            "Blossom",
            Palette {
                background: c("#fff3f6"),
                panel: c("#fffafb"),
                panel_raised: s("#fde6ec"),
                border: c("#f5cbd7"),
                text: c("#4a2b36"),
                muted: s("#9a6a7b"),
                accent: c("#e0568a"),
                on_accent: s("#ffffff"),
                error: c("#c2304f"),
                ok: c("#3f8a5a"),
                warn: c("#a8650a"),
                quote: s("#b0417a"),
                italic: s("#8a6aa8"),
                user_background: s("#ffe1ea"),
                character_background: s("#ffffff"),
                ..Palette::default()
            },
            Style { font: rounded.into(), ..Style::default() },
        ),
        // The same, after dark: rose on plum.
        theme(
            12,
            "Rose Night",
            Palette {
                background: c("#1d1219"),
                panel: c("#2a1a24"),
                panel_raised: s("#36222f"),
                border: c("#4d3042"),
                text: c("#f7e4ec"),
                muted: s("#c09aab"),
                accent: c("#ff7aa8"),
                on_accent: s("#1d1219"),
                error: c("#ff6b81"),
                ok: c("#7ad6a0"),
                warn: c("#f2c26b"),
                quote: s("#ffb3cd"),
                italic: s("#c9a7ff"),
                user_background: s("#ff7aa81f"),
                ..Palette::default()
            },
            Style { font: rounded.into(), ..Style::default() },
        ),
        // Cherry blossoms against a spring sky.
        theme(
            13,
            "Sakura",
            Palette {
                background: c("#f6f8ff"),
                chat_background: s("#fff7fa"),
                panel: c("#ffffff"),
                panel_raised: s("#eef2fc"),
                border: c("#dfe3f3"),
                text: c("#2e2a3c"),
                muted: s("#7c7894"),
                accent: c("#f06d9b"),
                on_accent: s("#ffffff"),
                error: c("#c8364e"),
                ok: c("#3b8a64"),
                warn: c("#a36308"),
                quote: s("#4c7fd6"),
                italic: s("#a0659f"),
                user_background: s("#e8efff"),
                character_background: s("#ffe9f1"),
                ..Palette::default()
            },
            Style { font: rounded.into(), ..Style::default() },
        ),
        // Pastel lilac, pink and gold, like a transformation sequence.
        theme(
            14,
            "Magical Girl",
            Palette {
                background: c("#f7f0ff"),
                panel: c("#fffaff"),
                panel_raised: s("#f0e4ff"),
                border: c("#dcc7f5"),
                text: c("#3d2a5c"),
                muted: s("#8a74ab"),
                accent: c("#b04fe0"),
                on_accent: s("#ffffff"),
                error: c("#d03a6a"),
                ok: c("#3a8f6e"),
                warn: c("#b07800"),
                quote: s("#e0478f"),
                italic: s("#4d8fd6"),
                bold: s("#c08a00"),
                user_background: s("#ffe4f3"),
                character_background: s("#f1e7ff"),
                ..Palette::default()
            },
            Style { font: rounded.into(), ..Style::default() },
        ),
        // Ink black, vermilion and gold, a serif.
        theme(
            15,
            "Shrine",
            Palette {
                background: c("#121010"),
                panel: c("#1c1817"),
                panel_raised: s("#28211f"),
                border: c("#3d302b"),
                text: c("#f1e8dc"),
                muted: s("#a8998a"),
                accent: c("#e5482e"),
                on_accent: s("#fff8ef"),
                error: c("#ff6a55"),
                ok: c("#8fbf6a"),
                warn: c("#e2b03c"),
                quote: s("#e2b03c"),
                italic: s("#c9a98a"),
                ..Palette::default()
            },
            Style { chat_font: "Georgia, \"Times New Roman\", serif".into(), ..Style::default() },
        ),
    ]
}

/// What an optional color is when it's unset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unset {
    /// It must be set.
    Never,
    /// The same as another color (by its variable).
    Like(&'static str),
    /// Not set at all: the stylesheet decides. Says what that is (as the
    /// color's box does while it's empty), and the color (by its variable)
    /// to start from when it's picked.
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
pub const COLORS: [Color; 20] = [
    required!("Background", "", "--bg", background),
    optional!("Chat background", "", "--chat-bg", chat_background, Unset::Own("None", "--bg")),
    required!("Panels", "Cards, buttons, the sidebar, the chat's header and message box", "--panel", panel),
    optional!("Raised", "Fields, hovered rows, pop-ups", "--panel-2", panel_raised, Unset::Like("--panel")),
    required!("Borders", "Lines around and between elements", "--border", border),
    required!("Text", "", "--text", text),
    optional!("Muted text", "Details and hints", "--muted", muted, Unset::Like("--text")),
    required!("Accent", "Links, buttons, what's chosen", "--accent", accent),
    optional!("Text on accent", "On accent-colored buttons", "--on-accent", on_accent, Unset::Like("--bg")),
    optional!("Quotes", "Quoted speech in messages", "--quote", quote, Unset::Like("--accent")),
    optional!("Italics", "In messages", "--italic", italic, Unset::Like("--muted")),
    optional!("Bold", "In messages", "--bold", bold, Unset::Own("As the text around it", "--text")),
    optional!(
        "Underlined",
        "In messages",
        "--underline",
        underline,
        Unset::Own("As the text around it", "--text")
    ),
    optional!("Your messages", "", "--user-text", user_text, Unset::Like("--text")),
    optional!("Character's messages", "", "--character-text", character_text, Unset::Like("--text")),
    optional!("Behind your messages", "", "--user-bg", user_background, Unset::Own("None", "--panel")),
    optional!(
        "Behind the character's messages",
        "",
        "--character-bg",
        character_background,
        Unset::Own("None", "--panel")
    ),
    required!("Success", "", "--ok", ok),
    required!("Warnings", "", "--warn", warn),
    required!("Errors", "", "--error", error),
];

impl Color {
    /// What it is while it's unset, said briefly; `None` if it can't be.
    pub fn unset_text(&self) -> Option<String> {
        match self.unset {
            Unset::Never => None,
            Unset::Like(other) => {
                Some(format!("Same as {}", color(other).map_or("", |o| o.label).to_lowercase()))
            }
            Unset::Own(says, _) => Some(says.to_owned()),
        }
    }
}

/// The colors that fill something with more behind it, so can blur it.
pub const FILLS: [&str; 6] = ["--bg", "--chat-bg", "--panel", "--panel-2", "--user-bg", "--character-bg"];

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

    /// Whether the fill `var` blurs what's behind it: it's set to, and
    /// it's there.
    pub fn blurs(&self, var: &str) -> bool {
        FILLS.contains(&var) && self.blurred.contains(var) && self.shown(var).is_some()
    }

    /// Whether the background is light (for the browser's own controls).
    pub fn is_light(&self) -> bool {
        let hex =
            |i: usize| u8::from_str_radix(self.background.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
        let (r, g, b) = (f64::from(hex(1)), f64::from(hex(3)), f64::from(hex(5)));
        0.299 * r + 0.587 * g + 0.114 * b > 140.0
    }

    /// The scrollbars' color: opaque, the text's mixed into the background
    /// as little as gives 3:1 contrast (as controls need) against the
    /// background, the chat's and the panels' (as they show over it).
    pub fn scrollbar(&self) -> String {
        let bg = rgba(&self.background).map_or([0.0; 3], |(c, _)| c);
        let over_bg = |hex: Option<String>| hex.as_deref().and_then(rgba).map(|(c, a)| mix(c, bg, a));
        let surfaces: Vec<[f64; 3]> = std::iter::once(Some(bg))
            .chain(["--chat-bg", "--panel", "--panel-2"].map(|v| over_bg(self.shown(v))))
            .flatten()
            .collect();
        let text = rgba(&self.text).map_or([255.0; 3], |(c, a)| mix(c, bg, a));
        let thumb = (8..=20)
            .map(|step| mix(text, bg, f64::from(step) / 20.0))
            .find(|c| surfaces.iter().all(|s| contrast(*c, *s) >= 3.0))
            .unwrap_or(text);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 0..=255
        let [r, g, b] = thumb.map(|v| v.round() as u8);
        format!("#{r:02x}{g:02x}{b:02x}")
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
        // Each blurring fill's blur, for what it fills (`--blur-panel`).
        out.extend(
            FILLS.iter().filter(|v| self.blurs(v)).map(|v| format!("--blur-{}: blur(var(--blur));", &v[2..])),
        );
        out.push(if self.is_light() { "color-scheme: light;".into() } else { "color-scheme: dark;".into() });
        out.push(format!("--scrollbar: {};", self.scrollbar()));
        out.join(" ")
    }
}

/// A color's `[r, g, b]` (0–255) and alpha (0–1), from `#rrggbb` or
/// `#rrggbbaa`.
fn rgba(hex: &str) -> Option<([f64; 3], f64)> {
    let hex = hex.strip_prefix('#')?;
    let part = |i: usize| hex.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()).map(f64::from);
    let alpha = if hex.len() == 8 { part(6)? / 255.0 } else { 1.0 };
    Some(([part(0)?, part(2)?, part(4)?], alpha))
}

/// `a` over `b`, `a` weighing `share` (0–1).
fn mix(a: [f64; 3], b: [f64; 3], share: f64) -> [f64; 3] {
    [0, 1, 2].map(|i| a[i] * share + b[i] * (1.0 - share))
}

/// The contrast ratio of two colors (1–21), as WCAG has it.
fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let luminance = |c: [f64; 3]| {
        let [r, g, b] = c.map(|v| {
            let v = v / 255.0;
            if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrollbars_stand_out() {
        for t in built_in() {
            let p = &t.colors;
            let thumb = rgba(&p.scrollbar()).unwrap().0;
            let bg = rgba(&p.background).unwrap().0;
            for v in ["--bg", "--chat-bg", "--panel", "--panel-2"] {
                if let Some((c, a)) = p.shown(v).as_deref().and_then(rgba) {
                    let ratio = contrast(thumb, mix(c, bg, a));
                    assert!(ratio >= 3.0, "{}: {v} {ratio:.2}", t.name);
                }
            }
        }
        assert!((contrast([0.0; 3], [255.0; 3]) - 21.0).abs() < 0.01);
        // The stylesheet's, before a theme is shown, is shima's own.
        let own = format!("--scrollbar: {};", Palette::default().scrollbar());
        assert!(include_str!("../../shima-ui/style.css").contains(&own), "style.css should have {own}");
    }

    #[test]
    fn colors_and_lightness() {
        let themes = built_in();
        assert!(themes.iter().all(|t| t.colors.invalid().is_none()));
        assert!(themes.iter().all(|t| is_font(&t.style.font) && t.style.clone().clamped() == t.style));
        let ids: BTreeSet<_> = themes.iter().map(|t| t.id).collect();
        assert_eq!(ids.len(), themes.len());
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
    fn blurring_fills() {
        let p = Palette {
            blurred: ["--panel", "--chat-bg", "--text"].map(String::from).into(),
            ..Palette::default()
        };
        // Not the chat's while it has none, nor text.
        assert!(p.blurs("--panel") && !p.blurs("--chat-bg") && !p.blurs("--text"));
        assert!(p.css().contains("--blur-panel: blur(var(--blur));") && !p.css().contains("--blur-chat"));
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
        assert_eq!(color("--muted").and_then(Color::unset_text).as_deref(), Some("Same as text"));
        assert_eq!(color("--user-bg").and_then(Color::unset_text).as_deref(), Some("None"));
        assert_eq!(color("--text").and_then(Color::unset_text), None);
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
        let s = Style { text_size: 99, blur_strength: 1000, ..Style::default() }.clamped();
        assert_eq!((s.text_size, s.blur_strength), (TEXT_SIZES.1, BLUR.1));
        let css = Style { font: "Georgia".into(), ..Style::default() }.css();
        assert!(css.contains("--font: Georgia, system-ui"));
        assert!(css.contains("--chat-font: var(--font);"));
    }
}
