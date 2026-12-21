//! How messages are shown in a chat: which details, and which actions are
//! buttons (each user's own, whatever the layout).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// What messages show, and what can be done from them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MessageSettings {
    /// What messages don't show (of those they show unless told not to).
    pub hidden: BTreeSet<Detail>,
    /// What messages show of those they don't unless told to.
    pub shown: BTreeSet<Detail>,
    /// These actions as buttons on each message, in order…
    #[serde(deserialize_with = "known_actions")]
    pub buttons: Vec<MessageAction>,
    /// …and these in its ⋯ menu.
    #[serde(deserialize_with = "known_actions")]
    pub menu: Vec<MessageAction>,
}

impl Default for MessageSettings {
    fn default() -> Self {
        Self {
            hidden: BTreeSet::from([Detail::SwipeCount]),
            shown: BTreeSet::new(),
            buttons: vec![MessageAction::Edit],
            menu: MessageAction::ALL[1..].to_vec(),
        }
    }
}

impl MessageSettings {
    /// Whether messages show `detail`.
    pub fn shows(&self, detail: Detail) -> bool {
        if detail.opt_in() { self.shown.contains(&detail) } else { !self.hidden.contains(&detail) }
    }

    /// Show `detail`, or not.
    pub fn set_shown(&mut self, detail: Detail, on: bool) {
        let (add, remove) = if detail.opt_in() { (on, !on) } else { (!on, on) };
        let set = if detail.opt_in() { &mut self.shown } else { &mut self.hidden };
        if add {
            set.insert(detail);
        } else if remove {
            set.remove(&detail);
        }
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
        // Those it lacks (new ones) go in the menu, above any deleting.
        for a in MessageAction::ALL.into_iter().filter(|a| !seen.contains(a)) {
            let at = if a.deletes() { None } else { self.menu.iter().position(|m| m.deletes()) };
            self.menu.insert(at.unwrap_or(self.menu.len()), a);
        }
        self
    }
}

/// A list of actions, leaving out those this version doesn't know (ones
/// since removed).
fn known_actions<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<MessageAction>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Maybe {
        Known(MessageAction),
        Other(serde::de::IgnoredAny),
    }
    let list = Vec::<Maybe>::deserialize(d)?;
    Ok(list
        .into_iter()
        .filter_map(|m| match m {
            Maybe::Known(a) => Some(a),
            Maybe::Other(_) => None,
        })
        .collect())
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
    /// How deep in summaries it is: 1 if a summary covers it, 2 if that
    /// summary was combined into another, and so on.
    SummaryLevel,
}

impl Detail {
    /// Whether messages show it only once asked to (it came after settings
    /// were saved without it in `hidden`).
    pub fn opt_in(self) -> bool {
        matches!(self, Detail::SummaryLevel)
    }

    pub const ALL: [Detail; 8] = [
        Detail::Time,
        Detail::Provider,
        Detail::StopReason,
        Detail::Number,
        Detail::Tokens,
        Detail::Timer,
        Detail::SwipeCount,
        Detail::SummaryLevel,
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
    /// Hide it from the prompt, or show it there again.
    Hide,
    /// Attach files to it.
    AddFiles,
    DeleteSwipe,
    DeleteMessage,
}

impl MessageAction {
    pub const ALL: [MessageAction; 8] = [
        MessageAction::Edit,
        MessageAction::Swipes,
        MessageAction::AddAbove,
        MessageAction::Branch,
        MessageAction::Hide,
        MessageAction::AddFiles,
        MessageAction::DeleteSwipe,
        MessageAction::DeleteMessage,
    ];

    /// Whether it deletes something.
    pub fn deletes(self) -> bool {
        matches!(self, MessageAction::DeleteSwipe | MessageAction::DeleteMessage)
    }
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
        assert_eq!(m.menu, [Swipes, AddAbove, Hide, AddFiles, DeleteMessage, DeleteSwipe]);
    }

    #[test]
    fn unknown_actions_are_left_out() {
        let m: MessageSettings =
            serde_json::from_str(r#"{"buttons": ["edit", "gone"], "menu": ["gone", "branch"]}"#).unwrap();
        assert_eq!(m.buttons, [MessageAction::Edit]);
        assert_eq!(m.menu, [MessageAction::Branch]);
    }
}
