//! One task per open chat: the only writer of its log.
//!
//! The actor applies commands in the order they arrive, so two tabs (or a PC
//! and a phone) editing the same chat never overwrite each other. It also
//! runs the chat's generation: streamed text goes to every watcher as it
//! arrives, and the finished reply is committed as an ordinary event, even
//! if nobody is watching any more.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::logs::Target;
use shima_core::Role;
use shima_core::card::CharacterCard;
use shima_core::lorebook::Lorebook;
use shima_core::lorebook::activate::LoreSource;
use shima_core::prompt::{HistoryEntry, PromptInput, SummaryText};
use shima_protocol::characters::card_lorebook_name;
use shima_protocol::chat::{
    AttachmentKind, Author, AuthorChoice, AuthorsNote, CastAuthor, CharacterId, Chat, ChatCommand, ChatEvent,
    ChatId, ChatOp, ChatSummary, GenInfo, Generation, GenerationKind, GenerationOutcome, Message, MessageId,
    ReplyMode, SummaryVersion, Swipe,
};
use shima_protocol::connections::ProviderKind;
use shima_protocol::logs::{LogState, LogWhat};
use shima_protocol::presets::{AssembledPrompt, Preset, Tokenizer};
use shima_protocol::settings::UserSettings;
use shima_protocol::usage::Used;
use shima_protocol::ws::{ChatSync, Resource, ServerMsg};
use shima_protocol::{UserId, UserInfo};
use shima_providers::{
    ChatMessage, ChatRequest, Completion, Endpoint, ReplyOptions, Sampling, StreamEvent, Wire,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::log;
use super::name_strip::NameStrip;
use super::stop_at::StopAt;
use crate::state::AppState;
use crate::users::now_ms;
use shima_core::macros::MapEnv;
use shima_core::prompt::{macro_env, set_group};
use shima_core::rewrite::{Purpose, Rules};
use shima_protocol::regexes::RegexScript;

mod summarize;
use summarize::{Jobs, SummaryRun, Waiting};

/// Where a connection's messages go.
pub type Outbox = mpsc::UnboundedSender<ServerMsg>;
/// Identifies one WebSocket connection.
pub type ConnId = Uuid;

const EVERYONE_MUTED: &str = "Everyone in this chat is muted: choose who replies.";
const NO_SUMMARY: &str = "That summary no longer exists.";
const LOST_SUMMARY: &str = "The messages that summary covered are gone.";

/// How long an actor with no watchers and no generation stays loaded.
const IDLE: Duration = Duration::from_secs(60);

pub enum ActorMsg {
    Subscribe {
        conn: ConnId,
        user: UserInfo,
        since: Option<u64>,
        outbox: Outbox,
    },
    Unsubscribe {
        conn: ConnId,
    },
    Command {
        user: UserInfo,
        request_id: u64,
        command: ChatCommand,
        outbox: Outbox,
    },
    Snapshot {
        reply: oneshot::Sender<Chat>,
    },
    /// The prompt the next reply would be written from.
    Preview {
        user: UserInfo,
        preset: Option<Box<Preset>>,
        reply: oneshot::Sender<Result<AssembledPrompt, String>>,
    },
    /// A character was renamed: rename its messages. Answers whether any
    /// changed.
    RenameCharacter {
        user: UserInfo,
        character_id: CharacterId,
        name: String,
        reply: oneshot::Sender<Result<bool, String>>,
    },
    /// Stop for good (the chat was deleted).
    Close {
        reason: String,
        reply: oneshot::Sender<()>,
    },
}

/// Answer a message that can't be delivered to a chat (`deleted`: because
/// it was just deleted).
pub fn reject(chat_id: ChatId, msg: ActorMsg, reason: &str, deleted: bool) {
    match msg {
        ActorMsg::Subscribe { outbox, .. } => {
            let _ = outbox.send(ServerMsg::ChatClosed { chat_id, reason: reason.to_owned(), deleted });
        }
        ActorMsg::Command { request_id, outbox, .. } => {
            let _ = outbox.send(ServerMsg::CommandResult { request_id, error: Some(reason.to_owned()) });
        }
        ActorMsg::Close { reply, .. } => {
            let _ = reply.send(());
        }
        ActorMsg::Preview { reply, .. } => {
            let _ = reply.send(Err(reason.to_owned()));
        }
        ActorMsg::RenameCharacter { reply, .. } => {
            let _ = reply.send(Err(reason.to_owned()));
        }
        ActorMsg::Unsubscribe { .. } | ActorMsg::Snapshot { .. } => {}
    }
}

/// Who the user plays as in a chat.
#[derive(Debug, Clone)]
pub struct Playing {
    /// What `{{user}}` resolves to.
    pub name: String,
    /// `{{persona}}`.
    pub description: String,
    pub persona_id: Option<Uuid>,
}

/// The persona `chosen` for a chat (or the user's default), with the
/// username standing in for a missing name.
pub fn playing(user: &UserInfo, settings: &UserSettings, chosen: Option<Uuid>) -> Playing {
    match settings.persona(chosen) {
        Some(p) => Playing {
            name: if p.name.trim().is_empty() { user.username.clone() } else { p.name.trim().to_owned() },
            description: p.description.clone(),
            persona_id: Some(p.id),
        },
        None => Playing { name: user.username.clone(), description: String::new(), persona_id: None },
    }
}

/// A chat's regex scripts that are switched on, in the order they run:
/// the user's global ones, the preset's, then these characters' (each once).
pub async fn regex_scripts(
    state: &AppState,
    settings: &UserSettings,
    preset: &Preset,
    characters: &[CharacterId],
) -> Vec<RegexScript> {
    let regexes = &state.regexes;
    let mut scripts = regexes.enabled(&settings.regexes).await;
    scripts.extend(regexes.enabled(&preset.regexes).await);
    for id in characters {
        for script in regexes.enabled(&state.characters.regexes(*id).await).await {
            if !scripts.iter().any(|s| s.id == script.id) {
                scripts.push(script);
            }
        }
    }
    scripts
}

enum GenMsg {
    Delta(StreamEvent),
    Done(Result<Completion, String>),
}

struct Running {
    generation: Generation,
    rx: mpsc::UnboundedReceiver<GenMsg>,
    task: JoinHandle<()>,
    connection: String,
    provider: ProviderKind,
    model: String,
    started: Instant,
    /// Its request's log.
    log: Uuid,
    /// For swipes and continues: which swipe of the target is affected, and
    /// (for continues) its text before.
    swipe: usize,
    base_text: String,
    base_reasoning: String,
    /// For continues: how long the reasoning before took.
    base_reasoning_ms: Option<u64>,
    /// Removes the character's name from the start of the reply.
    strip: NameStrip,
    /// Ends the reply where another character's line starts.
    stop: StopAt,
    /// Keep the model's thoughts.
    keep_reasoning: bool,
    /// The regex scripts that rewrite the finished reply.
    rewrite: (Rules, MapEnv),
    /// Who asked for it.
    user: UserInfo,
}

/// Everything needed to generate, gathered before anything changes.
struct Prepared {
    endpoint: Endpoint,
    model: String,
    connection: String,
    provider: ProviderKind,
    prompt: PromptContext,
}

/// Who a reply is by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Speaker {
    One(CharacterId),
    /// The cast at once: those not muted.
    All,
}

