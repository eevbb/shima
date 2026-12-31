//! Chat actors end to end: two connections watching one chat, a streamed
//! generation from a mock provider, stale edits and catch-up replay.

use std::fmt::Write as _;
use std::time::Duration;

use shima_protocol::UserInfo;
use shima_protocol::characters::CharacterFields;
use shima_protocol::chat::{
    Attachment, AttachmentKind, Author, AuthorChoice, AuthorsNote, CastMember, ChatCommand, ChatOp,
    GenerationOutcome, ReplyMode,
};
use shima_protocol::connections::{AuthHeader, ConnectionInput, ProviderKind};
use shima_protocol::settings::{Persona, UserSettings};
use shima_protocol::ws::{ChatSync, ServerMsg};
use tokio::sync::{broadcast, mpsc, watch};
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::actor::ActorMsg;
use crate::characters::CharacterStore;
use crate::chats::ChatHub;
use crate::config::Config;
use crate::connections::ConnectionStore;
use crate::lorebooks::LorebookStore;
use crate::presets::PresetStore;
use crate::sessions::SessionStore;
use crate::settings::SettingsStore;
use crate::state::{AppState, Inner};
use crate::users::UserStore;

struct Client {
    tx: mpsc::UnboundedSender<ServerMsg>,
    rx: mpsc::UnboundedReceiver<ServerMsg>,
    id: Uuid,
}

impl Client {
    fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self { tx, rx, id: Uuid::new_v4() }
    }

    async fn next(&mut self) -> ServerMsg {
        tokio::time::timeout(Duration::from_secs(5), self.rx.recv()).await.expect("timed out").expect("open")
    }

    /// Skip messages until one matches.
    async fn until<T>(&mut self, mut f: impl FnMut(ServerMsg) -> Option<T>) -> T {
        loop {
            if let Some(found) = f(self.next().await) {
                return found;
            }
        }
    }
}

pub(crate) async fn setup(provider_url: &str) -> (AppState, UserInfo, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("shima-test-{}", Uuid::new_v4()));
    let (_, shutdown) = watch::channel(false);
    let connections = ConnectionStore::load(dir.join("connections.json"), dir.join("secrets.json")).unwrap();
    let state = AppState::new(Inner {
        config: Config::default(),
        users: UserStore::load(dir.join("users.json")).unwrap(),
        sessions: SessionStore::load(dir.join("sessions.json"), 1).unwrap(),
        connections,
        characters: CharacterStore::load(dir.join("characters")).unwrap(),
        settings: SettingsStore::load(dir.join("settings.json"), dir.join("personas")).unwrap(),
        presets: PresetStore::load(dir.join("presets")).unwrap(),
        lorebooks: LorebookStore::load(dir.join("lorebooks")).unwrap(),
        regexes: crate::regexes::RegexStore::load(dir.join("regexes")).unwrap(),
        themes: crate::library::Library::load(dir.join("themes")).unwrap(),
        layouts: crate::library::Library::load(dir.join("layouts")).unwrap(),
        usage: crate::usage::UsageStore::load(dir.join("usage.json")).unwrap(),
        edits: crate::versions::EditLock::default(),
        models: crate::model_cache::ModelCache::default(),
        pictures: crate::pictures::Pictures::default(),
        chats: ChatHub::load(dir.join("chats")).unwrap(),
        imports: crate::st_import::Imports::new(dir.join("imports")),
        logs: crate::logs::LogStore::new(broadcast::channel(16).0),
        http: shima_providers::http_client(),
        changes: broadcast::channel(16).0,
        to_user: broadcast::channel(16).0,
        shutdown,
    });
    let user = UserInfo { id: Uuid::new_v4(), username: "mo".into(), is_admin: true };
    let conn = state
        .connections
        .create(ConnectionInput {
            name: "mock".into(),
            provider: ProviderKind::Custom,
            model: "m".into(),
            base_url: Some(provider_url.to_owned()),
            auth_header: AuthHeader::default(),
            extra_headers: vec![],
            api_version: None,
            key_id: None,
        })
        .await
        .unwrap();
    let settings = UserSettings {
        connection_id: Some(conn.id),
        personas: vec![Persona { id: Uuid::from_u128(1), name: "Mo".into(), ..Default::default() }],
        ..Default::default()
    };
    state.settings.set(user.id, settings).await.unwrap();
    (state, user, dir)
}

fn sse(chunks: &[&str]) -> String {
    sse_ending(chunks, "stop")
}

/// A streamed reply that ends for `reason`.
fn sse_ending(chunks: &[&str], reason: &str) -> String {
    let mut body = String::new();
    for (i, chunk) in chunks.iter().enumerate() {
        let finish = if i + 1 == chunks.len() { format!("\"{reason}\"") } else { "null".to_owned() };
        let content = serde_json::to_string(chunk).unwrap();
        let _ = write!(
            body,
            "data: {{\"choices\":[{{\"delta\":{{\"content\":{content}}},\"finish_reason\":{finish}}}]}}\n\n"
        );
    }
    body.push_str("data: [DONE]\n\n");
    body
}

