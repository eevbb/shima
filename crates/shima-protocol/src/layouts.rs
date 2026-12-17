//! Layouts: how the app's parts are arranged and sized (colors and fonts
//! are themes').

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A named layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)] // each its own on/off option
pub struct Layout {
    pub id: Uuid,
    pub name: String,
    /// The width of the avatars beside messages, in px.
    pub avatar_size: u32,
    /// Avatars beside messages and the message box.
    pub chat_avatars: bool,
    pub avatar_shape: AvatarShape,
    /// How round the avatars' corners are: a percent of their width (50
    /// makes a square a circle).
    pub avatar_corners: u32,
    /// Each message in a bubble (else in a row).
    pub bubbles: bool,
    pub bubble_width: BubbleWidth,
    /// A line around each message (and the creator's notes).
    pub borders: bool,
    /// The space between messages, in px.
    pub message_gap: u32,
    /// Your messages on the right, their avatar after them.
    pub user_right: bool,
    /// How wide the chat is at most, in px; `None` = as wide as there's room.
    pub chat_width: Option<u32>,
    pub updated_at: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AvatarShape {
    /// Taller than wide (2:3), as character cards are.
    #[default]
    Portrait,
    Square,
}

/// How wide bubbles are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BubbleWidth {
    /// As their text.
    #[default]
    Text,
    /// As wide as there's room for.
    Full,
}

impl Default for Layout {
    /// shima's own layout.
    fn default() -> Self {
        Self {
            id: Uuid::nil(),
            name: String::new(),
            avatar_size: 80,
            chat_avatars: true,
            avatar_shape: AvatarShape::Portrait,
            avatar_corners: 16,
            bubbles: false,
            bubble_width: BubbleWidth::Text,
            borders: false,
            message_gap: 8,
            user_right: false,
            chat_width: Some(900),
            updated_at: 0,
        }
    }
}

pub const AVATAR_SIZES: (u32, u32) = (24, 200);
pub const CHAT_WIDTHS: (u32, u32) = (480, 2400);
pub const MESSAGE_GAPS: (u32, u32) = (0, 40);

/// The id of the built-in layout used when none is chosen.
pub const DEFAULT_LAYOUT: Uuid = Uuid::nil();
/// The id of the built-in layout with bubbles.
pub const BUBBLES_LAYOUT: Uuid = Uuid::from_u128(1);

/// The layouts that come with shima: added once, then like any other.
pub fn built_in() -> [Layout; 2] {
    [
        Layout { id: DEFAULT_LAYOUT, name: "Rows".into(), ..Layout::default() },
        Layout {
            id: BUBBLES_LAYOUT,
            name: "Bubbles".into(),
            avatar_size: 48,
            avatar_shape: AvatarShape::Square,
            avatar_corners: 50,
            bubbles: true,
            borders: true,
            user_right: true,
            ..Layout::default()
        },
    ]
}

impl Layout {
    /// It with every number within its limits.
    #[must_use]
    pub fn clamped(mut self) -> Self {
        self.avatar_size = self.avatar_size.clamp(AVATAR_SIZES.0, AVATAR_SIZES.1);
        self.avatar_corners = self.avatar_corners.min(50);
        self.message_gap = self.message_gap.min(MESSAGE_GAPS.1);
        self.chat_width = self.chat_width.map(|w| w.clamp(CHAT_WIDTHS.0, CHAT_WIDTHS.1));
        self
    }

    /// Whether `other` is laid out the same (its name aside).
    pub fn looks_like(&self, other: &Layout) -> bool {
        let plain = |l: &Layout| Layout { id: Uuid::nil(), name: String::new(), updated_at: 0, ..l.clone() };
        plain(self) == plain(other)
    }

    /// The stylesheet's variables set to this layout.
    pub fn css(&self) -> String {
        let ratio = match self.avatar_shape {
            AvatarShape::Portrait => "2 / 3",
            AvatarShape::Square => "1",
        };
        let width = self.chat_width.map_or_else(|| "none".to_owned(), |w| format!("{w}px"));
        format!(
            "--chat-avatar: {}px; --avatar-ratio: {ratio}; --avatar-round: {}; --chat-width: {width}; \
             --message-gap: {}px;",
            self.avatar_size,
            f64::from(self.avatar_corners) / 100.0,
            self.message_gap,
        )
    }

    /// The classes the page's root gets for it.
    pub fn classes(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.bubbles {
            out.push("bubbles");
        }
        if self.bubble_width == BubbleWidth::Full {
            out.push("wide-bubbles");
        }
        if self.borders {
            out.push("message-borders");
        }
        if self.user_right {
            out.push("user-right");
        }
        if !self.chat_avatars {
            out.push("hide-avatar");
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_and_limits() {
        let rows = &built_in()[0];
        assert_eq!(
            rows.css(),
            "--chat-avatar: 80px; --avatar-ratio: 2 / 3; --avatar-round: 0.16; --chat-width: 900px; \
             --message-gap: 8px;"
        );
        assert!(rows.classes().is_empty());
        assert_eq!(built_in()[1].classes(), ["bubbles", "message-borders", "user-right"]);
        let plain = Layout {
            bubble_width: BubbleWidth::Full,
            message_gap: 99,
            chat_avatars: false,
            ..Layout::default()
        };
        assert_eq!(plain.classes(), ["wide-bubbles", "hide-avatar"]);
        assert_eq!(plain.clamped().message_gap, MESSAGE_GAPS.1);
        let wide = Layout { chat_width: None, avatar_size: 1, ..Layout::default() }.clamped();
        assert!(wide.css().contains("--chat-width: none;"));
        assert_eq!(wide.avatar_size, AVATAR_SIZES.0);
        assert!(rows.looks_like(&Layout { name: "Other".into(), ..rows.clone() }));
    }
}
