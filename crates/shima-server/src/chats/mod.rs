//! Chats: storage, the in-memory index, and one actor per open chat.
//!
//! Every change to a chat goes through its actor (see [`actor`]), which
//! orders changes, writes them to the log, and sends them to every connection
//! watching the chat. Actors start when a chat is first used and stop after a
//! while with nobody watching and nothing generating.

pub mod actor;
mod cast;
pub mod choice;
mod dimensions;
pub mod files;
pub mod log;
mod name_strip;
mod stop_at;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError, RwLock};
use std::time::Duration;

use anyhow::Context;
use shima_core::macros::{RenderMode, render};
use shima_protocol::UserInfo;
use shima_protocol::chat::{
    Author, CastMember, CharacterId, Chat, ChatEvent, ChatHeader, ChatId, ChatOp, ChatSummary, Message,
    MessageId, Swipe,
};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::state::AppState;
use crate::users::now_ms;
use actor::ActorMsg;

pub struct ChatHub {
    dir: PathBuf,
    actors: Mutex<HashMap<ChatId, mpsc::UnboundedSender<ActorMsg>>>,
    index: RwLock<HashMap<ChatId, ChatSummary>>,
}

#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    #[error("{0}")]
    Invalid(String),
    #[error("no such chat")]
    NotFound,
    #[error(transparent)]
    Io(#[from] anyhow::Error),
}

