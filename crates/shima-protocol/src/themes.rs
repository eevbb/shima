//! Themes: the app's colors.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A named set of colors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Theme {
    #[serde(default)]
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub colors: Palette,
    #[serde(default)]
    pub updated_at: u64,
}

impl Theme {
    /// A new theme, with the default colors.
    pub fn new(name: impl Into<String>) -> Self {
        Self { id: Uuid::nil(), name: name.into(), colors: Palette::default(), updated_at: 0 }
    }
}

/// Every color of a theme, as `#rrggbb`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Palette {
    pub background: String,
    pub panel: String,
    pub panel_raised: String,
    pub border: String,
    pub text: String,
    pub muted: String,
    pub accent: String,
    pub on_accent: String,
    pub error: String,
    pub ok: String,
    pub warn: String,
    pub quote: String,
}

impl Default for Palette {
    /// shima's own colors (as in its stylesheet).
    fn default() -> Self {
        let c = |s: &str| s.to_owned();
        Self {
            background: c("#15161a"),
            panel: c("#1f2026"),
            panel_raised: c("#262730"),
            border: c("#33343c"),
            text: c("#e6e6ea"),
            muted: c("#9a9ba5"),
            accent: c("#8fa8ff"),
            on_accent: c("#111111"),
            error: c("#ff8a8a"),
            ok: c("#7ad69a"),
            warn: c("#e0b45c"),
            quote: c("#e8c48a"),
        }
    }
}

impl Palette {
    /// The colors of the built-in light theme.
    pub fn light() -> Self {
        let c = |s: &str| s.to_owned();
        Self {
            background: c("#f4f4f6"),
            panel: c("#ffffff"),
            panel_raised: c("#ebebf0"),
            border: c("#d4d5dc"),
            text: c("#1c1d22"),
            muted: c("#676873"),
            accent: c("#3d5bd1"),
            on_accent: c("#ffffff"),
            error: c("#c23b3b"),
            ok: c("#2b8049"),
            warn: c("#996500"),
            quote: c("#8a5713"),
        }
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
        Theme { id: DEFAULT_THEME, name: "Dark".into(), colors: Palette::default(), updated_at: 0 },
        Theme { id: LIGHT_THEME, name: "Light".into(), colors: Palette::light(), updated_at: 0 },
    ]
}

/// One color of a palette: what it's for, and the stylesheet's variable.
pub struct Color {
    pub label: &'static str,
    pub hint: &'static str,
    pub var: &'static str,
    pub get: fn(&Palette) -> &String,
    pub get_mut: fn(&mut Palette) -> &mut String,
}

/// Every color, in the order they're edited.
pub const COLORS: [Color; 12] = [
    Color {
        label: "Background",
        hint: "Behind everything",
        var: "--bg",
        get: |p| &p.background,
        get_mut: |p| &mut p.background,
    },
    Color {
        label: "Panels",
        hint: "Cards, the sidebar, menus",
        var: "--panel",
        get: |p| &p.panel,
        get_mut: |p| &mut p.panel,
    },
    Color {
        label: "Raised",
        hint: "Fields, hovered rows, pop-ups",
        var: "--panel-2",
        get: |p| &p.panel_raised,
        get_mut: |p| &mut p.panel_raised,
    },
    Color {
        label: "Borders",
        hint: "Lines around and between things",
        var: "--border",
        get: |p| &p.border,
        get_mut: |p| &mut p.border,
    },
    Color { label: "Text", hint: "", var: "--text", get: |p| &p.text, get_mut: |p| &mut p.text },
    Color {
        label: "Muted text",
        hint: "Details and hints",
        var: "--muted",
        get: |p| &p.muted,
        get_mut: |p| &mut p.muted,
    },
    Color {
        label: "Accent",
        hint: "Links, buttons, what's chosen",
        var: "--accent",
        get: |p| &p.accent,
        get_mut: |p| &mut p.accent,
    },
    Color {
        label: "Text on accent",
        hint: "On accent-colored buttons",
        var: "--on-accent",
        get: |p| &p.on_accent,
        get_mut: |p| &mut p.on_accent,
    },
    Color {
        label: "Quotes",
        hint: "Quoted speech in messages",
        var: "--quote",
        get: |p| &p.quote,
        get_mut: |p| &mut p.quote,
    },
    Color { label: "Success", hint: "", var: "--ok", get: |p| &p.ok, get_mut: |p| &mut p.ok },
    Color { label: "Warnings", hint: "", var: "--warn", get: |p| &p.warn, get_mut: |p| &mut p.warn },
    Color { label: "Errors", hint: "", var: "--error", get: |p| &p.error, get_mut: |p| &mut p.error },
];

/// Whether `s` is a color as themes keep them: `#rrggbb`.
pub fn is_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

impl Palette {
    /// The first color that isn't `#rrggbb`, by its label.
    pub fn invalid(&self) -> Option<&'static str> {
        COLORS.iter().find(|c| !is_color((c.get)(self))).map(|c| c.label)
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
        let mut out: String =
            COLORS.iter().map(|c| format!("{}: {};", c.var, (c.get)(self))).collect::<Vec<_>>().join(" ");
        out.push_str(if self.is_light() { " color-scheme: light;" } else { " color-scheme: dark;" });
        out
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
        p.background = "#fafafa".into();
        assert!(p.is_light());
        p.accent = "blue".into();
        assert_eq!(p.invalid(), Some("Accent"));
        assert!(p.css().starts_with("--bg: #fafafa; --panel: #1f2026;"));
    }

    #[test]
    fn missing_colors_are_the_defaults() {
        let t: Theme =
            serde_json::from_str(r##"{"name": "Mine", "colors": {"accent": "#ff0000"}}"##).unwrap();
        assert_eq!(t.colors.accent, "#ff0000");
        assert_eq!(t.colors.background, Palette::default().background);
    }
}