/// Replies still to write, one after another, after the one being written.
struct Queue {
    user: UserInfo,
    speakers: VecDeque<Speaker>,
}

/// What the prompt is built from.
struct PromptContext {
    speaker: Speaker,
    /// The card of the character replying (the lead's, for a reply by all).
    card: Arc<CharacterCard>,
    /// For a reply by all, the characters it's by.
    together: Vec<(CharacterId, Arc<CharacterCard>)>,
    /// The names of the chat's characters, when there are several.
    group: Vec<String>,
    tokenizer: Tokenizer,
    playing: Playing,
    preset: Arc<Preset>,
    /// Lorebooks to scan, with their names: the chat's, the character's
    /// (embedded, then linked) and the user's global ones.
    books: Vec<(String, Arc<Lorebook>)>,
    /// Regex scripts, in the order they run.
    scripts: Vec<RegexScript>,
}

impl PromptContext {
    /// The regex scripts, ready to run, and the macro values they use.
    fn rules(&self) -> (Rules, MapEnv) {
        let p = &self.playing;
        let mut env = macro_env(&self.card, &p.name, &p.description, Uuid::new_v4().as_u64_pair().0);
        set_group(&mut env, self.card.display_name(), &self.group_names());
        (Rules::new(self.scripts.clone(), &mut env), env)
    }

    fn group_names(&self) -> Vec<&str> {
        self.group.iter().map(String::as_str).collect()
    }

    /// The names of the characters the reply is by.
    fn names(&self) -> Vec<&str> {
        match self.speaker {
            Speaker::One(_) => vec![self.card.display_name()],
            Speaker::All => self.together.iter().map(|(_, c)| c.display_name()).collect(),
        }
    }

    /// Where the reply ends: where someone else's line starts, in a group
    /// (where the history has names).
    fn stop(&self) -> StopAt {
        let mine = self.names();
        let others = self.group.iter().map(String::as_str).filter(|n| !mine.contains(n));
        let you = std::iter::once(self.playing.name.as_str());
        StopAt::new(others.chain(you).filter(|_| !self.group.is_empty()))
    }

    /// Who the reply is by.
    fn author(&self) -> Author {
        match self.speaker {
            Speaker::One(id) => {
                Author::Character { character_id: Some(id), name: self.card.data.name.clone() }
            }
            Speaker::All => Author::cast(
                self.together
                    .iter()
                    .map(|(id, c)| CastAuthor { character_id: *id, name: c.data.name.clone() })
                    .collect(),
            ),
        }
    }
}

struct Actor {
    state: AppState,
    path: PathBuf,
    chat: Chat,
    recent: VecDeque<ChatEvent>,
    subs: HashMap<ConnId, Outbox>,
    running: Option<Running>,
    queue: Option<Queue>,
    /// The summary being written, and those to write after it.
    summary: Option<SummaryRun>,
    summary_jobs: Option<Jobs>,
    /// Commands that write replies, waiting for the summary being written.
    waiting: VecDeque<Waiting>,
    /// Automatic summaries stopped helping (until summarizing by hand).
    auto_paused: bool,
}

pub async fn run(state: AppState, id: ChatId, mut rx: mpsc::UnboundedReceiver<ActorMsg>) {
    let path = state.chats.log_path(id);
    let read_path = path.clone();
    let files_dir = state.chats.files_dir(id);
    let loaded = tokio::task::spawn_blocking(move || {
        let loaded = log::read(&read_path)?;
        super::files::sweep(&files_dir, &super::files::in_use(&loaded.0));
        anyhow::Ok(loaded)
    })
    .await;
    let (chat, recent) = match loaded {
        Ok(Ok(loaded)) => loaded,
        Ok(Err(e)) => return fail(&state, id, rx, &format!("couldn't open chat {id}: {e:#}")),
        Err(e) => return fail(&state, id, rx, &format!("couldn't open chat {id}: {e}")),
    };
    let mut actor = Actor {
        state: state.clone(),
        path,
        chat,
        recent,
        subs: HashMap::new(),
        running: None,
        queue: None,
        summary: None,
        summary_jobs: None,
        waiting: VecDeque::new(),
        auto_paused: false,
    };
    tracing::debug!(chat = %id, "chat opened");
    loop {
        let idle = actor.subs.is_empty() && actor.running.is_none() && actor.summary.is_none();
        tokio::select! {
            msg = rx.recv() => {
                let Some(msg) = msg else { break };
                if let ActorMsg::Close { reason, reply } = msg {
                    actor.close(&reason);
                    let _ = reply.send(());
                    state.chats.retire(id);
                    rx.close();
                    while let Ok(msg) = rx.try_recv() {
                        reject(id, msg, &reason, true);
                    }
                    break;
                }
                actor.handle(msg).await;
            }
            msg = next_gen_msg(&mut actor.running) => actor.on_gen_msg(msg).await,
            result = summarize::next_summary(&mut actor.summary) => actor.on_summary(result).await,
            () = tokio::time::sleep(IDLE), if idle => {
                if state.chats.try_retire(id, &rx) {
                    break;
                }
            }
        }
        actor.pump().await;
    }
    tracing::debug!(chat = %id, "chat closed");
}

/// The chat can't be loaded: answer everything sent so far and stop.
fn fail(state: &AppState, id: ChatId, mut rx: mpsc::UnboundedReceiver<ActorMsg>, error: &str) {
    tracing::error!("{error}");
    state.chats.retire(id);
    rx.close();
    while let Ok(msg) = rx.try_recv() {
        reject(id, msg, "This chat couldn't be loaded; see the server log.", false);
    }
}

async fn next_gen_msg(running: &mut Option<Running>) -> GenMsg {
    match running {
        Some(r) => r.rx.recv().await.unwrap_or_else(|| GenMsg::Done(Err("the generation stopped".into()))),
        None => std::future::pending().await,
    }
}

fn role_of(author: &Author) -> Role {
    match author {
        Author::User { .. } => Role::User,
        Author::Character { .. } | Author::Cast { .. } => Role::Assistant,
        Author::System => Role::System,
    }
}

impl Actor {
    fn id(&self) -> ChatId {
        self.chat.id()
    }

    fn broadcast(&mut self, msg: &ServerMsg) {
        self.subs.retain(|_, outbox| outbox.send(msg.clone()).is_ok());
    }

    fn close(&mut self, reason: &str) {
        if let Some(running) = self.running.take() {
            running.task.abort();
        }
        self.drop_summaries();
        let chat_id = self.id();
        self.broadcast(&ServerMsg::ChatClosed { chat_id, reason: reason.to_owned(), deleted: true });
        self.subs.clear();
    }