#[tokio::test]
async fn two_watchers_see_the_same_live_chat() {
    let mock = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(
            // The model starts with the character's name, which is removed.
            ResponseTemplate::new(200)
                .set_body_raw(sse(&["Ak", "i: Hello, ", "{{user}}!"]), "text/event-stream"),
        )
        .mount(&mock)
        .await;
    let (state, user, dir) = setup(&mock.uri()).await;
    let fields = CharacterFields {
        name: "Aki".into(),
        first_mes: "Hi {{user}}.".into(),
        alternate_greetings: vec!["Yo.".into()],
        ..Default::default()
    };
    let character = state.characters.create(fields).await.unwrap();
    let chat = state.chats.create(&state, &user, vec![character], None).await.unwrap();
    assert_eq!(chat.message_count, 1);
    assert_eq!(chat.preview, "Hi Mo.");

    let (mut a, mut b) = (Client::new(), Client::new());
    for c in [&a, &b] {
        let msg = ActorMsg::Subscribe { conn: c.id, user: user.clone(), since: None, outbox: c.tx.clone() };
        assert!(state.chats.send(&state, chat.id, msg).is_ok());
    }
    let mut greeting = None;
    for c in [&mut a, &mut b] {
        let ServerMsg::Subscribed { sync: ChatSync::Snapshot { chat }, generation: None, .. } =
            c.next().await
        else {
            panic!("expected a snapshot")
        };
        assert_eq!(chat.messages[0].swipes.len(), 2, "greetings become swipes");
        greeting = Some(chat.messages[0].clone());
    }
    let greeting = greeting.unwrap();

    // A sends a message; both see the user message, the stream and the reply.
    let a_outbox = a.tx.clone();
    let command = |request_id, command| ActorMsg::Command {
        user: user.clone(),
        request_id,
        command,
        outbox: a_outbox.clone(),
    };
    state
        .chats
        .send(
            &state,
            chat.id,
            command(1, ChatCommand::Send { text: "Hey".into(), as_character: None, reply_as: None }),
        )
        .ok()
        .unwrap();
    for c in [&mut a, &mut b] {
        let user_event =
            c.until(|m| if let ServerMsg::Events { events, .. } = m { Some(events) } else { None }).await;
        assert_eq!(user_event[0].seq, 2);
        let mut streamed = String::new();
        let outcome = c
            .until(|m| match m {
                ServerMsg::GenerationDelta { text, .. } => {
                    streamed.push_str(&text);
                    None
                }
                ServerMsg::Events { events, .. } => {
                    let ChatOp::MessageAdded { message } = &events[0].op else {
                        panic!("expected a message")
                    };
                    assert_eq!(message.text(), "Hello, {{user}}!", "model output is stored verbatim");
                    None
                }
                ServerMsg::GenerationEnded { outcome, .. } => Some(outcome),
                ServerMsg::CommandResult { error, .. } => {
                    assert_eq!(error, None);
                    None
                }
                _ => None,
            })
            .await;
        assert_eq!(outcome, GenerationOutcome::Done);
        assert_eq!(streamed, "Hello, {{user}}!");
    }

    // Writing it used the connection, the preset and the persona.
    let last = state.usage.get(user.id).await;
    let connection = state.settings.get(user.id).await.connection_id.unwrap();
    assert!(last.connections.contains_key(&connection));
    assert!(last.personas.contains_key(&Uuid::from_u128(1)));
    assert_eq!(last.presets.len(), 1);

    // The prompt had the greeting and the user's message, macros rendered.
    let request = &mock.received_requests().await.unwrap()[0];
    let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
    let messages = body["messages"].as_array().unwrap();
    let last_two: Vec<_> =
        messages[messages.len() - 2..].iter().map(|m| m["content"].as_str().unwrap()).collect();
    assert_eq!(last_two, ["Hi Mo.", "Hey"]);

    // An edit based on an old revision is refused; showing another swipe
    // changes no text, so it doesn't make one old.
    let edit = |rev| ChatCommand::Edit {
        message_id: greeting.id,
        swipe: 0,
        text: "x".into(),
        expected_rev: rev,
        author: None,
    };
    state
        .chats
        .send(&state, chat.id, command(2, ChatCommand::SelectSwipe { message_id: greeting.id, swipe: 1 }))
        .ok();
    let result = |id| {
        move |m: ServerMsg| match m {
            ServerMsg::CommandResult { request_id, error } if request_id == id => Some(error),
            _ => None,
        }
    };
    state.chats.send(&state, chat.id, command(3, edit(greeting.rev))).ok();
    assert_eq!(a.until(result(3)).await, None);
    state.chats.send(&state, chat.id, command(4, edit(greeting.rev))).ok();
    assert!(a.until(result(4)).await.unwrap().contains("changed elsewhere"));

    // A client that saw up to seq 2 gets exactly the events after it.
    let mut c = Client::new();
    let msg = ActorMsg::Subscribe { conn: c.id, user: user.clone(), since: Some(2), outbox: c.tx.clone() };
    state.chats.send(&state, chat.id, msg).ok();
    let ServerMsg::Subscribed { sync: ChatSync::Events { events }, .. } = c.next().await else {
        panic!("expected events")
    };
    assert_eq!(events.iter().map(|e| e.seq).collect::<Vec<_>>(), [3, 4, 5]);

    // Someone else can't open it.
    let stranger = UserInfo { id: Uuid::new_v4(), username: "x".into(), is_admin: false };
    let mut d = Client::new();
    let msg = ActorMsg::Subscribe { conn: d.id, user: stranger, since: None, outbox: d.tx.clone() };
    state.chats.send(&state, chat.id, msg).ok();
    assert!(matches!(d.next().await, ServerMsg::ChatClosed { deleted: false, .. }));

    // The log on disk matches, after a restart.
    let reloaded = ChatHub::load(dir.join("chats")).unwrap();
    assert_eq!(reloaded.summary(chat.id).unwrap().message_count, 3);
    let (on_disk, _) = super::log::read(&reloaded.log_path(chat.id)).unwrap();
    assert_eq!(on_disk.seq, 5);
    assert_eq!(on_disk.messages[0].active, 1);

    // Deleting tells watchers.
    state.chats.delete(&user, chat.id).await.unwrap();
    assert!(matches!(
        b.until(|m| matches!(m, ServerMsg::ChatClosed { .. }).then_some(m)).await,
        ServerMsg::ChatClosed { deleted: true, .. }
    ));
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn one_generation_at_a_time_and_abort_without_text_commits_nothing() {
    let mock = MockServer::start().await;
    // A slow stream, so it can be aborted part way.
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(sse(&["partial"]), "text/event-stream")
                .set_delay(Duration::from_secs(30)),
        )
        .mount(&mock)
        .await;
    let (state, user, dir) = setup(&mock.uri()).await;
    let character =
        state.characters.create(CharacterFields { name: "A".into(), ..Default::default() }).await.unwrap();
    let chat = state.chats.create(&state, &user, vec![character], None).await.unwrap();
    assert_eq!(chat.message_count, 0, "no greeting, no message");

    let mut a = Client::new();
    let sub = ActorMsg::Subscribe { conn: a.id, user: user.clone(), since: None, outbox: a.tx.clone() };
    state.chats.send(&state, chat.id, sub).ok();
    let a_outbox = a.tx.clone();
    let command = |request_id, command| ActorMsg::Command {
        user: user.clone(),
        request_id,
        command,
        outbox: a_outbox.clone(),
    };
    state.chats.send(&state, chat.id, command(1, ChatCommand::Generate { reply_as: None })).ok();
    a.until(|m| matches!(m, ServerMsg::GenerationStarted { .. }).then_some(())).await;
    // A second generation is refused while one runs.
    state.chats.send(&state, chat.id, command(2, ChatCommand::Generate { reply_as: None })).ok();
    let error = a.until(|m| match m {
        ServerMsg::CommandResult { request_id: 2, error } => Some(error),
        _ => None,
    });
    assert!(error.await.unwrap().contains("already"));
    // Nothing was streamed yet, so aborting commits nothing.
    state.chats.send(&state, chat.id, command(3, ChatCommand::Abort { shown: None })).ok();
    let outcome = a.until(|m| match m {
        ServerMsg::GenerationEnded { outcome, .. } => Some(outcome),
        ServerMsg::Events { .. } => panic!("nothing should be committed"),
        _ => None,
    });
    assert_eq!(outcome.await, GenerationOutcome::Aborted);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn posting_as_the_character() {
    let mock = MockServer::start().await;
    let (state, user, dir) = setup(&mock.uri()).await;
    let fields = CharacterFields { name: "Aki".into(), ..Default::default() };
    let character = state.characters.create(fields).await.unwrap();
    let chat = state.chats.create(&state, &user, vec![character], None).await.unwrap();
    let mut c = Client::new();
    let outbox = c.tx.clone();
    let post = |request_id, as_character| ActorMsg::Command {
        user: user.clone(),
        request_id,
        command: ChatCommand::Post { text: format!("Line {request_id}"), as_character },
        outbox: outbox.clone(),
    };
    for (id, as_character) in [(1, Some(character)), (2, None)] {
        state.chats.send(&state, chat.id, post(id, as_character)).ok().unwrap();
        let error = c
            .until(|m| match m {
                ServerMsg::CommandResult { request_id, error } if request_id == id => Some(error),
                _ => None,
            })
            .await;
        assert_eq!(error, None);
    }
    let messages = state.chats.snapshot(&state, chat.id).await.unwrap().messages;
    let authors: Vec<_> = messages.iter().map(|m| (m.text().to_owned(), m.author.is_character())).collect();
    assert_eq!(authors, [("Line 1".into(), true), ("Line 2".into(), false)]);
    assert_eq!(messages[0].author.name(), "Aki");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn an_authors_note_is_kept_and_branched() {
    let mock = MockServer::start().await;
    let (state, user, dir) = setup(&mock.uri()).await;
    let fields = CharacterFields { name: "Aki".into(), ..Default::default() };
    let aki = state.characters.create(fields).await.unwrap();
    let chat = state.chats.create(&state, &user, vec![aki], None).await.unwrap();
    let mut c = Client::new();
    let note = AuthorsNote { text: "It rains.".into(), depth: 5000, ..AuthorsNote::default() };
    let commands = [
        ChatCommand::SetAuthorsNote { note: note.clone() },
        ChatCommand::Post { text: "Hi.".into(), as_character: None },
    ];
    for (id, command) in (1..).zip(commands) {
        let msg = ActorMsg::Command { user: user.clone(), request_id: id, command, outbox: c.tx.clone() };
        state.chats.send(&state, chat.id, msg).ok().unwrap();
        let error = c
            .until(|m| match m {
                ServerMsg::CommandResult { request_id, error } if request_id == id => Some(error),
                _ => None,
            })
            .await;
        assert_eq!(error, None);
    }
    let kept = AuthorsNote { depth: AuthorsNote::MAX_DEPTH, ..note };
    let snapshot = state.chats.snapshot(&state, chat.id).await.unwrap();
    assert_eq!(snapshot.header.authors_note, kept);
    let branch = state.chats.branch(&state, &user, chat.id, snapshot.messages[0].id).await.unwrap();
    // As written to disk, header and all.
    let branch = state.chats.snapshot(&state, branch.id).await.unwrap();
    assert_eq!(branch.header.authors_note, kept);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_chat_can_show_its_own_picture_of_a_character() {
    let mock = MockServer::start().await;
    let (state, user, dir) = setup(&mock.uri()).await;
    let fields = CharacterFields { name: "Aki".into(), ..Default::default() };
    let aki = state.characters.create(fields).await.unwrap();
    let chat = state.chats.create(&state, &user, vec![aki], None).await.unwrap();
    let mut c = Client::new();
    let outbox = c.tx.clone();
    let mut run = async |request_id: u64, command: ChatCommand| {
        let msg = ActorMsg::Command { user: user.clone(), request_id, command, outbox: outbox.clone() };
        state.chats.send(&state, chat.id, msg).ok().unwrap();
        c.until(|m| match m {
            ServerMsg::CommandResult { request_id: r, error } if r == request_id => Some(error),
            _ => None,
        })
        .await
    };
    let with = |avatar: Option<&str>| ChatCommand::SetCast {
        cast: vec![CastMember { avatar: avatar.map(str::to_owned), ..CastMember::new(aki) }],
    };
    let files = state.chats.files_dir(chat.id);
    // Only a picture among the chat's files.
    let notes = crate::chats::files::store(&files, b"notes".to_vec(), "notes.txt").await.unwrap();
    assert!(run(1, with(Some(&notes.id))).await.is_some(), "not a picture");
    assert!(run(2, with(Some(&"0".repeat(64)))).await.is_some(), "not a file of the chat's");
    let png =
        crate::chats::files::store(&files, shima_core::card::png::blank_png(), "fox.png").await.unwrap();
    assert_eq!(run(3, with(Some(&png.id))).await, None);
    let summary = state.chats.summary(chat.id).unwrap();
    assert_eq!(summary.cast[0].picture.as_deref(), Some(png.id.as_str()), "the chat list shows it");
    // A branch keeps it, with its file.
    assert_eq!(run(5, ChatCommand::Post { text: "Hi.".into(), as_character: None }).await, None);
    let first = state.chats.snapshot(&state, chat.id).await.unwrap().messages[0].id;
    let branch = state.chats.branch(&state, &user, chat.id, first).await.unwrap();
    assert_eq!(branch.cast[0].picture.as_deref(), Some(png.id.as_str()));
    assert!(state.chats.files_dir(branch.id).join(&png.id).exists());
    // Cleared: its file goes.
    assert_eq!(run(4, with(None)).await, None);
    assert_eq!(state.chats.summary(chat.id).unwrap().cast[0].picture, None);
    assert!(!files.join(&png.id).exists(), "the file nothing has any more is deleted");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn files_are_attached_checked_branched_and_deleted_with_the_chat() {
    let mock = MockServer::start().await;
    let (state, user, dir) = setup(&mock.uri()).await;
    let fields = CharacterFields { name: "Aki".into(), ..Default::default() };
    let character = state.characters.create(fields).await.unwrap();
    let chat = state.chats.create(&state, &user, vec![character], None).await.unwrap();
    let mut c = Client::new();
    let outbox = c.tx.clone();
    let mut run = async |request_id: u64, command: ChatCommand| {
        let msg = ActorMsg::Command { user: user.clone(), request_id, command, outbox: outbox.clone() };
        state.chats.send(&state, chat.id, msg).ok().unwrap();
        c.until(|m| match m {
            ServerMsg::CommandResult { request_id: r, error } if r == request_id => Some(error),
            _ => None,
        })
        .await
    };
    assert_eq!(run(1, ChatCommand::Post { text: "Look.".into(), as_character: None }).await, None);
    let message_id = state.chats.snapshot(&state, chat.id).await.unwrap().messages[0].id;
    let files = state.chats.files_dir(chat.id);
    let png = crate::chats::files::store(&files, shima_core::card::png::blank_png(), "C:\\pics\\cat.png")
        .await
        .unwrap();
    assert_eq!(png.dimensions, Some((1, 1)));
    // The kind is the server's to say, whatever the client claims.
    let claimed = Attachment { kind: AttachmentKind::File, name: "cat.png".into(), ..png.clone() };
    let attach = |swipe, attachments| ChatCommand::Attach { message_id, swipe, attachments };
    assert_eq!(run(2, attach(0, vec![claimed])).await, None);
    let never = Attachment { id: "0".repeat(64), ..png.clone() };
    let error = run(3, attach(0, vec![never])).await;
    assert!(error.is_some_and(|e| e.contains("wasn't uploaded")));
    assert!(run(4, attach(1, vec![png.clone()])).await.is_some(), "no such swipe");
    let snapshot = state.chats.snapshot(&state, chat.id).await.unwrap();
    assert_eq!(snapshot.messages[0].swipes[0].attachments, std::slice::from_ref(&png));

    let branch = state.chats.branch(&state, &user, chat.id, message_id).await.unwrap();
    assert!(state.chats.files_dir(branch.id).join(&png.id).exists(), "a branch has its own copy");
    // On a second swipe too: taking it off one keeps the file for the other.
    assert_eq!(run(5, ChatCommand::AddSwipe { message_id }).await, None);
    assert_eq!(run(6, attach(1, vec![png.clone()])).await, None);
    let detach = |swipe| ChatCommand::Detach { message_id, swipe, attachment_id: png.id.clone() };
    assert_eq!(run(7, detach(0)).await, None);
    assert!(files.join(&png.id).exists());
    // Deleting the last swipe that has it deletes the file.
    assert_eq!(run(8, ChatCommand::DeleteSwipe { message_id, swipe: 1 }).await, None);
    assert!(!files.join(&png.id).exists());
    let message = &state.chats.snapshot(&state, chat.id).await.unwrap().messages[0];
    assert!(message.swipes.iter().all(|s| s.attachments.is_empty()));
    let branched = state.chats.snapshot(&state, branch.id).await.unwrap();
    assert_eq!(branched.messages[0].swipes[0].attachments, std::slice::from_ref(&png));
    assert!(state.chats.files_dir(branch.id).join(&png.id).exists(), "the branch's copy stays");
    // Taking it off its only swipe deletes it too.
    let notes = crate::chats::files::store(&files, b"notes".to_vec(), "b.txt").await.unwrap();
    assert_eq!(run(9, attach(0, vec![notes.clone()])).await, None);
    let detach = ChatCommand::Detach { message_id, swipe: 0, attachment_id: notes.id.clone() };
    assert_eq!(run(10, detach).await, None);
    assert!(!files.join(&notes.id).exists());
    state.chats.delete(&user, chat.id).await.unwrap();
    assert!(!files.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn regex_scripts_rewrite_prompts_and_messages() {
    use shima_protocol::regexes::{Affects, RegexMode, RegexScript, RegexUse};
    let mock = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(sse(&["The cat sat."]), "text/event-stream"))
        .mount(&mock)
        .await;
    let (state, user, dir) = setup(&mock.uri()).await;
    let script = |name: &str, pattern: &str, replacement: &str, affects, mode| RegexScript {
        pattern: pattern.into(),
        replacement: replacement.into(),
        affects,
        mode,
        ..RegexScript::new(name)
    };
    let regexes = &state.regexes;
    let dog = regexes
        .create(script("dog", "cat", "dog", Affects::Character, RegexMode::overwrite(false)))
        .await
        .unwrap();
    let hide = RegexMode::ephemeral(false, true);
    let secret = regexes.create(script("secret", "secret", "[hidden]", Affects::User, hide)).await.unwrap();
    let shown = RegexMode::ephemeral(true, false);
    let loud = regexes.create(script("loud", "sat", "SAT", Affects::Both, shown)).await.unwrap();
    let spelling = regexes
        .create(script("spelling", "teh", "the", Affects::User, RegexMode::overwrite(true)))
        .await
        .unwrap();
    let off =
        regexes.create(script("off", "The", "XX", Affects::Both, RegexMode::overwrite(true))).await.unwrap();

    let on = |id| RegexUse { id, enabled: true };
    let mut settings = state.settings.get(user.id).await;
    settings.regexes = vec![on(secret.id), on(loud.id), RegexUse { id: off.id, enabled: false }];
    state.settings.set(user.id, settings).await.unwrap();
    let mut preset = (*state.presets.resolve(None).await).clone();
    preset.regexes = vec![on(dog.id)];
    state.presets.update(preset.id, preset).await.unwrap();
    let fields = CharacterFields { name: "Aki".into(), ..Default::default() };
    let character = state.characters.create(fields).await.unwrap();
    state.characters.set_regexes(character, vec![on(spelling.id)]).await.unwrap();
    let chat = state.chats.create(&state, &user, vec![character], None).await.unwrap();

    let mut c = Client::new();
    let subscribe = ActorMsg::Subscribe { conn: c.id, user: user.clone(), since: None, outbox: c.tx.clone() };
    state.chats.send(&state, chat.id, subscribe).ok().unwrap();
    let outbox = c.tx.clone();
    let command = |request_id, command| ActorMsg::Command {
        user: user.clone(),
        request_id,
        command,
        outbox: outbox.clone(),
    };
    let send = ChatCommand::Send { text: "teh secret".into(), as_character: None, reply_as: None };
    state.chats.send(&state, chat.id, command(1, send)).ok().unwrap();
    let outcome =
        c.until(|m| if let ServerMsg::GenerationEnded { outcome, .. } = m { Some(outcome) } else { None });
    assert_eq!(outcome.await, GenerationOutcome::Done);

    let messages = state.chats.snapshot(&state, chat.id).await.unwrap().messages;
    let texts: Vec<_> = messages.iter().map(|m| m.text().to_owned()).collect();
    // Rewritten as added; what's only shown or sent stays as written.
    assert_eq!(texts, ["the secret", "The dog sat."]);
    let request = &mock.received_requests().await.unwrap()[0];
    let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
    assert_eq!(body["messages"].as_array().unwrap().last().unwrap()["content"], "the [hidden]");

    // Edits of the user's messages are rewritten too.
    let (id, rev) = (messages[0].id, messages[0].rev);
    let edit = ChatCommand::Edit {
        message_id: id,
        swipe: 0,
        text: "teh end".into(),
        expected_rev: rev,
        author: None,
    };
    state.chats.send(&state, chat.id, command(2, edit)).ok().unwrap();
    let error = c.until(|m| match m {
        ServerMsg::CommandResult { request_id: 2, error } => Some(error),
        _ => None,
    });
    assert_eq!(error.await, None);
    let messages = state.chats.snapshot(&state, chat.id).await.unwrap().messages;
    assert_eq!(messages[0].text(), "the end");
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_cast_replies_in_turn_each_as_itself() {
    let mock = MockServer::start().await;
    // Every reply goes on to write the next line for someone else.
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200).set_body_raw(sse(&["Sure.", "\nRen: Me too"]), "text/event-stream"),
        )
        .mount(&mock)
        .await;
    let (state, user, dir) = setup(&mock.uri()).await;
    let new = |name: &str| CharacterFields {
        name: name.into(),
        first_mes: format!("{name} waves."),
        ..Default::default()
    };
    let aki = state.characters.create(new("Aki")).await.unwrap();
    let ren = state.characters.create(new("Ren")).await.unwrap();
    let chat = state.chats.create(&state, &user, vec![aki, ren], None).await.unwrap();
    assert!(chat.title.ends_with(" UTC"), "named for when ({})", chat.title);
    assert_eq!(chat.preview, "Aki waves.", "the lead greets");

    let mut c = Client::new();
    let subscribe = ActorMsg::Subscribe { conn: c.id, user: user.clone(), since: None, outbox: c.tx.clone() };
    state.chats.send(&state, chat.id, subscribe).ok().unwrap();
    let outbox = c.tx.clone();
    let command = |request_id, command| ActorMsg::Command {
        user: user.clone(),
        request_id,
        command,
        outbox: outbox.clone(),
    };
    let ended = async |c: &mut Client| {
        c.until(|m| if let ServerMsg::GenerationEnded { outcome, .. } = m { Some(outcome) } else { None })
            .await
    };
    let mut to_user = state.to_user.subscribe();
    let send = ChatCommand::Send { text: "Hi all".into(), as_character: None, reply_as: None };
    state.chats.send(&state, chat.id, command(1, send)).ok().unwrap();
    assert_eq!(ended(&mut c).await, GenerationOutcome::Done);
    assert_eq!(ended(&mut c).await, GenerationOutcome::Done);

    let messages = state.chats.snapshot(&state, chat.id).await.unwrap().messages;
    // The owner's tabs hear once that the round of replies is done: after
    // the last.
    let (to, msg) = tokio::time::timeout(Duration::from_secs(5), to_user.recv()).await.unwrap().unwrap();
    assert_eq!(to, user.id);
    assert_eq!(
        msg,
        ServerMsg::RepliesEnded { chat_id: chat.id, id: messages[3].id, outcome: GenerationOutcome::Done }
    );
    assert!(to_user.try_recv().is_err(), "only once");
    let by = |m: &shima_protocol::chat::Message| match &m.author {
        Author::Character { character_id, name } => (*character_id, name.clone(), m.text().to_owned()),
        other => (None, other.name().to_owned(), m.text().to_owned()),
    };
    let got: Vec<_> = messages.iter().map(by).collect();
    assert_eq!(
        got,
        [
            (Some(aki), "Aki".into(), "Aki waves.".into()),
            (None, "Mo".into(), "Hi all".into()),
            // Cut where Ren's line starts.
            (Some(aki), "Aki".into(), "Sure.".into()),
            // Ren's own name isn't a stop for Ren.
            (Some(ren), "Ren".into(), "Sure.\nRen: Me too".into()),
        ]
    );
    let stop = messages[2].current().gen_info.as_ref().and_then(|g| g.finish_reason.clone());
    assert_eq!(stop.as_deref(), Some("stop_sequence"));

    // Each reply's prompt is the speaker's, with the nudge last.
    let requests = mock.received_requests().await.unwrap();
    let request = |i: usize| -> Vec<String> {
        let body: serde_json::Value = serde_json::from_slice(&requests[i].body).unwrap();
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["content"].as_str().unwrap().to_owned())
            .collect()
    };
    let (first, second) = (request(0), request(1));
    assert_eq!(first.last().unwrap(), "[Write the next reply only as Aki.]");
    assert!(first.contains(&"Aki waves.".to_owned()) && first.contains(&"Hi all".to_owned()), "{first:?}");
    assert_eq!(second.last().unwrap(), "[Write the next reply only as Ren.]");
    assert!(second.contains(&"Sure.".to_owned()), "{second:?}");

    // One character on demand; another swipe keeps its writer.
    state
        .chats
        .send(&state, chat.id, command(2, ChatCommand::Generate { reply_as: Some(aki) }))
        .ok()
        .unwrap();
    assert_eq!(ended(&mut c).await, GenerationOutcome::Done);
    state.chats.send(&state, chat.id, command(3, ChatCommand::Regenerate)).ok().unwrap();
    assert_eq!(ended(&mut c).await, GenerationOutcome::Done);
    let messages = state.chats.snapshot(&state, chat.id).await.unwrap().messages;
    assert_eq!(messages.len(), 5, "one more reply");
    let last = messages.last().unwrap();
    assert_eq!((by(last).0, last.swipes.len()), (Some(aki), 2));
    let requests = mock.received_requests().await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&requests[3].body).unwrap();
    assert_eq!(
        body["messages"].as_array().unwrap().last().unwrap()["content"],
        "[Write the next reply only as Aki.]"
    );
    let not_in_cast = ChatCommand::Generate { reply_as: Some(Uuid::from_u128(9)) };
    state.chats.send(&state, chat.id, command(4, not_in_cast)).ok().unwrap();
    let error = c.until(|m| match m {
        ServerMsg::CommandResult { request_id: 4, error } => Some(error),
        _ => None,
    });
    assert!(error.await.is_some_and(|e| e.contains("isn't in this chat")));

    // An edit can make a message theirs together, with its text, at once.
    let greeting = state.chats.snapshot(&state, chat.id).await.unwrap().messages[0].clone();
    let together = ChatCommand::Edit {
        message_id: greeting.id,
        swipe: 0,
        text: "We wave.".into(),
        expected_rev: greeting.rev,
        author: Some(AuthorChoice::Cast { character_ids: vec![aki, ren] }),
    };
    state.chats.send(&state, chat.id, command(40, together)).ok().unwrap();
    let error = c.until(|m| match m {
        ServerMsg::CommandResult { request_id: 40, error } => Some(error),
        _ => None,
    });
    assert_eq!(error.await, None);
    let edited = state.chats.snapshot(&state, chat.id).await.unwrap().messages[0].clone();
    assert_eq!((edited.author.name(), edited.text()), ("Aki and Ren", "We wave."));
    assert!(matches!(&edited.author, Author::Cast { members, .. } if members.len() == 2));

    // All muted: a message gets no reply until one is asked for.
    let muted = |id| CastMember { muted: true, ..CastMember::new(id) };
    let set = ChatCommand::SetCast { cast: vec![muted(aki), muted(ren)] };
    state.chats.send(&state, chat.id, command(5, set)).ok().unwrap();
    let send = ChatCommand::Send { text: "Anyone?".into(), as_character: None, reply_as: None };
    state.chats.send(&state, chat.id, command(6, send)).ok().unwrap();
    let error = c.until(|m| match m {
        ServerMsg::GenerationStarted { .. } => panic!("nobody should reply"),
        ServerMsg::CommandResult { request_id: 6, error } => Some(error),
        _ => None,
    });
    assert_eq!(error.await, None);
    state.chats.send(&state, chat.id, command(7, ChatCommand::Generate { reply_as: None })).ok().unwrap();
    let error = c.until(|m| match m {
        ServerMsg::CommandResult { request_id: 7, error } => Some(error),
        _ => None,
    });
    assert!(error.await.is_some_and(|e| e.contains("muted")));
    state
        .chats
        .send(&state, chat.id, command(8, ChatCommand::Generate { reply_as: Some(ren) }))
        .ok()
        .unwrap();
    assert_eq!(ended(&mut c).await, GenerationOutcome::Done);
    let chat_now = state.chats.snapshot(&state, chat.id).await.unwrap();
    let last = chat_now.messages.last().unwrap();
    assert_eq!((chat_now.messages.len(), by(last).0), (7, Some(ren)));
    let empty = ChatCommand::SetCast { cast: Vec::new() };
    state.chats.send(&state, chat.id, command(9, empty)).ok().unwrap();
    let error = c.until(|m| match m {
        ServerMsg::CommandResult { request_id: 9, error } => Some(error),
        _ => None,
    });
    assert!(error.await.is_some());
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn a_cast_can_reply_all_in_one() {
    let mock = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(sse(&["Aki: Sure.", "\nRen: Me too", "\nMo: And me"]), "text/event-stream"),
        )
        .mount(&mock)
        .await;
    let (state, user, dir) = setup(&mock.uri()).await;
    let new = |name: &str| CharacterFields {
        name: name.into(),
        description: format!("{name} is here."),
        first_mes: format!("{name} waves."),
        ..Default::default()
    };
    let aki = state.characters.create(new("Aki")).await.unwrap();
    let ren = state.characters.create(new("Ren")).await.unwrap();
    let chat = state.chats.create(&state, &user, vec![aki, ren], None).await.unwrap();

    let mut c = Client::new();
    let subscribe = ActorMsg::Subscribe { conn: c.id, user: user.clone(), since: None, outbox: c.tx.clone() };
    state.chats.send(&state, chat.id, subscribe).ok().unwrap();
    let command = |request_id, command| ActorMsg::Command {
        user: user.clone(),
        request_id,
        command,
        outbox: c.tx.clone(),
    };
    let mode = ChatCommand::SetReplyMode { mode: ReplyMode::AllInOne };
    state.chats.send(&state, chat.id, command(1, mode)).ok().unwrap();
    let send = ChatCommand::Send { text: "Hi all".into(), as_character: None, reply_as: None };
    state.chats.send(&state, chat.id, command(2, send)).ok().unwrap();
    let outcome =
        c.until(|m| if let ServerMsg::GenerationEnded { outcome, .. } = m { Some(outcome) } else { None });
    assert_eq!(outcome.await, GenerationOutcome::Done);

    // One reply, by both, cut only where you'd speak.
    let chat_now = state.chats.snapshot(&state, chat.id).await.unwrap();
    assert_eq!(chat_now.header.replies, ReplyMode::AllInOne);
    assert_eq!(chat_now.messages.len(), 3);
    let last = chat_now.messages.last().unwrap();
    assert_eq!(last.text(), "Aki: Sure.\nRen: Me too");
    let Author::Cast { members, name } = &last.author else { panic!("{:?}", last.author) };
    assert_eq!(name, "Aki and Ren");
    assert_eq!(members.iter().map(|m| m.character_id).collect::<Vec<_>>(), [aki, ren]);

    // Both cards, and the nudge for both.
    let requests = mock.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let body: serde_json::Value = serde_json::from_slice(&requests[0].body).unwrap();
    let texts: Vec<&str> =
        body["messages"].as_array().unwrap().iter().map(|m| m["content"].as_str().unwrap()).collect();
    let all = texts.join("\n");
    assert!(all.contains("Aki is here.") && all.contains("Ren is here."), "{texts:?}");
    assert_eq!(*texts.last().unwrap(), "[Write the next reply only as Aki and Ren.]");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_time_reads_as_a_date() {
    assert_eq!(super::time_title(0), "1970/01/01 00:00:00");
    assert_eq!(super::time_title(1_709_229_909_000), "2024/02/29 18:05:09");
}

/// A chat with Aki and twelve messages of about 110 tokens, with a preset
/// that has room for about seven, summaries of up to 300 tokens of them
/// at most 60 tokens long, and `room` for summaries, watched by a client.
struct LongChat {
    state: AppState,
    user: UserInfo,
    dir: std::path::PathBuf,
    chat: shima_protocol::chat::ChatId,
    c: Client,
    next: u64,
}

impl LongChat {
    async fn new(mock: &MockServer, room: u32) -> Self {
        let (state, user, dir) = setup(&mock.uri()).await;
        let mut preset = (*state.presets.resolve(None).await).clone();
        preset.sampling.context_tokens = 1000;
        preset.sampling.max_tokens = 100;
        preset.summaries.max_content = 300;
        preset.summaries.max_length = 60;
        preset.summaries.max_total = room;
        state.presets.update(preset.id, preset).await.unwrap();
        let fields =
            CharacterFields { name: "Aki".into(), description: "Aki is here.".into(), ..Default::default() };
        let aki = state.characters.create(fields).await.unwrap();
        let chat = state.chats.create(&state, &user, vec![aki], None).await.unwrap().id;
        let c = Client::new();
        let subscribe =
            ActorMsg::Subscribe { conn: c.id, user: user.clone(), since: None, outbox: c.tx.clone() };
        state.chats.send(&state, chat, subscribe).ok().unwrap();
        let mut long = Self { state, user, dir, chat, c, next: 1 };
        for i in 0..12 {
            let text = format!("Message {i}: {}", "word ".repeat(70).trim());
            long.run(ChatCommand::Post { text, as_character: None }).await;
        }
        long
    }

    /// Send a command; answers its result.
    fn send(&mut self, command: ChatCommand) -> u64 {
        let request_id = self.next;
        self.next += 1;
        let msg =
            ActorMsg::Command { user: self.user.clone(), request_id, command, outbox: self.c.tx.clone() };
        self.state.chats.send(&self.state, self.chat, msg).ok().unwrap();
        request_id
    }

    async fn run(&mut self, command: ChatCommand) {
        let id = self.send(command);
        let error = self
            .c
            .until(|m| match m {
                ServerMsg::CommandResult { request_id, error } if request_id == id => Some(error),
                _ => None,
            })
            .await;
        assert_eq!(error, None);
    }

    /// Send a command that fails; answers why.
    async fn run_fails(&mut self, command: ChatCommand) -> String {
        let id = self.send(command);
        self.c
            .until(|m| match m {
                ServerMsg::CommandResult { request_id, error } if request_id == id => Some(error),
                _ => None,
            })
            .await
            .expect("an error")
    }

    async fn summary_ended(&mut self) -> Option<String> {
        self.c.until(|m| if let ServerMsg::SummaryEnded { error, .. } = m { Some(error) } else { None }).await
    }

    async fn reply_ended(&mut self) -> GenerationOutcome {
        self.c
            .until(|m| if let ServerMsg::GenerationEnded { outcome, .. } = m { Some(outcome) } else { None })
            .await
    }

    /// The next reply's prompt, as the chat's preview has it.
    async fn preview(&self) -> shima_protocol::presets::AssembledPrompt {
        let (reply, rx) = tokio::sync::oneshot::channel();
        let msg = ActorMsg::Preview { user: self.user.clone(), preset: None, reply };
        self.state.chats.send(&self.state, self.chat, msg).ok().unwrap();
        rx.await.unwrap().unwrap()
    }

    async fn snapshot(&self) -> shima_protocol::chat::Chat {
        self.state.chats.snapshot(&self.state, self.chat).await.unwrap()
    }
}

const SUMMARY_ASK: &str = "Summarize this part of a story";

async fn mock_summaries(mock: &MockServer, summary: ResponseTemplate) {
    Mock::given(method("POST"))
        .and(wiremock::matchers::body_string_contains(SUMMARY_ASK))
        .respond_with(summary)
        .with_priority(1)
        .mount(mock)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(sse(&["Sure."]), "text/event-stream"))
        .mount(mock)
        .await;
}

fn summary_reply(text: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(sse(&[text]), "text/event-stream")
}

/// The texts of the requests' messages, summaries' and replies' apart.
async fn requests(mock: &MockServer) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
    let all: Vec<Vec<String>> = mock
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| {
            let body: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
            body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["content"].as_str().unwrap().to_owned())
                .collect()
        })
        .collect();
    all.into_iter().partition(|texts| texts[0].starts_with(SUMMARY_ASK))
}

