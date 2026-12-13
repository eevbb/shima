//! Reshaping a generic message list for APIs with stricter rules
//! (Anthropic, Gemini): a separate system prompt, user/assistant turns that
//! alternate and start with the user, and no empty messages.

use shima_core::Role;

use crate::ChatMessage;

/// Placeholder user turn for conversations that would otherwise start with the assistant.
pub const START_PLACEHOLDER: &str = "[Start]";

pub struct Alternating {
    /// Leading system messages, joined.
    pub system: Option<String>,
    /// Alternating turns starting with `User`; never `System`.
    pub turns: Vec<(Role, String)>,
}

/// Leading system messages become the system prompt; later ones become user
/// turns (these APIs have no mid-chat system role); consecutive same-role
/// turns are merged.
pub fn alternating(messages: &[ChatMessage]) -> Alternating {
    let leading = messages.iter().take_while(|m| m.role == Role::System).count();
    let system: Vec<&str> =
        messages[..leading].iter().map(|m| m.content.as_str()).filter(|c| !c.trim().is_empty()).collect();

    let mut turns: Vec<(Role, String)> = Vec::new();
    for message in &messages[leading..] {
        if message.content.trim().is_empty() {
            continue;
        }
        let role = if message.role == Role::System { Role::User } else { message.role };
        match turns.last_mut() {
            Some((last, text)) if *last == role => {
                text.push_str("\n\n");
                text.push_str(&message.content);
            }
            _ => turns.push((role, message.content.clone())),
        }
    }
    if turns.first().is_none_or(|(role, _)| *role != Role::User) {
        turns.insert(0, (Role::User, START_PLACEHOLDER.to_owned()));
    }
    Alternating { system: (!system.is_empty()).then(|| system.join("\n\n")), turns }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(role: Role, content: &str) -> ChatMessage {
        ChatMessage { role, content: content.into() }
    }

    #[test]
    fn splits_merges_and_fixes_start() {
        let out = alternating(&[
            m(Role::System, "sys1"),
            m(Role::System, "sys2"),
            m(Role::Assistant, "greeting"),
            m(Role::User, "hi"),
            m(Role::System, "note"),
            m(Role::User, ""),
            m(Role::Assistant, "a"),
            m(Role::Assistant, "b"),
        ]);
        assert_eq!(out.system.as_deref(), Some("sys1\n\nsys2"));
        assert_eq!(
            out.turns,
            [
                (Role::User, START_PLACEHOLDER.to_owned()),
                (Role::Assistant, "greeting".to_owned()),
                (Role::User, "hi\n\nnote".to_owned()),
                (Role::Assistant, "a\n\nb".to_owned()),
            ]
        );
    }

    #[test]
    fn system_only_gets_a_user_turn() {
        let out = alternating(&[m(Role::System, "only system")]);
        assert_eq!(out.turns, [(Role::User, START_PLACEHOLDER.to_owned())]);
    }
}