    async fn handle(&mut self, msg: ActorMsg) {
        match msg {
            ActorMsg::Subscribe { conn, user, since, outbox } => self.subscribe(conn, &user, since, outbox),
            ActorMsg::Unsubscribe { conn } => {
                self.subs.remove(&conn);
            }
            ActorMsg::Command { user, request_id, command, outbox } => {
                // A reply waits for the summary being written, to have it.
                if command.generates() && self.summary.is_some() && self.chat.header.owner == user.id {
                    self.waiting.push_back(Waiting { user, request_id, command, outbox });
                    return;
                }
                let error = if self.chat.header.owner == user.id {
                    self.command(&user, command).await.err()
                } else {
                    Some("You can't change this chat.".to_owned())
                };
                let _ = outbox.send(ServerMsg::CommandResult { request_id, error });
            }
            ActorMsg::Snapshot { reply } => {
                let _ = reply.send(self.chat.clone());
            }
            ActorMsg::Preview { user, preset, reply } => {
                let result = if self.chat.header.owner == user.id {
                    match self.next_speaker() {
                        Some(speaker) => self.prompt_context(&user, preset.map(|p| *p), speaker).await,
                        None => Err("This chat has no character.".to_owned()),
                    }
                } else {
                    Err("You can't open this chat.".to_owned())
                };
                let result = match result {
                    Ok(ctx) => {
                        let mut prompt = self.assemble(&ctx, GenerationKind::New);
                        prompt.summary_fix = self.summary_fix(&user, &ctx, &prompt).await;
                        Ok(prompt)
                    }
                    Err(e) => Err(e),
                };
                let _ = reply.send(result);
            }
            ActorMsg::RenameCharacter { user, character_id, name, reply } => {
                let owner = self.chat.header.owner == user.id;
                // A reply being written lands with the new name too.
                if let Some(running) = self.running.as_mut()
                    && owner
                {
                    running.generation.author.rename(character_id, &name);
                }
                let result = if !owner {
                    Err("You can't change this chat.".to_owned())
                } else if self.chat.messages.iter().any(|m| m.author.clone().rename(character_id, &name)) {
                    let op = ChatOp::CharacterRenamed { character_id, name };
                    self.commit(vec![op], Some(user.id)).await.map(|()| true)
                } else {
                    Ok(false)
                };
                let _ = reply.send(result);
            }
            ActorMsg::Close { .. } => unreachable!("handled by run"),
        }
    }

    fn subscribe(&mut self, conn: ConnId, user: &UserInfo, since: Option<u64>, outbox: Outbox) {
        let chat_id = self.id();
        if self.chat.header.owner != user.id {
            let _ = outbox.send(ServerMsg::ChatClosed {
                chat_id,
                reason: "You can't open this chat.".into(),
                deleted: false,
            });
            return;
        }
        let oldest = self.recent.front().map_or(self.chat.seq + 1, |e| e.seq);
        let sync = match since {
            // The client is caught up to `since`, and we still have everything after it.
            Some(since) if since <= self.chat.seq && since + 1 >= oldest => {
                ChatSync::Events { events: self.recent.iter().filter(|e| e.seq > since).cloned().collect() }
            }
            _ => ChatSync::Snapshot { chat: Box::new(self.chat.clone()) },
        };
        let generation = self.running.as_ref().map(|r| r.generation.clone());
        let summarizing = self.summarizing();
        if outbox.send(ServerMsg::Subscribed { chat_id, sync, generation, summarizing }).is_ok() {
            self.subs.insert(conn, outbox);
        }
    }

    /// Apply, save and announce a batch of changes, all or nothing.
    async fn commit(&mut self, ops: Vec<ChatOp>, by: Option<UserId>) -> Result<(), String> {
        if ops.is_empty() {
            return Ok(());
        }
        let mut next = self.chat.clone();
        let mut events = Vec::with_capacity(ops.len());
        for op in ops {
            let event = ChatEvent { seq: next.seq + 1, at: now_ms(), by, op };
            next.apply(event.clone()).map_err(|e| e.to_string())?;
            events.push(event);
        }
        if let Err(e) = log::append(&self.path, &events).await {
            tracing::error!("saving chat {}: {e:#}", self.id());
            return Err("The chat couldn't be saved; see the server log.".into());
        }
        self.chat = next;
        for event in &events {
            if self.recent.len() == log::REPLAY_EVENTS {
                self.recent.pop_front();
            }
            self.recent.push_back(event.clone());
        }
        let chat_id = self.id();
        self.broadcast(&ServerMsg::Events { chat_id, events });
        self.save_summary().await;
        Ok(())
    }

    async fn save_summary(&self) {
        // A deleted character keeps the name it had.
        let mut names: HashMap<CharacterId, String> = self
            .state
            .chats
            .summary(self.id())
            .map(|s| s.cast.into_iter().map(|c| (c.character_id, c.name)).collect())
            .unwrap_or_default();
        for m in &self.chat.header.cast {
            if let Some(name) = self.state.characters.name(m.character_id).await {
                names.insert(m.character_id, name);
            }
        }
        let summary = ChatSummary::of(&self.chat, |id| names.get(&id).cloned());
        if let Err(e) = log::write_summary(&self.state.chats.summary_path(self.id()), &summary).await {
            tracing::warn!("saving chat summary: {e:#}");
        }
        self.state.chats.set_summary(summary);
        self.state.notify(Resource::Chats);
    }

    fn message(&self, id: MessageId) -> Result<&Message, String> {
        self.chat.message(id).ok_or_else(|| "That message no longer exists.".to_owned())
    }

    /// The files attached to these messages: to one swipe of them, or to
    /// any.
    fn files_of(&self, ids: &[MessageId], swipe: Option<usize>) -> Vec<String> {
        let messages = self.chat.messages.iter().filter(|m| ids.contains(&m.id));
        let swipes = messages.flat_map(|m| {
            m.swipes.iter().enumerate().filter(move |(i, _)| swipe.is_none_or(|s| s == *i)).map(|(_, s)| s)
        });
        swipes.flat_map(|s| s.attachments.iter().map(|a| a.id.clone())).collect()
    }

    /// Delete the files of `ids` that nothing in the chat has any more.
    async fn delete_unused(&self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        let in_use = super::files::in_use(&self.chat);
        let dir = self.state.chats.files_dir(self.id());
        super::files::delete(&dir, ids.into_iter().filter(|id| !in_use.contains(id))).await;
    }

    /// Refuse to change the message a generation is writing to.
    fn check_not_generating_into(&self, id: MessageId) -> Result<(), String> {
        match &self.running {
            Some(r) if r.generation.target == Some(id) => {
                Err("That message is being written; stop the generation first.".into())
            }
            _ => Ok(()),
        }
    }

    fn check_idle(&self) -> Result<(), String> {
        if self.running.is_some() { Err("A reply is already being written.".into()) } else { Ok(()) }
    }