#[tokio::test]
async fn a_reply_summarizes_what_it_left_out() {
    let mock = MockServer::start().await;
    mock_summaries(&mock, summary_reply("They talked.")).await;
    let mut t = LongChat::new(&mock, 200).await;
    let before = t.preview().await;
    assert!(before.uncovered_dropped > 0);
    t.send(ChatCommand::Send { text: "Go on.".into(), as_character: None, reply_as: None });
    assert_eq!(t.reply_ended().await, GenerationOutcome::Done);
    assert_eq!(t.summary_ended().await, None);

    let chat = t.snapshot().await;
    assert_eq!(chat.header.summaries.len(), 1);
    let s = &chat.header.summaries[0];
    assert_eq!(s.text(), "They talked.");
    assert_eq!(s.current().gen_info.as_ref().unwrap().model, "m");
    assert!(!s.cut_off());
    let range = chat.summary_range(s).unwrap();
    // The chat had outgrown the prompt before (as if imported): from the
    // newest message left out on, not the backlog, and short of the reply.
    assert!(range.start > 0 && range.end < chat.messages.len() - 1, "{range:?}");

    // The summarizer got the instructions and exactly those messages, and
    // no more room to write than the longest summary.
    let (summaries, _) = requests(&mock).await;
    assert_eq!(summaries.len(), 1);
    let [ask, transcript] = &summaries[0][..] else { panic!("{:?}", summaries[0]) };
    assert!(ask.starts_with(SUMMARY_ASK), "{ask}");
    let expected: Vec<String> = chat.messages[range].iter().map(|m| format!("Mo: {}", m.text())).collect();
    assert_eq!(*transcript, expected.join("\n\n"));
    assert!(!transcript.contains("Aki is here."));
    let bodies = mock.received_requests().await.unwrap();
    let asked = bodies.iter().find(|r| String::from_utf8_lossy(&r.body).contains(SUMMARY_ASK)).unwrap();
    let body: serde_json::Value = serde_json::from_slice(&asked.body).unwrap();
    assert_eq!(body["max_tokens"], 60);

    // The next reply has it, and the backlog is left for fixing.
    let after = t.preview().await;
    assert_eq!(after.summaries_sent, [s.id]);
    assert!(after.uncovered_dropped > 0 && after.summary_fix.is_some());
    t.send(ChatCommand::Send { text: "And?".into(), as_character: None, reply_as: None });
    assert_eq!(t.reply_ended().await, GenerationOutcome::Done);
    let (_, replies) = requests(&mock).await;
    assert!(replies[1].iter().any(|m| m == "[Story summary:\nThey talked.]"), "{:?}", replies[1]);
    std::fs::remove_dir_all(&t.dir).unwrap();
}

