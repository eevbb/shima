//! How messages are shown in a chat: which details, and which actions are
//! buttons (each user's own, whatever the layout).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// What messages show, and what can be done from them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MessageSettings {
    /// What messages don't show.
    pub hidden: BTreeSet<Detail>,
    /// These actions as buttons on each message, in order…
    pub buttons: Vec<MessageAction>,
    /// …and these in its ⋯ menu.
    pub menu: Vec<MessageAction>,
}

impl Default for MessageSettings {
    fn default() -> Self {
        Self {
            hidden: BTreeSet::from([Detail::SwipeCount]),
            buttons: vec![MessageAction::Edit],
            menu: MessageAction::ALL[1..].to_vec(),
        }
    }
}

impl MessageSettings {
    /// Whether messages show `detail`.
    pub fn shows(&self, detail: Detail) -> bool {
        !self.hidden.contains(&detail)
    }

    /// It with each action once: as a button, or else in the menu.
    #[must_use]
    pub fn normalized(mut self) -> Self {
        let mut seen = Vec::new();
        self.buttons.retain(|a| {
            !seen.contains(a) && {
                seen.push(*a);
                true
            }
        });
        self.menu.retain(|a| {
            !seen.contains(a) && {
                seen.push(*a);
                true
            }
        });
        self.menu.extend(MessageAction::ALL.into_iter().filter(|a| !seen.contains(a)));
        self
    }
}

/// Something a message shows besides its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    Time,
    Provider,
    StopReason,
    Number,
    Tokens,
    Timer,
    /// Its swipe count, on messages without the swipe arrows.
    SwipeCount,
}

impl Detail {
    pub const ALL: [Detail; 7] = [
        Detail::Time,
        Detail::Provider,
        Detail::StopReason,
        Detail::Number,
        Detail::Tokens,
        Detail::Timer,
        Detail::SwipeCount,
    ];
}

/// Something that can be done to a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageAction {
    Edit,
    /// The list of its swipes.
    Swipes,
    AddAbove,
    Branch,
    /// Summarize the messages up to it.
    Summarize,
    DeleteSwipe,
    DeleteMessage,
}

impl MessageAction {
    pub const ALL: [MessageAction; 7] = [
        MessageAction::Edit,
        MessageAction::Swipes,
        MessageAction::AddAbove,
        MessageAction::Branch,
        MessageAction::Summarize,
        MessageAction::DeleteSwipe,
        MessageAction::DeleteMessage,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_action_once() {
        use MessageAction::*;
        let m = MessageSettings {
            buttons: vec![Branch, Edit, Branch],
            menu: vec![Edit, DeleteMessage],
            ..Default::default()
        }
        .normalized();
        assert_eq!(m.buttons, [Branch, Edit]);
        assert_eq!(m.menu, [DeleteMessage, Swipes, AddAbove, Summarize, DeleteSwipe]);
    }
}