    async fn command(&mut self, user: &UserInfo, command: ChatCommand) -> Result<(), String> {
        let by = Some(user.id);
        match command {
            ChatCommand::Send { text, as_character, reply_as } => {
                self.check_idle()?;
                let posting = !text.trim().is_empty();
                // Who wrote last once the message is added.
                let last = if posting { as_character } else { self.last_character() };
                let mut speakers = self.speakers(reply_as, last)?;
                if speakers.is_empty() && !posting {
                    return Err(EVERYONE_MUTED.into());
                }
                // Before anything changes: a reply that can't be written
                // leaves the message unsent.
                let first = match speakers.pop_front() {
                    Some(speaker) => Some(self.prepare(user, speaker).await?),
                    None => None,
                };
                if posting {
                    let text = self.rewrite(user, text, Purpose::Added, as_character.is_some(), 0).await;
                    let op = if let Some(id) = as_character {
                        Self::message_by(self.character_author(id).await?, text)
                    } else if let Some(p) = &first {
                        Self::user_message(user, &p.prompt.playing, text)
                    } else {
                        Self::user_message(user, &self.playing(user).await, text)
                    };
                    self.commit(vec![op], by).await?;
                }
                if let Some(first) = first {
                    self.reply(user, first, speakers);
                }
                Ok(())
            }
            ChatCommand::Post { text, as_character } => {
                self.check_idle()?;
                let text = self.rewrite(user, text, Purpose::Added, as_character.is_some(), 0).await;
                let op = if let Some(id) = as_character {
                    Self::message_by(self.character_author(id).await?, text)
                } else {
                    Self::user_message(user, &self.playing(user).await, text)
                };
                self.commit(vec![op], by).await
            }
            ChatCommand::Generate { reply_as } => {
                self.check_idle()?;
                self.generate(user, reply_as).await
            }
            ChatCommand::Regenerate => {
                self.check_idle()?;
                // Another swipe is by the same character. After a user
                // message there is nothing to swipe: new replies.
                match self.last_speaker() {
                    Some(speaker) => {
                        let prepared = self.prepare(user, speaker).await?;
                        self.start(prepared, user, GenerationKind::Swipe);
                        Ok(())
                    }
                    None => self.generate(user, None).await,
                }
            }
            ChatCommand::Continue => {
                self.check_idle()?;
                let speaker =
                    self.last_speaker().ok_or("Only a character's last message can be continued.")?;
                let prepared = self.prepare(user, speaker).await?;
                self.start(prepared, user, GenerationKind::Continue);
                Ok(())
            }
            ChatCommand::Abort { shown } => {
                if let Some(running) = self.running.as_mut() {
                    if let Some(shown) = shown {
                        running.generation.keep(shown);
                    }
                    self.finish(None).await;
                }
                Ok(())
            }
            ChatCommand::Edit { message_id, swipe, text, expected_rev, author } => {
                self.check_not_generating_into(message_id)?;
                let message = self.message(message_id)?;
                if message.rev != expected_rev {
                    return Err("This message was changed elsewhere; look again before editing.".into());
                }
                let old_author = message.author.clone();
                let author = match author {
                    Some(choice) => Some(self.author_of(user, choice).await?).filter(|a| *a != old_author),
                    None => None,
                };
                let character = author.as_ref().unwrap_or(&old_author).is_character();
                let index = self.chat.messages.iter().position(|m| m.id == message_id).unwrap_or(0);
                let depth = self.chat.messages.len().saturating_sub(index + 1);
                let text = self.rewrite(user, text, Purpose::Edited, character, depth).await;
                let mut ops: Vec<ChatOp> =
                    author.map(|author| ChatOp::AuthorSet { message_id, author }).into_iter().collect();
                ops.push(ChatOp::SwipeEdited { message_id, swipe, text, reasoning: None, gen_info: None });
                self.commit(ops, by).await
            }
            ChatCommand::SelectSwipe { message_id, swipe } => {
                self.check_not_generating_into(message_id)?;
                self.commit(vec![ChatOp::SwipeSelected { message_id, swipe }], by).await
            }
            ChatCommand::DeleteSwipe { message_id, swipe } => {
                self.check_not_generating_into(message_id)?;
                let files = self.files_of(&[message_id], Some(swipe));
                self.commit(vec![ChatOp::SwipeDeleted { message_id, swipe }], by).await?;
                self.delete_unused(files).await;
                Ok(())
            }
            ChatCommand::DeleteMessage { message_id } => {
                self.check_not_generating_into(message_id)?;
                let files = self.files_of(&[message_id], None);
                self.commit(vec![ChatOp::MessageDeleted { message_id }], by).await?;
                self.delete_unused(files).await;
                Ok(())
            }
            ChatCommand::Attach { message_id, swipe, attachments } => {
                if self.message(message_id)?.swipes.get(swipe).is_none() {
                    return Err("That swipe no longer exists.".into());
                }
                let dir = self.state.chats.files_dir(self.id());
                let mut checked = Vec::new();
                for a in attachments {
                    let found = super::files::describe(&dir, &a.id, &a.name).await;
                    checked.push(found.ok_or("A file to attach wasn't uploaded; try adding it again.")?);
                }
                if checked.is_empty() {
                    return Ok(());
                }
                self.commit(vec![ChatOp::AttachmentsAdded { message_id, swipe, attachments: checked }], by)
                    .await
            }
            ChatCommand::Detach { message_id, swipe, attachment_id } => {
                let has = self.message(message_id)?.swipes.get(swipe);
                if !has.is_some_and(|s| s.attachments.iter().any(|a| a.id == attachment_id)) {
                    return Ok(());
                }
                let op =
                    ChatOp::AttachmentRemoved { message_id, swipe, attachment_id: attachment_id.clone() };
                self.commit(vec![op], by).await?;
                self.delete_unused(vec![attachment_id]).await;
                Ok(())
            }
            ChatCommand::SetHidden { message_id, hidden } => {
                let m = self.chat.message(message_id).ok_or("That message no longer exists.")?;
                if m.hidden == hidden {
                    return Ok(());
                }
                self.check_not_generating_into(message_id)?;
                self.commit(vec![ChatOp::HiddenSet { message_id, hidden }], by).await
            }
            ChatCommand::DeleteFrom { message_id } => {
                let start = self.chat.index_of(message_id).ok_or("That message no longer exists.")?;
                let doomed: Vec<MessageId> = self.chat.messages[start..].iter().map(|m| m.id).collect();
                for id in &doomed {
                    self.check_not_generating_into(*id)?;
                }
                let files = self.files_of(&doomed, None);
                let ops =
                    doomed.into_iter().map(|message_id| ChatOp::MessageDeleted { message_id }).collect();
                self.commit(ops, by).await?;
                self.delete_unused(files).await;
                Ok(())
            }
            ChatCommand::SetLorebooks { ids } => {
                let mut kept = Vec::new();
                for id in ids {
                    if !kept.contains(&id) && self.state.lorebooks.get(id).await.is_some() {
                        kept.push(id);
                    }
                }
                if kept == self.chat.header.lorebooks {
                    return Ok(());
                }
                let added: Vec<_> = kept
                    .iter()
                    .filter(|b| !self.chat.header.lorebooks.contains(b))
                    .map(|b| (Used::Lorebook, *b))
                    .collect();
                self.commit(vec![ChatOp::LorebooksSet { ids: kept }], by).await?;
                self.state.used(user.id, added).await;
                Ok(())
            }
            ChatCommand::SetLoreOff { mut cards, mut ids } => {
                ids.sort_unstable();
                ids.dedup();
                let h = &self.chat.header;
                cards.retain(|id| h.in_cast(*id));
                if cards == h.cards_lorebook_off && ids == h.lorebooks_off {
                    return Ok(());
                }
                self.commit(vec![ChatOp::LorebooksOffSet { cards, ids }], by).await
            }
            ChatCommand::SetAuthorsNote { mut note } => {
                note.depth = note.depth.min(AuthorsNote::MAX_DEPTH);
                if note == self.chat.header.authors_note {
                    return Ok(());
                }
                self.commit(vec![ChatOp::AuthorsNoteSet { note }], by).await
            }
            ChatCommand::EditSummary { id, text } => {
                let summary = self.chat.summary(id).ok_or(NO_SUMMARY)?;
                let text = text.trim().to_owned();
                if text.is_empty() {
                    return Err("A summary can't be empty; delete it instead.".into());
                }
                if text == summary.text() {
                    return Ok(());
                }
                let fingerprint = self.chat.summary_fingerprint(summary).ok_or(LOST_SUMMARY)?;
                let version =
                    SummaryVersion { text, fingerprint, created_at: now_ms(), gen_info: None, edited: true };
                self.commit(vec![ChatOp::SummaryVersionAdded { id, version }], by).await
            }
            ChatCommand::DeleteSummary { id } => {
                self.chat.summary(id).ok_or(NO_SUMMARY)?;
                self.commit(vec![ChatOp::SummaryDeleted { id }], by).await
            }
            ChatCommand::FixSummaries | ChatCommand::RefreshSummary { .. } | ChatCommand::StopSummarizing => {
                self.summary_command(user, command).await
            }
            ChatCommand::SetPersona { id } => {
                let settings = self.state.settings.get(user.id).await;
                if id.is_some_and(|id| !settings.personas.iter().any(|p| p.id == id)) {
                    return Err("That persona no longer exists.".into());
                }
                if id == self.chat.header.persona_id {
                    return Ok(());
                }
                self.commit(vec![ChatOp::PersonaSet { id }], by).await?;
                self.state.used(user.id, id.map(|p| (Used::Persona, p))).await;
                Ok(())
            }
            ChatCommand::InsertBefore { before } => {
                let author = self.message(before)?.author.clone();
                let message = Message::new(Uuid::new_v4(), author, Swipe::new("", now_ms()));
                self.commit(vec![ChatOp::MessageInserted { message, before }], by).await
            }
            ChatCommand::MoveMessage { message_id, up } => {
                self.check_idle()?;
                let i = self.chat.index_of(message_id).ok_or("That message no longer exists.")?;
                let to =
                    if up { i.checked_sub(1) } else { Some(i + 1).filter(|t| *t < self.chat.messages.len()) };
                match to {
                    Some(to) => self.commit(vec![ChatOp::MessageMoved { message_id, to }], by).await,
                    None => Ok(()),
                }
            }
            ChatCommand::SetAuthor { message_id, author } => {
                self.check_not_generating_into(message_id)?;
                self.message(message_id)?;
                let author = self.author_of(user, author).await?;
                self.commit(vec![ChatOp::AuthorSet { message_id, author }], by).await
            }
            ChatCommand::AddSwipe { message_id } => {
                self.check_not_generating_into(message_id)?;
                self.message(message_id)?;
                let swipe = Swipe::new("", now_ms());
                self.commit(vec![ChatOp::SwipeAdded { message_id, swipe }], by).await
            }
            ChatCommand::MoveSwipe { message_id, from, to } => {
                self.check_not_generating_into(message_id)?;
                self.commit(vec![ChatOp::SwipeMoved { message_id, from, to }], by).await
            }
            ChatCommand::Rename { title } => {
                let title = title.trim();
                if title.is_empty() || title.chars().count() > 200 {
                    return Err("Give the chat a title (up to 200 characters).".into());
                }
                self.commit(vec![ChatOp::Renamed { title: title.to_owned() }], by).await
            }
            ChatCommand::SetCast { mut cast } => {
                if cast.is_empty() {
                    return Err("A chat needs a character.".into());
                }
                let mut seen = std::collections::HashSet::new();
                cast.retain(|m| seen.insert(m.character_id));
                for m in &mut cast {
                    m.chance = m.chance.min(100);
                    // Those already in it stay, even if since deleted.
                    if !self.chat.header.in_cast(m.character_id)
                        && self.state.characters.name(m.character_id).await.is_none()
                    {
                        return Err("That character doesn't exist (it may have been deleted).".into());
                    }
                }
                let dir = self.state.chats.files_dir(self.id());
                for picture in cast.iter().filter_map(|m| m.avatar.as_deref()) {
                    let file = super::files::describe(&dir, picture, "").await;
                    if file.is_none_or(|f| f.kind != AttachmentKind::Picture) {
                        return Err("That picture isn't one of this chat's files.".into());
                    }
                }
                if cast == self.chat.header.cast {
                    return Ok(());
                }
                let before: Vec<String> = super::files::cast_pictures(&self.chat).cloned().collect();
                self.commit(vec![ChatOp::CastSet { cast }], by).await?;
                self.delete_unused(before).await;
                Ok(())
            }
            ChatCommand::SetReplyMode { mode } => {
                if mode == self.chat.header.replies {
                    return Ok(());
                }
                self.commit(vec![ChatOp::ReplyModeSet { mode }], by).await
            }
        }
    }