#[tokio::test]
async fn fixing_covers_whats_left_out_combines_and_rewrites_whats_out_of_date() {
    let mock = MockServer::start().await;
    // About 40 tokens each, with room for 100 in all: some are combined.
    let text = "They talked about the road ahead and the weather. ".repeat(3);
    let text = text.trim();
    mock_summaries(&mock, summary_reply(text)).await;
    let mut t = LongChat::new(&mock, 100).await;
    let fix = t.preview().await.summary_fix.expect("something to fix");
    assert!(fix.requests >= 3 && fix.with == "mock · m", "{fix:?}");
    t.run(ChatCommand::FixSummaries).await;
    assert_eq!(t.summary_ended().await, None);

    // Nothing's left out now, and the summaries fit their room.
    let prompt = t.preview().await;
    assert_eq!(
        (prompt.uncovered_dropped, prompt.summary_fix.is_none()),
        (0, true),
        "{:?}",
        prompt.summary_fix
    );
    let chat = t.snapshot().await;
    let spans = chat.summary_spans();
    let combined = spans.iter().find(|s| !s.summary.parts.is_empty()).expect("a combined summary");
    assert!(combined.summary.parts.len() >= 2);
    // Only what was needed: the messages the prompt sends weren't summarized.
    let summarized = spans.last().unwrap().range.1;
    assert_eq!(summarized, chat.messages.len() - prompt.history_used, "{spans:?}");
    // The combining was asked with the parts' texts.
    let (summaries, _) = requests(&mock).await;
    let done = summaries.len();
    assert_eq!(summaries.last().unwrap()[1], vec![text; combined.summary.parts.len()].join("\n\n"));
    assert!(t.run_fails(ChatCommand::FixSummaries).await.contains("need nothing"));

    // Editing a message a part covers puts it and the combined one out of
    // date: fixing rewrites just those two.
    let part = chat.summary(combined.summary.parts[0]).unwrap();
    let message = &chat.messages[chat.summary_range(part).unwrap().start];
    let combined_id = combined.summary.id;
    let (message_id, swipe, expected_rev) = (message.id, message.active, message.rev);
    t.run(ChatCommand::Edit { message_id, swipe, text: "Said again.".into(), expected_rev, author: None })
        .await;
    assert_eq!(t.preview().await.summary_fix.map(|f| f.requests), Some(2));
    t.run(ChatCommand::FixSummaries).await;
    assert_eq!(t.summary_ended().await, None);
    assert_eq!(requests(&mock).await.0.len(), done + 2);
    let chat = t.snapshot().await;
    assert_eq!(chat.summary(combined_id).unwrap().versions.len(), 2);
    let current = shima_protocol::chat::SummaryState::Current;
    assert!(chat.header.summaries.iter().all(|s| chat.summary_state(s) == current));
    std::fs::remove_dir_all(&t.dir).unwrap();
}