impl ChatHub {
    pub fn load(dir: PathBuf) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut index = HashMap::new();
        for item in std::fs::read_dir(&dir)? {
            let item = item?;
            let Some(id) = item.file_name().to_str().and_then(|n| Uuid::parse_str(n).ok()) else { continue };
            let path = item.path();
            let summary = log::read_summary(&path.join("summary.json")).or_else(|_| {
                // Missing or stale summary: rebuild it from the log.
                log::read(&path.join("chat.jsonl")).map(|(chat, _)| ChatSummary::of(&chat, |_| None))
            });
            match summary {
                Ok(summary) if summary.id == id => {
                    index.insert(id, summary);
                }
                Ok(_) => tracing::warn!("skipping chat {id}: its summary is for another chat"),
                Err(e) => tracing::warn!("skipping chat {id}: {e:#}"),
            }
        }
        tracing::debug!("loaded {} chats", index.len());
        Ok(Self { dir, actors: Mutex::default(), index: RwLock::new(index) })
    }

    fn chat_dir(&self, id: ChatId) -> PathBuf {
        self.dir.join(id.to_string())
    }

    /// Where the files attached to the chat's messages are kept.
    pub fn files_dir(&self, id: ChatId) -> PathBuf {
        self.chat_dir(id).join("files")
    }

    pub fn log_path(&self, id: ChatId) -> PathBuf {
        self.chat_dir(id).join("chat.jsonl")
    }

    pub fn summary_path(&self, id: ChatId) -> PathBuf {
        self.chat_dir(id).join("summary.json")
    }

    pub fn summary(&self, id: ChatId) -> Option<ChatSummary> {
        self.index.read().unwrap_or_else(PoisonError::into_inner).get(&id).cloned()
    }

    /// The chats `user` can open, most recently changed first.
    pub fn list(&self, user: &UserInfo) -> Vec<ChatSummary> {
        let index = self.index.read().unwrap_or_else(PoisonError::into_inner);
        let mut list: Vec<_> = index.values().filter(|s| s.owner == user.id).cloned().collect();
        list.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
        list
    }

    pub(crate) fn set_summary(&self, summary: ChatSummary) {
        let mut index = self.index.write().unwrap_or_else(PoisonError::into_inner);
        // A deleted chat stays deleted.
        if let Some(slot) = index.get_mut(&summary.id) {
            *slot = summary;
        }
    }

    /// Deliver a message to a chat's actor, starting it if needed. Gives the
    /// message back if there is no such chat.
    pub fn send(&self, state: &AppState, id: ChatId, msg: ActorMsg) -> Result<(), Box<ActorMsg>> {
        if !self.index.read().unwrap_or_else(PoisonError::into_inner).contains_key(&id) {
            return Err(Box::new(msg));
        }
        // Holding the lock while sending means an actor that is retiring
        // (which takes the same lock) either sees this message or is gone.
        let mut actors = self.actors.lock().unwrap_or_else(PoisonError::into_inner);
        let msg = match actors.get(&id) {
            Some(tx) => match tx.send(msg) {
                Ok(()) => return Ok(()),
                Err(mpsc::error::SendError(msg)) => msg,
            },
            None => msg,
        };
        let (tx, rx) = mpsc::unbounded_channel();
        tx.send(msg).expect("receiver is alive");
        actors.insert(id, tx);
        tokio::spawn(actor::run(state.clone(), id, rx));
        Ok(())
    }

    /// Deliver a message only if the chat's actor is running.
    pub fn send_if_running(&self, id: ChatId, msg: ActorMsg) {
        if let Some(tx) = self.actors.lock().unwrap_or_else(PoisonError::into_inner).get(&id) {
            let _ = tx.send(msg);
        }
    }

    /// Called by an idle actor: stop it, unless messages arrived meanwhile.
    pub(crate) fn try_retire(&self, id: ChatId, rx: &mpsc::UnboundedReceiver<ActorMsg>) -> bool {
        let mut actors = self.actors.lock().unwrap_or_else(PoisonError::into_inner);
        if !rx.is_empty() {
            return false;
        }
        actors.remove(&id);
        true
    }

    /// Called by an actor that is stopping for good (chat deleted or unreadable).
    pub(crate) fn retire(&self, id: ChatId) {
        self.actors.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
    }

    /// Rename a character's messages in `user`'s chats with it in the cast.
    /// Answers how many chats changed.
    pub async fn rename_character(
        &self,
        state: &AppState,
        user: &UserInfo,
        character_id: CharacterId,
        name: &str,
    ) -> Result<usize, ChatError> {
        let ids: Vec<ChatId> =
            self.list(user).into_iter().filter(|s| s.has(character_id)).map(|s| s.id).collect();
        let mut waiting = Vec::with_capacity(ids.len());
        for id in ids {
            let (reply, rx) = oneshot::channel();
            let msg =
                ActorMsg::RenameCharacter { user: user.clone(), character_id, name: name.to_owned(), reply };
            // A chat deleted meanwhile has nothing to rename.
            if self.send(state, id, msg).is_ok() {
                waiting.push(rx);
            }
        }
        let mut changed = 0;
        let mut failed = None;
        for rx in waiting {
            match rx.await {
                Ok(Ok(true)) => changed += 1,
                Ok(Ok(false)) | Err(_) => {}
                Ok(Err(e)) => failed = Some(e),
            }
        }
        match failed {
            Some(e) => Err(ChatError::Invalid(format!("{changed} chats were renamed, but not all: {e}"))),
            None => Ok(changed),
        }
    }

    /// The current state of a chat, from its actor.
    pub async fn snapshot(&self, state: &AppState, id: ChatId) -> Result<Chat, ChatError> {
        let (reply, rx) = oneshot::channel();
        self.send(state, id, ActorMsg::Snapshot { reply }).map_err(|_| ChatError::NotFound)?;
        rx.await.map_err(|_| ChatError::NotFound)
    }

    async fn insert(
        &self,
        header: ChatHeader,
        ops: Vec<ChatOp>,
        names: &HashMap<CharacterId, String>,
    ) -> anyhow::Result<ChatSummary> {
        let mut chat = Chat::new(header.clone());
        let mut events = Vec::new();
        for op in ops {
            // An imported message was added when it was written.
            let at = match &op {
                ChatOp::MessageAdded { message } => message.created_at.max(header.created_at),
                _ => header.created_at,
            };
            let event = ChatEvent { seq: chat.seq + 1, at, by: Some(header.owner), op };
            chat.apply(event.clone())?;
            events.push(event);
        }
        log::create(&self.log_path(header.id), &header, &events).await?;
        let summary = ChatSummary::of(&chat, |id| names.get(&id).cloned());
        log::write_summary(&self.summary_path(header.id), &summary).await?;
        self.index.write().unwrap_or_else(PoisonError::into_inner).insert(header.id, summary.clone());
        Ok(summary)
    }

    /// Start a new chat with these characters, the first leading. The lead's
    /// greetings become the swipes of the first message (with its greetings
    /// for groups, in a group).
    pub async fn create(
        &self,
        state: &AppState,
        user: &UserInfo,
        mut characters: Vec<CharacterId>,
        title: Option<String>,
    ) -> Result<ChatSummary, ChatError> {
        let mut seen = std::collections::HashSet::new();
        characters.retain(|id| seen.insert(*id));
        let Some(&lead) = characters.first() else {
            return Err(ChatError::Invalid("a chat needs a character".into()));
        };
        let mut names = HashMap::new();
        for &id in &characters {
            let name = state.characters.name(id).await.ok_or_else(|| {
                ChatError::Invalid("that character doesn't exist (it may have been deleted)".into())
            })?;
            names.insert(id, name);
        }
        let card = state.characters.card(lead).await.ok_or_else(|| {
            ChatError::Invalid("that character doesn't exist (it may have been deleted)".into())
        })?;
        let settings = state.settings.get(user.id).await;
        let persona = state.characters.defaults(lead).await.persona_id;
        let playing = actor::playing(user, &settings, persona);
        let now = now_ms();
        let mut env = shima_core::prompt::macro_env(&card, &playing.name, &playing.description, now);
        let group = characters.len() > 1;
        let greetings: Vec<Swipe> = std::iter::once(&card.data.first_mes)
            .chain(&card.data.alternate_greetings)
            .chain(card.data.group_only_greetings.iter().filter(|_| group))
            .filter(|g| !g.trim().is_empty())
            .map(|g| Swipe::new(render(g, &mut env, RenderMode::Prompt).trim(), now))
            .collect();
        let mut ops = Vec::new();
        if !greetings.is_empty() {
            let author = Author::Character { character_id: Some(lead), name: card.data.name.clone() };
            let mut message = Message::new(Uuid::new_v4(), author, greetings[0].clone());
            message.swipes = greetings;
            ops.push(ChatOp::MessageAdded { message });
        }
        let title = title.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
        // The UI sends its local time; the server has no time zone, so UTC.
        let title = title.unwrap_or_else(|| format!("{} UTC", time_title(now)));
        let cast = characters.into_iter().map(CastMember::new).collect();
        let mut header = ChatHeader::new(Uuid::new_v4(), user.id, cast, title, now);
        // The lead's persona for new chats.
        header.persona_id = persona;
        Ok(self.insert(header, ops, &names).await?)
    }

    /// A new chat from a SillyTavern chat file, with `character_id` or the
    /// character the file names.
    pub async fn import(
        &self,
        state: &AppState,
        user: &UserInfo,
        text: &str,
        character_id: Option<CharacterId>,
        file_name: Option<&str>,
    ) -> Result<ChatSummary, ChatError> {
        use shima_core::sillytavern::{self, Speaker};
        let now = now_ms();
        let st = sillytavern::chat(text, now).map_err(|e| ChatError::Invalid(e.to_string()))?;
        let character_id = if let Some(id) = character_id {
            id
        } else {
            let wanted = st.character_name.trim().to_lowercase();
            let matches: Vec<_> = state
                .characters
                .list()
                .await
                .into_iter()
                .filter(|c| c.name.trim().to_lowercase() == wanted)
                .collect();
            match &matches[..] {
                [one] => one.id,
                [] => {
                    return Err(ChatError::Invalid(format!(
                        "there's no character named \"{}\": import the character first, or import the chat \
                         from the character's page",
                        st.character_name
                    )));
                }
                _ => {
                    return Err(ChatError::Invalid(format!(
                        "several characters are named \"{}\": import the chat from the right one's page",
                        st.character_name
                    )));
                }
            }
        };
        let name = state.characters.name(character_id).await.ok_or_else(|| {
            ChatError::Invalid("that character doesn't exist (it may have been deleted)".into())
        })?;
        let settings = state.settings.get(user.id).await;
        let ops = imported_ops(st.messages, Vec::new(), |m| match m.speaker {
            Speaker::User => Author::User {
                user_id: user.id,
                persona_id: settings.personas.iter().find(|p| p.name.trim() == m.name.trim()).map(|p| p.id),
                name: m.name.clone(),
            },
            Speaker::Character => {
                Author::Character { character_id: Some(character_id), name: m.name.clone() }
            }
            Speaker::System => Author::System,
        });
        let title = sillytavern::name_from_file(file_name).unwrap_or_else(|| format!("{name} (imported)"));
        let cast = vec![CastMember::new(character_id)];
        let mut header = ChatHeader::new(Uuid::new_v4(), user.id, cast, title, st.created_at.unwrap_or(now));
        header.authors_note = sillytavern::folder::authors_note(&st.metadata).unwrap_or_default();
        Ok(self.insert(header, ops, &HashMap::from([(character_id, name)])).await?)
    }

    /// Add a chat made elsewhere (by an import), named with `names`.
    pub async fn add(
        &self,
        header: ChatHeader,
        ops: Vec<ChatOp>,
        names: &HashMap<CharacterId, String>,
    ) -> anyhow::Result<ChatSummary> {
        self.insert(header, ops, names).await
    }

    /// A new chat with a copy of the messages up to and including `message_id`.
    pub async fn branch(
        &self,
        state: &AppState,
        user: &UserInfo,
        id: ChatId,
        message_id: MessageId,
    ) -> Result<ChatSummary, ChatError> {
        let chat = self.snapshot(state, id).await?;
        if chat.header.owner != user.id {
            return Err(ChatError::NotFound);
        }
        let end = chat.index_of(message_id).ok_or_else(|| ChatError::Invalid("no such message".into()))?;
        let ops = chat.messages[..=end].iter().map(|m| ChatOp::MessageAdded { message: m.clone() }).collect();
        let kept_files: std::collections::HashSet<String> = chat.messages[..=end]
            .iter()
            .flat_map(|m| &m.swipes)
            .flat_map(|s| &s.attachments)
            .map(|a| a.id.clone())
            .chain(files::cast_pictures(&chat).cloned())
            .collect();
        let header = ChatHeader {
            id: Uuid::new_v4(),
            title: format!("{} (branch)", chat.header.title),
            created_at: now_ms(),
            branched_from: Some(id),
            summaries: chat.summaries_up_to(end),
            ..chat.header
        };
        let names = self.summary(id).map(|s| s.cast.into_iter().map(|c| (c.character_id, c.name)).collect());
        files::copy(&self.files_dir(id), &self.files_dir(header.id), &kept_files).await?;
        Ok(self.insert(header, ops, &names.unwrap_or_default()).await?)
    }

    pub async fn delete(&self, user: &UserInfo, id: ChatId) -> Result<(), ChatError> {
        {
            let mut index = self.index.write().unwrap_or_else(PoisonError::into_inner);
            if index.get(&id).is_none_or(|s| s.owner != user.id) {
                return Err(ChatError::NotFound);
            }
            index.remove(&id);
        }
        // Let a running actor stop (and tell its watchers) before the files go.
        let (reply, done) = oneshot::channel();
        self.send_if_running(id, ActorMsg::Close { reason: "This chat was deleted.".into(), reply });
        let _ = tokio::time::timeout(Duration::from_secs(5), done).await;
        let dir = self.chat_dir(id);
        tokio::fs::remove_dir_all(&dir).await.with_context(|| format!("deleting {}", dir.display()))?;
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests;

/// A SillyTavern chat's messages, each added by `author`, with the files
/// kept for each of their swipes (in order; none for those past the end).
pub fn imported_ops(
    messages: Vec<shima_core::sillytavern::ChatMessage>,
    attachments: Vec<Vec<Vec<shima_protocol::chat::Attachment>>>,
    author: impl Fn(&shima_core::sillytavern::ChatMessage) -> Author,
) -> Vec<ChatOp> {
    let mut attachments = attachments.into_iter();
    messages
        .into_iter()
        .map(|m| {
            let mut message = Message::new(Uuid::new_v4(), author(&m), m.swipes[0].clone());
            message.swipes = m.swipes;
            message.active = m.active;
            message.created_at = m.created_at;
            message.hidden = m.hidden;
            let mut files = attachments.next().unwrap_or_default().into_iter();
            for swipe in &mut message.swipes {
                swipe.attachments = files.next().unwrap_or_default();
            }
            ChatOp::MessageAdded { message }
        })
        .collect()
}

/// `2026/12/14 18:05:09` for a time in ms since the epoch (UTC).
fn time_title(ms: u64) -> String {
    let secs = ms / 1000;
    let days = i64::try_from(secs / 86_400).unwrap_or_default();
    let (h, m, s) = (secs % 86_400 / 3600, secs % 3600 / 60, secs % 60);
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year}/{month:02}/{day:02} {h:02}:{m:02}:{s:02}")
}