    /// Who you play as here, as now used.
    async fn playing(&self, user: &UserInfo) -> Playing {
        let settings = self.state.settings.get(user.id).await;
        let playing = playing(user, &settings, self.chat.header.persona_id);
        self.state.used(user.id, playing.persona_id.map(|p| (Used::Persona, p))).await;
        playing
    }

    /// The character the last message is by, if it's one character's (the
    /// lead, for one that doesn't say which).
    fn last_character(&self) -> Option<CharacterId> {
        match self.last_speaker()? {
            Speaker::One(id) => Some(id),
            Speaker::All => None,
        }
    }

    /// Who the last message is by, if by characters.
    fn last_speaker(&self) -> Option<Speaker> {
        match &self.chat.messages.last()?.author {
            Author::Character { character_id, .. } => {
                character_id.or(self.chat.header.lead()).map(Speaker::One)
            }
            Author::Cast { .. } => Some(Speaker::All),
            _ => None,
        }
    }

    /// Whether the cast replies all at once.
    fn together(&self) -> bool {
        let header = &self.chat.header;
        header.replies == ReplyMode::AllInOne && header.cast.len() > 1
    }

    /// Who the next reply would be by if every chance came up, for previews.
    fn next_speaker(&self) -> Option<Speaker> {
        let header = &self.chat.header;
        if self.together() {
            return Some(Speaker::All);
        }
        super::cast::next(&header.cast, self.last_character()).or(header.lead()).map(Speaker::One)
    }

    /// Who replies now: `reply_as` alone, or as the cast decides.
    fn speakers(
        &self,
        reply_as: Option<CharacterId>,
        last: Option<CharacterId>,
    ) -> Result<VecDeque<Speaker>, String> {
        let header = &self.chat.header;
        if header.cast.is_empty() {
            return Err("This chat has no character.".into());
        }
        if let Some(id) = reply_as {
            if !header.in_cast(id) {
                return Err("That character isn't in this chat.".into());
            }
            return Ok(VecDeque::from([Speaker::One(id)]));
        }
        if self.together() {
            let anyone = header.cast.iter().any(|m| !m.muted);
            return Ok(anyone.then_some(Speaker::All).into_iter().collect());
        }
        let rolls = super::cast::rolls(Uuid::new_v4().as_u64_pair().0);
        Ok(super::cast::speakers(&header.cast, last, rolls).into_iter().map(Speaker::One).collect())
    }