#[tokio::test]
async fn a_hidden_message_is_left_out_of_prompts_and_summaries() {
    let mock = MockServer::start().await;
    mock_summaries(&mock, summary_reply("They talked.")).await;
    let mut t = LongChat::new(&mock, 200).await;
    let chat = t.snapshot().await;
    let (first, last) = (chat.messages[0].id, chat.messages[11].id);
    let hide = |message_id, hidden| ChatCommand::SetHidden { message_id, hidden };
    t.run(hide(last, true)).await;
    t.run(hide(first, true)).await;
    t.run(hide(first, true)).await;
    let prompt = t.preview().await;
    let sent = |p: &shima_protocol::presets::AssembledPrompt, text: &str| {
        p.parts.iter().any(|part| part.content.contains(text))
    };
    assert!(!sent(&prompt, "Message 11:") && sent(&prompt, "Message 10:"), "{:?}", prompt.parts);
    assert_eq!(prompt.history_total, 10, "hidden messages aren't counted");

    // Summaries skip it, and showing it again puts the one over it out of
    // date.
    t.run(ChatCommand::FixSummaries).await;
    assert_eq!(t.summary_ended().await, None);
    let (summaries, _) = requests(&mock).await;
    assert!(!summaries.is_empty() && summaries.iter().all(|s| !s[1].contains("Message 0:")), "{summaries:?}");
    let chat = t.snapshot().await;
    let over = chat.header.summaries.iter().find(|s| chat.summary_range(s).is_some_and(|r| r.start == 0));
    let over = over.expect("a summary over the hidden message").id;
    t.run(hide(first, false)).await;
    let chat = t.snapshot().await;
    assert_ne!(chat.summary_state(chat.summary(over).unwrap()), shima_protocol::chat::SummaryState::Current);
    std::fs::remove_dir_all(&t.dir).unwrap();
}

