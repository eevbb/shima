//! Chat files: `data/chats/<id>/chat.jsonl` holds the header on its first
//! line and one event per line after it; `summary.json` caches the list view.

use std::collections::VecDeque;
use std::path::Path;

use anyhow::{Context, bail};
use shima_protocol::chat::{Chat, ChatEvent, ChatHeader, ChatSummary};
use tokio::io::AsyncWriteExt;

use crate::storage;

/// How many recent events are kept in memory for reconnecting clients.
pub const REPLAY_EVENTS: usize = 1000;

fn lines_of(header: &ChatHeader, events: &[ChatEvent]) -> anyhow::Result<Vec<u8>> {
    let mut out = serde_json::to_vec(header)?;
    out.push(b'\n');
    out.extend(event_lines(events)?);
    Ok(out)
}

fn event_lines(events: &[ChatEvent]) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    for event in events {
        serde_json::to_writer(&mut out, event)?;
        out.push(b'\n');
    }
    Ok(out)
}

/// Write a new chat log.
pub async fn create(path: &Path, header: &ChatHeader, events: &[ChatEvent]) -> anyhow::Result<()> {
    storage::write_atomic(path, lines_of(header, events)?).await
}

/// Append events to a chat log.
pub async fn append(path: &Path, events: &[ChatEvent]) -> anyhow::Result<()> {
    let bytes = event_lines(events)?;
    let mut file = tokio::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .await
        .with_context(|| format!("opening {}", path.display()))?;
    file.write_all(&bytes).await.with_context(|| format!("writing {}", path.display()))?;
    file.flush().await?;
    Ok(())
}

/// Read a chat log, returning the chat and its most recent events.
///
/// A broken last line (a crash mid-write) is ignored; anything else that
/// doesn't parse or apply is an error, so a chat is never silently mangled.
pub fn read(path: &Path) -> anyhow::Result<(Chat, VecDeque<ChatEvent>)> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut lines = text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()).peekable();
    let Some((_, first)) = lines.next() else { bail!("{} is empty", path.display()) };
    let header: ChatHeader = serde_json::from_str(first).context("parsing the chat header")?;
    let mut chat = Chat::new(header);
    let mut recent = VecDeque::new();
    while let Some((n, line)) = lines.next() {
        let event: ChatEvent = match serde_json::from_str(line) {
            Ok(event) => event,
            Err(e) if lines.peek().is_none() && !text.ends_with('\n') => {
                tracing::warn!("{}: dropping a partly written last line: {e}", path.display());
                // Cut it off, so the next append starts on a fresh line.
                let keep = text.rfind('\n').map_or(0, |i| i + 1);
                storage::write_atomic_sync(path, &text.as_bytes()[..keep])?;
                break;
            }
            Err(e) => bail!("{} line {}: {e}", path.display(), n + 1),
        };
        chat.apply(event.clone()).with_context(|| format!("{} line {}", path.display(), n + 1))?;
        if recent.len() == REPLAY_EVENTS {
            recent.pop_front();
        }
        recent.push_back(event);
    }
    Ok((chat, recent))
}

pub fn read_summary(path: &Path) -> anyhow::Result<ChatSummary> {
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

pub async fn write_summary(path: &Path, summary: &ChatSummary) -> anyhow::Result<()> {
    storage::write_json(path, summary).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use shima_protocol::chat::ChatOp;
    use uuid::Uuid;

    #[tokio::test]
    async fn create_append_read_and_tolerate_a_torn_tail() {
        let dir = std::env::temp_dir().join(format!("shima-test-{}", Uuid::new_v4()));
        let path = dir.join("chat.jsonl");
        let header = ChatHeader {
            id: Uuid::new_v4(),
            owner: Uuid::new_v4(),
            character_id: None,
            title: "a".into(),
            created_at: 1,
            branched_from: None,
            lorebooks: Vec::new(),
            persona_id: None,
            card_lorebook_off: false,
            lorebooks_off: Vec::new(),
        };
        let ev = |seq, title: &str| ChatEvent {
            seq,
            at: seq,
            by: None,
            op: ChatOp::Renamed { title: title.into() },
        };
        create(&path, &header, &[ev(1, "b")]).await.unwrap();
        append(&path, &[ev(2, "c"), ev(3, "d")]).await.unwrap();
        let (chat, recent) = read(&path).unwrap();
        assert_eq!((chat.seq, chat.header.title.as_str(), recent.len()), (3, "d", 3));

        // A torn last line is dropped, and appending afterwards works...
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend_from_slice(br#"{"seq":4,"at":4,"op":"ren"#);
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(read(&path).unwrap().0.seq, 3);
        append(&path, &[ev(4, "e")]).await.unwrap();
        assert_eq!(read(&path).unwrap().0.header.title, "e");
        let mut bytes = std::fs::read(&path).unwrap();
        // ...but a broken line in the middle is an error.
        bytes.extend_from_slice(b"{\"broken\n");
        bytes.extend_from_slice(&serde_json::to_vec(&ev(5, "f")).unwrap());
        bytes.extend_from_slice(b"\n");
        std::fs::write(&path, &bytes).unwrap();
        assert!(read(&path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