    /// New replies at the end.
    async fn generate(&mut self, user: &UserInfo, reply_as: Option<CharacterId>) -> Result<(), String> {
        let mut speakers = self.speakers(reply_as, self.last_character())?;
        let first = speakers.pop_front().ok_or(EVERYONE_MUTED)?;
        let prepared = self.prepare(user, first).await?;
        self.reply(user, prepared, speakers);
        Ok(())
    }

    /// Write a reply, then one by each of `then`, in turn.
    fn reply(&mut self, user: &UserInfo, first: Prepared, then: VecDeque<Speaker>) {
        self.start(first, user, GenerationKind::New);
        self.queue = (!then.is_empty()).then(|| Queue { user: user.clone(), speakers: then });
    }

    /// Start the next reply in the queue, if any. One whose character
    /// can't reply now (deleted, taken out of the cast or muted meanwhile)
    /// is left out.
    async fn next_in_queue(&mut self) {
        while let Some(mut queue) = self.queue.take() {
            let Some(speaker) = queue.speakers.pop_front() else { return };
            let user = queue.user.clone();
            if !queue.speakers.is_empty() {
                self.queue = Some(queue);
            }
            let header = &self.chat.header;
            if let Speaker::One(id) = speaker
                && !header.cast.iter().any(|m| m.character_id == id && !m.muted)
            {
                continue;
            }
            match self.prepare(&user, speaker).await {
                Ok(prepared) => return self.start(prepared, &user, GenerationKind::New),
                Err(e) => tracing::warn!(chat = %self.id(), "a reply was left out: {e}"),
            }
        }
    }

    fn user_message(user: &UserInfo, playing: &Playing, text: String) -> ChatOp {
        let author =
            Author::User { user_id: user.id, name: playing.name.clone(), persona_id: playing.persona_id };
        Self::message_by(author, text)
    }

    fn message_by(author: Author, text: String) -> ChatOp {
        ChatOp::MessageAdded { message: Message::new(Uuid::new_v4(), author, Swipe::new(text, now_ms())) }
    }

    /// Who a message is from, as chosen.
    async fn author_of(&self, user: &UserInfo, choice: AuthorChoice) -> Result<Author, String> {
        match choice {
            AuthorChoice::Character { character_id } => self.character_author(character_id).await,
            AuthorChoice::Cast { mut character_ids } => {
                let mut seen = std::collections::HashSet::new();
                character_ids.retain(|id| seen.insert(*id));
                if let [one] = character_ids[..] {
                    return self.character_author(one).await;
                }
                if character_ids.is_empty() {
                    return Err("Choose who the message is from.".into());
                }
                let mut members = Vec::new();
                for character_id in character_ids {
                    let name = self.character_author(character_id).await?.name().to_owned();
                    members.push(CastAuthor { character_id, name });
                }
                Ok(Author::cast(members))
            }
            AuthorChoice::Persona { id } => {
                let settings = self.state.settings.get(user.id).await;
                if !settings.personas.iter().any(|p| p.id == id) {
                    return Err("That persona no longer exists.".into());
                }
                let p = playing(user, &settings, Some(id));
                self.state.used(user.id, [(Used::Persona, id)]).await;
                Ok(Author::User { user_id: user.id, name: p.name, persona_id: p.persona_id })
            }
        }
    }

    /// A character in the chat, as the author of a message.
    async fn character_author(&self, id: CharacterId) -> Result<Author, String> {
        if !self.chat.header.in_cast(id) {
            return Err("That character isn't in this chat.".into());
        }
        let name = self.state.characters.name(id).await.ok_or("That character was deleted.")?;
        Ok(Author::Character { character_id: Some(id), name })
    }

    /// What a reply by `speaker` is written from: its cards, lorebooks and
    /// regex scripts, with the chat's preset (the lead's choice).
    async fn prompt_context(
        &self,
        user: &UserInfo,
        preset: Option<Preset>,
        speaker: Speaker,
    ) -> Result<PromptContext, String> {
        let state = &self.state;
        let settings = state.settings.get(user.id).await;
        let header = &self.chat.header;
        // Those it's by: all but the muted, for all (all, if everyone is).
        let ids: Vec<CharacterId> = match speaker {
            Speaker::One(id) => vec![id],
            Speaker::All => {
                let unmuted = header.cast.iter().filter(|m| !m.muted).map(|m| m.character_id);
                let unmuted: Vec<_> = unmuted.collect();
                if unmuted.is_empty() {
                    header.cast.iter().map(|m| m.character_id).collect()
                } else {
                    unmuted
                }
            }
        };
        let mut cards = Vec::new();
        for id in ids {
            if let Some(card) = state.characters.card(id).await {
                cards.push((id, card));
            }
        }
        let card = match speaker {
            Speaker::One(_) => cards.first().map(|(_, c)| c.clone()),
            Speaker::All => match header.lead() {
                Some(lead) => state.characters.card(lead).await,
                None => None,
            }
            .or_else(|| cards.first().map(|(_, c)| c.clone())),
        };
        let card = card.ok_or(if header.cast.len() > 1 {
            "That character was deleted, so it can't reply."
        } else {
            "This chat's character was deleted, so it can't reply."
        })?;
        let preset = match preset {
            Some(p) => Arc::new(p),
            None => super::choice::preset(state, &settings, header.lead()).await.0,
        };
        let mut group = Vec::new();
        if header.cast.len() > 1 {
            for m in &header.cast {
                if let Some(card) = state.characters.card(m.character_id).await {
                    group.push(card.display_name().to_owned());
                }
            }
        }

        // Ties in the lorebook budget go to the earlier book.
        let chat_books = &self.chat.header.lorebooks;
        let mut books = Vec::new();
        // Left out of the chat: as if already added.
        let mut seen = header.lorebooks_off.clone();
        let mut add_books = async |ids: &[Uuid], books: &mut Vec<(String, Arc<Lorebook>)>| {
            for id in ids {
                if seen.contains(id) {
                    continue;
                }
                seen.push(*id);
                if let Some(book) = state.lorebooks.get(*id).await {
                    books.push((crate::lorebooks::book_name(&book), book));
                }
            }
        };
        add_books(chat_books, &mut books).await;
        // Each character's: its card's (unless left out), then linked ones.
        for (id, card) in &cards {
            if let Some(book) =
                card.data.character_book.as_ref().filter(|_| !header.cards_lorebook_off.contains(id))
            {
                let name = card_lorebook_name(&card.data.name, book.name.as_deref());
                books.push((name, Arc::new(book.clone())));
            }
            add_books(&state.characters.linked_lorebooks(*id).await, &mut books).await;
        }
        add_books(&settings.lorebook_ids, &mut books).await;
        let playing = playing(user, &settings, header.persona_id);
        let tokenizer = super::choice::tokenizer(state, &settings).await;
        let ids: Vec<CharacterId> = cards.iter().map(|(id, _)| *id).collect();
        let scripts = regex_scripts(state, &settings, &preset, &ids).await;
        let together = if speaker == Speaker::All { cards } else { Vec::new() };
        Ok(PromptContext { speaker, card, together, group, tokenizer, playing, preset, books, scripts })
    }

    async fn regex_scripts(&self, settings: &UserSettings, preset: &Preset) -> Vec<RegexScript> {
        let lead: Vec<CharacterId> = self.chat.header.lead().into_iter().collect();
        regex_scripts(&self.state, settings, preset, &lead).await
    }