#[tokio::test]
async fn a_cut_off_summary_is_marked_and_fixing_rewrites_it() {
    let mock = MockServer::start().await;
    let cut = ResponseTemplate::new(200)
        .set_body_raw(sse_ending(&["They talked and"], "length"), "text/event-stream");
    mock_summaries(&mock, cut).await;
    let mut t = LongChat::new(&mock, 200).await;
    t.send(ChatCommand::Send { text: "Go on.".into(), as_character: None, reply_as: None });
    assert_eq!(t.reply_ended().await, GenerationOutcome::Done);
    assert_eq!(t.summary_ended().await, None, "cut off isn't failed");
    let chat = t.snapshot().await;
    let s = &chat.header.summaries[0];
    assert!(s.cut_off());
    // Still sent; fixing rewrites it (and covers the backlog).
    assert_eq!(t.preview().await.summaries_sent, [s.id]);
    t.run(ChatCommand::FixSummaries).await;
    assert_eq!(t.summary_ended().await, None);
    assert_eq!(t.snapshot().await.summary(s.id).unwrap().versions.len(), 2);
    std::fs::remove_dir_all(&t.dir).unwrap();
}

#[tokio::test]
async fn a_summary_too_big_for_the_context_fails_clearly() {
    let mock = MockServer::start().await;
    mock_summaries(&mock, summary_reply("They talked.")).await;
    let mut t = LongChat::new(&mock, 200).await;
    // One message bigger than the whole context, then a few short ones.
    t.run(ChatCommand::Post { text: "word ".repeat(2000), as_character: None }).await;
    for _ in 0..3 {
        t.run(ChatCommand::Post { text: "Short.".into(), as_character: None }).await;
    }
    t.run(ChatCommand::FixSummaries).await;
    let error = t.summary_ended().await.unwrap();
    assert!(error.contains("more than the preset's context size (1000)"), "{error}");
    std::fs::remove_dir_all(&t.dir).unwrap();
}

#[tokio::test]
async fn a_failed_summary_lets_the_reply_go_and_one_that_doesnt_help_pauses() {
    let mock = MockServer::start().await;
    mock_summaries(&mock, ResponseTemplate::new(500).set_delay(Duration::from_millis(200))).await;
    let mut t = LongChat::new(&mock, 200).await;
    t.run(ChatCommand::FixSummaries).await;
    t.send(ChatCommand::Send { text: "Go on.".into(), as_character: None, reply_as: None });
    assert!(t.summary_ended().await.is_some_and(|e| e.starts_with("Writing a summary failed")));
    assert_eq!(t.reply_ended().await, GenerationOutcome::Done);
    std::fs::remove_dir_all(&t.dir).unwrap();

    // A summary too long to send doesn't make room for what's left out:
    // automatic summaries pause.
    let mock = MockServer::start().await;
    mock_summaries(&mock, summary_reply(&"long ".repeat(2000))).await;
    let mut t = LongChat::new(&mock, 200).await;
    t.send(ChatCommand::Send { text: "Go on.".into(), as_character: None, reply_as: None });
    assert_eq!(t.reply_ended().await, GenerationOutcome::Done);
    assert!(t.summary_ended().await.is_some_and(|e| e.starts_with("Automatic summaries are paused")));
    t.send(ChatCommand::Send { text: "And?".into(), as_character: None, reply_as: None });
    assert_eq!(t.reply_ended().await, GenerationOutcome::Done);
    t.snapshot().await;
    assert_eq!(requests(&mock).await.0.len(), 1);
    std::fs::remove_dir_all(&t.dir).unwrap();
}