    /// `text` as the regex scripts that rewrite messages leave it, for a
    /// message `depth` from the end.
    async fn rewrite(
        &self,
        user: &UserInfo,
        text: String,
        purpose: Purpose,
        character: bool,
        depth: usize,
    ) -> String {
        let state = &self.state;
        let settings = state.settings.get(user.id).await;
        let character_id = self.chat.header.lead();
        let preset = super::choice::preset(state, &settings, character_id).await.0;
        let scripts = self.regex_scripts(&settings, &preset).await;
        if !scripts.iter().any(|s| purpose.wants(s.mode)) {
            return text;
        }
        let card = match character_id {
            Some(id) => state.characters.card(id).await,
            None => None,
        };
        let card = card.unwrap_or_default();
        let p = playing(user, &settings, self.chat.header.persona_id);
        let mut env = macro_env(&card, &p.name, &p.description, Uuid::new_v4().as_u64_pair().0);
        Rules::new(scripts, &mut env).apply(&text, purpose, character, depth, &mut env)
    }

    /// Everything for a reply by `speaker`.
    async fn prepare(&self, user: &UserInfo, speaker: Speaker) -> Result<Prepared, String> {
        let state = &self.state;
        let settings = state.settings.get(user.id).await;
        let connections = state.connections.list().await;
        let connection = super::choice::connection(&settings, &connections)
            .ok_or("Choose a connection in Settings first.")?;
        let (endpoint, model) = state.connections.endpoint(connection.id).await.map_err(|e| e.to_string())?;
        if model.is_empty() {
            return Err(format!("Choose a model for the connection \"{}\" first.", connection.name));
        }
        let prompt = self.prompt_context(user, None, speaker).await?;
        // A reply is written with these.
        let with = [(Used::Connection, connection.id), (Used::Preset, prompt.preset.id)]
            .into_iter()
            .chain(prompt.playing.persona_id.map(|p| (Used::Persona, p)));
        state.used(user.id, with).await;
        Ok(Prepared {
            endpoint,
            model,
            connection: connection.name.clone(),
            provider: connection.provider,
            prompt,
        })
    }

    /// The prompt for a generation of `kind`.
    fn assemble(&self, ctx: &PromptContext, kind: GenerationKind) -> AssembledPrompt {
        let messages = &self.chat.messages;
        let history_len = match kind {
            GenerationKind::Swipe => messages.len().saturating_sub(1),
            GenerationKind::New | GenerationKind::Continue => messages.len(),
        };
        // As the regex scripts for the prompt leave them.
        let (rules, mut env) = ctx.rules();
        let texts: Vec<String> = messages[..history_len]
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let depth = history_len - 1 - i;
                rules.apply(m.text(), Purpose::Prompt, m.author.is_character(), depth, &mut env)
            })
            .collect();
        let history: Vec<HistoryEntry<'_>> = messages[..history_len]
            .iter()
            .zip(&texts)
            .map(|(m, text)| {
                // A reply by several has their names in it already.
                let name = if matches!(m.author, Author::Cast { .. }) { "" } else { m.author.name() };
                HistoryEntry { role: role_of(&m.author), name, text, hidden: m.hidden }
            })
            .collect();
        let lore: Vec<LoreSource<'_>> =
            ctx.books.iter().map(|(name, book)| LoreSource { name, book }).collect();
        // A chat that opens with the character's message opens with a greeting.
        let greeting = messages[..history_len]
            .first()
            .filter(|m| matches!(m.author, Author::Character { .. }))
            .map(|m| m.active);
        let together: Vec<&CharacterCard> = ctx.together.iter().map(|(_, c)| c.as_ref()).collect();
        let summaries: Vec<SummaryText<'_>> = self
            .chat
            .summary_spans()
            .into_iter()
            .filter(|s| s.range.1 <= history_len)
            .map(|s| SummaryText { id: s.summary.id, from: s.range.0, to: s.range.1, text: s.summary.text() })
            .collect();
        shima_core::prompt::assemble(&PromptInput {
            preset: &ctx.preset,
            card: &ctx.card,
            group: &ctx.group_names(),
            together: &together,
            user_name: &ctx.playing.name,
            persona: &ctx.playing.description,
            history: &history,
            summaries: &summaries,
            lore: &lore,
            note: &self.chat.header.authors_note,
            greeting,
            seed: Uuid::new_v4().as_u64_pair().0,
            tokenizer: ctx.tokenizer,
        })
    }

    fn start(&mut self, p: Prepared, user: &UserInfo, kind: GenerationKind) {
        let prompt = self.assemble(&p.prompt, kind);
        let s = &p.prompt.preset.sampling;
        let reply = &p.prompt.preset.reply;
        let mut messages: Vec<ChatMessage> = Vec::with_capacity(prompt.parts.len());
        for part in prompt.parts {
            match messages.last_mut() {
                // Consecutive system messages go as one.
                Some(last)
                    if reply.squash_system && last.role == Role::System && part.role == Role::System =>
                {
                    last.content.push('\n');
                    last.content.push_str(&part.content);
                }
                _ => messages.push(ChatMessage { role: part.role, content: part.content }),
            }
        }
        let request = ChatRequest {
            model: p.model.clone(),
            messages,
            options: ReplyOptions {
                stream: reply.stream,
                reasoning: reply.reasoning,
                show_reasoning: reply.show_reasoning,
            },
            sampling: Sampling {
                max_tokens: Some(s.max_tokens),
                temperature: s.temperature,
                top_p: s.top_p,
                top_k: s.top_k,
                frequency_penalty: s.frequency_penalty,
                presence_penalty: s.presence_penalty,
                stop: s.stop.clone(),
            },
        };
        let messages = &self.chat.messages;
        let target = match kind {
            GenerationKind::New => None,
            GenerationKind::Swipe | GenerationKind::Continue => messages.last(),
        };

        let (swipe, base_text, base_reasoning, base_reasoning_ms) = match target {
            Some(m) if kind == GenerationKind::Continue => (
                m.active,
                m.text().to_owned(),
                m.current().reasoning.clone(),
                m.current().gen_info.as_ref().and_then(|g| g.reasoning_ms),
            ),
            _ => (0, String::new(), String::new(), None),
        };
        let generation = Generation {
            id: Uuid::new_v4(),
            kind,
            target: target.map(|m| m.id),
            author: p.prompt.author(),
            started_at: now_ms(),
            by: Some(user.id),
            text: String::new(),
            reasoning: String::new(),
            reasoning_ms: None,
        };

        let (tx, rx) = mpsc::unbounded_channel();
        let http = self.state.http.clone();
        let endpoint = p.endpoint;
        let logs = self.state.logs.clone();
        let target = Target { connection: &p.connection, provider: p.provider, model: &p.model };
        let log = logs.start(user.id, LogWhat::Reply { chat_id: self.id() }, &target);
        let task = tokio::spawn(async move {
            let deltas = tx.clone();
            let mut sink = move |event| {
                let _ = deltas.send(GenMsg::Delta(event));
            };
            let mut tap = |wire: Wire<'_>| logs.tap(log, wire);
            let result = shima_providers::stream_chat(&http, &endpoint, &request, &mut sink, &mut tap).await;
            let _ = tx.send(GenMsg::Done(result.map_err(|e| e.to_string())));
        });
        tracing::debug!(chat = %self.id(), model = %p.model, ?kind, "generation started");
        let chat_id = self.id();
        self.broadcast(&ServerMsg::GenerationStarted { chat_id, generation: generation.clone() });
        self.running = Some(Running {
            generation,
            rx,
            task,
            connection: p.connection,
            provider: p.provider,
            model: p.model,
            started: Instant::now(),
            log,
            swipe,
            base_text,
            base_reasoning,
            base_reasoning_ms,
            // A continued reply already has its start.
            // A reply by several has their names in it.
            strip: NameStrip::new(
                &p.prompt.card.data.name,
                reply.strip_char_name && kind != GenerationKind::Continue && p.prompt.speaker != Speaker::All,
            ),
            stop: p.prompt.stop(),
            keep_reasoning: reply.show_reasoning,
            rewrite: p.prompt.rules(),
            user: user.clone(),
        });
    }

    async fn on_gen_msg(&mut self, msg: GenMsg) {
        let Some(running) = self.running.as_mut() else { return };
        // Send everything that has arrived so far as one delta.
        let (mut text, mut reasoning) = (String::new(), String::new());
        let mut done = None;
        let mut next = Some(msg);
        while let Some(msg) = next.take() {
            match msg {
                GenMsg::Delta(StreamEvent::Text(t)) => {
                    let (shown, stopped) = running.stop.push(&running.strip.push(&t));
                    text.push_str(&shown);
                    if stopped {
                        // As if the provider stopped there.
                        let finish_reason = Some("stop_sequence".to_owned());
                        done = Some(Ok(Completion { finish_reason, ..Completion::default() }));
                        break;
                    }
                }
                GenMsg::Delta(StreamEvent::Reasoning(r)) => {
                    if running.keep_reasoning {
                        reasoning.push_str(&r);
                    }
                }
                GenMsg::Done(result) => {
                    let (shown, _) = running.stop.push(&running.strip.finish());
                    text.push_str(&shown);
                    text.push_str(&running.stop.finish());
                    done = Some(result);
                    break;
                }
            }
            next = running.rx.try_recv().ok();
        }
        if !text.is_empty() || !reasoning.is_empty() {
            let g = &mut running.generation;
            g.text.push_str(&text);
            g.reasoning.push_str(&reasoning);
            // The reasoning is over once the reply's text starts.
            let reasoning_ms =
                (g.reasoning_ms.is_none() && !g.reasoning.is_empty() && !g.text.trim().is_empty())
                    .then(|| millis(running.started.elapsed()));
            if reasoning_ms.is_some() {
                g.reasoning_ms = reasoning_ms;
            }
            let (chat_id, id) = (self.chat.id(), g.id);
            self.broadcast(&ServerMsg::GenerationDelta { chat_id, id, text, reasoning, reasoning_ms });
        }
        if let Some(result) = done {
            self.finish(Some(result)).await;
        }
    }

    /// End the running generation: `None` means aborted by a user.
    async fn finish(&mut self, result: Option<Result<Completion, String>>) {
        let Some(mut running) = self.running.take() else { return };
        running.task.abort();
        self.state.logs.finish(
            running.log,
            match &result {
                None => LogState::Stopped,
                Some(Ok(_)) => LogState::Done,
                Some(Err(e)) => LogState::Failed { error: e.clone() },
            },
        );
        // The reply as the regex scripts that rewrite messages leave it.
        let (rules, env) = &mut running.rewrite;
        let mut rewritten = |text: &str| rules.apply(text, Purpose::Added, true, 0, env);
        let reply_text = rewritten(running.generation.text.trim());
        let continued = rewritten(&format!("{}{}", running.base_text, running.generation.text.trim_end()));
        let g = &running.generation;
        let (finish_reason, usage) = match &result {
            Some(Ok(c)) => (c.finish_reason.clone(), c.usage),
            _ => (None, shima_protocol::connections::Usage::default()),
        };
        let gen_info = GenInfo {
            connection: running.connection.clone(),
            model: running.model.clone(),
            provider: Some(running.provider),
            finish_reason: finish_reason.clone(),
            stopped: result.is_none(),
            usage,
            elapsed_ms: millis(running.started.elapsed()),
            // Stopped (or ended) while still reasoning: all of it was. A
            // continue's adds to the reasoning before it.
            reasoning_ms: shima_protocol::chat::more_reasoning_ms(
                running.base_reasoning_ms,
                match g.reasoning_ms {
                    Some(ms) => Some(ms),
                    None if !g.reasoning.is_empty() => Some(millis(running.started.elapsed())),
                    None => None,
                },
            ),
        };
        let aborted = result.is_none();
        let outcome = match result {
            Some(Err(message)) => GenerationOutcome::Failed { message },
            // Stopped while thinking: the thoughts are kept, if shown.
            _ if aborted && g.text.trim().is_empty() && g.reasoning.trim().is_empty() => {
                GenerationOutcome::Aborted
            }
            _ if !aborted && g.text.trim().is_empty() => GenerationOutcome::Failed {
                message: match finish_reason {
                    Some(reason) => format!("The model returned an empty reply (finish reason: {reason})."),
                    None => "The model returned an empty reply.".into(),
                },
            },
            _ => {
                let now = now_ms();
                let reply = || Swipe {
                    text: reply_text.clone(),
                    reasoning: g.reasoning.trim().to_owned(),
                    created_at: now,
                    gen_info: Some(gen_info.clone()),
                    attachments: Vec::new(),
                };
                let op = match (g.kind, g.target) {
                    (GenerationKind::Swipe, Some(message_id)) => {
                        ChatOp::SwipeAdded { message_id, swipe: reply() }
                    }
                    (GenerationKind::Continue, Some(message_id)) => ChatOp::SwipeEdited {
                        message_id,
                        swipe: running.swipe,
                        text: continued,
                        reasoning: Some(shima_protocol::chat::more_reasoning(
                            &running.base_reasoning,
                            &g.reasoning,
                        )),
                        gen_info: Some(gen_info.clone()),
                    },
                    // The new message takes the generation's id, so clients can
                    // swap the streamed text for it in place.
                    _ => ChatOp::MessageAdded { message: Message::new(g.id, g.author.clone(), reply()) },
                };
                match self.commit(vec![op], g.by).await {
                    Ok(()) if aborted => GenerationOutcome::Aborted,
                    Ok(()) => GenerationOutcome::Done,
                    Err(message) => GenerationOutcome::Failed { message },
                }
            }
        };
        tracing::debug!(chat = %self.id(), ?outcome, "generation ended");
        let go_on = outcome == GenerationOutcome::Done;
        let (chat_id, id) = (self.id(), running.generation.id);
        self.broadcast(&ServerMsg::GenerationEnded { chat_id, id, outcome: outcome.clone() });
        // Stopped or failed: the replies after it aren't written either.
        if go_on {
            self.next_in_queue().await;
        } else {
            self.queue = None;
        }
        if self.running.is_none() {
            let owner = self.chat.header.owner;
            let _ = self.state.to_user.send((owner, ServerMsg::RepliesEnded { chat_id, id, outcome }));
            // The replies are written: summarize what they pushed out.
            if go_on {
                self.auto_summarize(&running.user).await;
            }
        }
    }
}

fn millis(d: std::time::Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}
