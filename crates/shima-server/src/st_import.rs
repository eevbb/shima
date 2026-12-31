//! Importing a SillyTavern user data folder: characters, chats, group
//! chats, personas and lorebooks (see [`shima_protocol::import`]).
//!
//! The browser sends the folder's files one at a time; they're kept in a
//! staging folder under names of their own, so nothing in a path can
//! reach outside it. Planning reads them all and decides what's new, what
//! is used from what's already here (by name), and what won't come over;
//! running does what the plan says, in the background.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Context;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router, body::Bytes};
use serde_json::Value;
use shima_core::card::{self, CharacterCard};
use shima_core::lorebook::parse_lorebook_file;
use shima_core::sillytavern::folder::{self, Activation, Gap};
use shima_core::sillytavern::{self, AttachedFrom, Speaker};
use shima_protocol::chat::{Attachment, Author, CastMember, CharacterId, ChatHeader};
use shima_protocol::import::{
    FileKind, ImportPlan, ImportProgress, ImportStarted, LeftOut, Place, Unreadable,
};
use shima_protocol::settings::Persona;
use shima_protocol::ws::Resource;
use shima_protocol::{UserId, UserInfo};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::chats::imported_ops;
use crate::error::{ApiErr, ApiResult};
use crate::state::AppState;
use crate::users::now_ms;

/// The largest file sent (a long chat can be big).
const MAX_FILE_BYTES: usize = 512 * 1024 * 1024;
/// Imports left alone this long are dropped.
const STALE: Duration = Duration::from_hours(6);

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", post(start))
        .route("/{id}", get(progress).delete(cancel))
        .route("/{id}/files", put(add_file).layer(DefaultBodyLimit::max(MAX_FILE_BYTES)))
        .route("/{id}/wanted", get(wanted))
        .route("/{id}/plan", post(plan))
        .route("/{id}/run", post(run))
}

/// The imports under way.
pub struct Imports {
    dir: PathBuf,
    sessions: Mutex<HashMap<Uuid, Arc<Session>>>,
}

struct Session {
    owner: UserId,
    dir: PathBuf,
    staged: Mutex<Staged>,
}

#[derive(Default)]
struct Staged {
    /// Path in the folder → the file it's kept in.
    files: BTreeMap<String, PathBuf>,
    plan: Option<Arc<Plan>>,
    /// Set once it runs.
    progress: Option<ImportProgress>,
    touched: Option<Instant>,
}

impl Imports {
    /// Imports staged in `dir` before a restart are gone with it.
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::remove_dir_all(&dir);
        Self { dir, sessions: Mutex::default() }
    }

    fn sessions(&self) -> std::sync::MutexGuard<'_, HashMap<Uuid, Arc<Session>>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn get(&self, user: &UserInfo, id: Uuid) -> ApiResult<Arc<Session>> {
        let session = self.sessions().get(&id).filter(|s| s.owner == user.id).cloned();
        let session = session.ok_or_else(|| ApiErr::new(StatusCode::NOT_FOUND, "no such import"))?;
        session.staged().touched = Some(Instant::now());
        Ok(session)
    }

    fn remove(&self, id: Uuid) {
        if let Some(s) = self.sessions().remove(&id) {
            let _ = std::fs::remove_dir_all(&s.dir);
        }
    }
}

impl Session {
    fn staged(&self) -> std::sync::MutexGuard<'_, Staged> {
        self.staged.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn running(&self) -> bool {
        self.staged().progress.as_ref().is_some_and(|p| !p.finished)
    }
}

async fn start(AuthUser(user): AuthUser, State(state): State<AppState>) -> ApiResult<Json<ImportStarted>> {
    let imports = &state.imports;
    // Drop what's been left alone (but not what's running).
    let left: Vec<Uuid> = imports
        .sessions()
        .iter()
        .filter(|(_, s)| !s.running() && s.staged().touched.is_none_or(|t| t.elapsed() > STALE))
        .map(|(id, _)| *id)
        .collect();
    for id in left {
        imports.remove(id);
    }
    let id = Uuid::new_v4();
    let dir = imports.dir.join(id.to_string());
    tokio::fs::create_dir_all(&dir).await.with_context(|| format!("creating {}", dir.display()))?;
    let staged = Staged { touched: Some(Instant::now()), ..Staged::default() };
    imports.sessions().insert(id, Arc::new(Session { owner: user.id, dir, staged: Mutex::new(staged) }));
    Ok(Json(ImportStarted { id }))
}

#[derive(serde::Deserialize)]
struct FileQuery {
    path: String,
}

async fn add_file(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    UrlPath(id): UrlPath<Uuid>,
    Query(q): Query<FileQuery>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    let session = state.imports.get(&user, id)?;
    if FileKind::of(&q.path).is_none() {
        return Err(ApiErr::bad_request(format!("{} isn't read by an import", q.path)));
    }
    if session.running() {
        return Err(ApiErr::bad_request("this import is already running"));
    }
    // Files are sent several at a time: each gets a name of its own.
    let file = session.dir.join(Uuid::new_v4().to_string());
    tokio::fs::write(&file, &body).await.with_context(|| format!("writing {}", file.display()))?;
    let mut staged = session.staged();
    staged.files.insert(q.path, file);
    staged.plan = None;
    Ok(StatusCode::NO_CONTENT)
}

/// The files in `images/` and `files/` that the chats' messages have
/// attached, by their path in the folder: those to send.
async fn wanted(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    UrlPath(id): UrlPath<Uuid>,
) -> ApiResult<Json<Vec<String>>> {
    let session = state.imports.get(&user, id)?;
    let files = session.staged().files.clone();
    let imported = Existing::of(&state, &user).await.imported;
    let wanted = tokio::task::spawn_blocking(move || wanted_paths(&files, &imported))
        .await
        .map_err(|e| anyhow::anyhow!("reading the chats failed: {e}"))?;
    Ok(Json(wanted))
}

/// The folder paths of the files attached in the chats among `files` not
/// imported before.
fn wanted_paths(files: &BTreeMap<String, PathBuf>, imported: &HashSet<String>) -> Vec<String> {
    let mut wanted = std::collections::BTreeSet::new();
    for (path, file) in files {
        let group = match FileKind::of(path) {
            Some(FileKind::Chat) => false,
            Some(FileKind::GroupChat) => true,
            _ => continue,
        };
        if imported.contains(&import_key(path)) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(file) else { continue };
        let chat = if group { sillytavern::group_chat(&text, 0) } else { sillytavern::chat(&text, 0) };
        for m in chat.iter().flat_map(|c| &c.messages) {
            for a in m.attachments.iter().flatten() {
                if let AttachedFrom::Folder(p) = &a.from {
                    wanted.insert(p.clone());
                }
            }
        }
    }
    wanted.into_iter().collect()
}

async fn plan(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    UrlPath(id): UrlPath<Uuid>,
) -> ApiResult<Json<ImportPlan>> {
    let session = state.imports.get(&user, id)?;
    let files = session.staged().files.clone();
    let existing = Existing::of(&state, &user).await;
    let (plan, shown) = tokio::task::spawn_blocking(move || analyze(&files, &existing))
        .await
        .map_err(|e| anyhow::anyhow!("planning the import failed: {e}"))?;
    session.staged().plan = Some(Arc::new(plan));
    Ok(Json(shown))
}

async fn run(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    UrlPath(id): UrlPath<Uuid>,
) -> ApiResult<Json<ImportProgress>> {
    let session = state.imports.get(&user, id)?;
    let plan = {
        let mut staged = session.staged();
        if staged.progress.is_some() {
            return Err(ApiErr::bad_request("this import has already run"));
        }
        let plan = staged.plan.clone().ok_or_else(|| ApiErr::bad_request("plan the import first"))?;
        staged.progress = Some(ImportProgress { total: plan.steps(), ..ImportProgress::default() });
        plan
    };
    let progress = session.staged().progress.clone().unwrap_or_default();
    tokio::spawn(async move {
        execute(&state, &user, &session, &plan).await;
        let _ = tokio::fs::remove_dir_all(&session.dir).await;
    });
    Ok(Json(progress))
}

async fn progress(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    UrlPath(id): UrlPath<Uuid>,
) -> ApiResult<Json<ImportProgress>> {
    let session = state.imports.get(&user, id)?;
    let progress = session.staged().progress.clone();
    Ok(Json(progress.ok_or_else(|| ApiErr::bad_request("this import hasn't started"))?))
}

async fn cancel(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    UrlPath(id): UrlPath<Uuid>,
) -> ApiResult<StatusCode> {
    let session = state.imports.get(&user, id)?;
    if session.running() {
        return Err(ApiErr::bad_request("this import is running"));
    }
    state.imports.remove(id);
    Ok(StatusCode::NO_CONTENT)
}

// ------------------------------------------------------------ planning

/// What's already here, for the plan to use rather than import again.
#[derive(Default)]
struct Existing {
    /// Each character's name and the file it was imported from.
    characters: Vec<(CharacterId, String, Option<String>)>,
    lorebooks: Vec<(Uuid, String)>,
    personas: Vec<Persona>,
    /// The user's chats' `imported_from`.
    imported: HashSet<String>,
}

impl Existing {
    async fn of(state: &AppState, user: &UserInfo) -> Self {
        Self {
            characters: state.characters.sources().await,
            lorebooks: state.lorebooks.list().await.into_iter().map(|b| (b.id, b.name)).collect(),
            personas: state.settings.get(user.id).await.personas,
            imported: state.chats.list(user).into_iter().filter_map(|c| c.imported_from).collect(),
        }
    }
}

/// What a run does: the decisions of [`analyze`].
#[derive(Debug, Default)]
struct Plan {
    lorebooks: Vec<BookPlan>,
    personas: Vec<PersonaPlan>,
    characters: Vec<CharacterPlan>,
    chats: Vec<ChatPlan>,
    /// Lorebooks (by name) for every chat.
    global_lorebooks: Vec<String>,
    /// The default persona's picture file, for a user with no personas.
    default_persona: Option<String>,
}

impl Plan {
    fn steps(&self) -> usize {
        let new = |reuse: bool| usize::from(!reuse);
        self.lorebooks.iter().map(|b| new(b.reuse.is_some())).sum::<usize>()
            + self.personas.iter().map(|p| new(p.reuse.is_some())).sum::<usize>()
            + self.characters.iter().map(|c| new(c.reuse.is_some())).sum::<usize>()
            + self.chats.len()
    }
}

#[derive(Debug)]
struct BookPlan {
    path: String,
    file: PathBuf,
    /// Its file's name, which is how SillyTavern refers to it.
    name: String,
    reuse: Option<Uuid>,
}

#[derive(Debug)]
struct PersonaPlan {
    avatar: String,
    name: String,
    description: String,
    picture: Option<PathBuf>,
    reuse: Option<Uuid>,
}

#[derive(Debug)]
struct CharacterPlan {
    path: String,
    file: PathBuf,
    /// The card's file name: `Aki.png`.
    file_name: String,
    name: String,
    reuse: Option<CharacterId>,
    /// Lorebooks (by name) to link to it.
    lorebooks: Vec<String>,
    /// The World Info file to put in its card in place of the card's
    /// own lorebook.
    card_lorebook: Option<PathBuf>,
    /// Its persona's picture file.
    persona: Option<String>,
    /// When SillyTavern says the card was made.
    created_at: Option<u64>,
}

/// A character a chat is with: one being imported, or one already here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharacterRef {
    Planned(usize),
    Here(CharacterId),
}

#[derive(Debug)]
struct ChatPlan {
    path: String,
    file: PathBuf,
    title: String,
    group: bool,
    /// The cast, in order: who, muted, chance.
    cast: Vec<(CharacterRef, bool, u8)>,
    /// Card files of the cast, for telling who said what.
    cards: Vec<String>,
    /// For older group chats: the chat's settings, kept in its group.
    metadata: serde_json::Map<String, Value>,
    /// The files its messages have attached: path in the folder → the
    /// file it's kept in.
    attachments: BTreeMap<String, PathBuf>,
}

/// What won't come over, gathered by kind.
#[derive(Default)]
struct Gaps(BTreeMap<Gap, (Place, Vec<String>)>);

impl Gaps {
    fn add(&mut self, gap: Gap, place: Place, name: &str) {
        let (_, names) = self.0.entry(gap).or_insert_with(|| (place, Vec::new()));
        if !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }

    fn add_all(&mut self, gaps: Vec<Gap>, place: Place, name: &str) {
        for gap in gaps {
            self.add(gap, place, name);
        }
    }

    fn into_list(self) -> Vec<LeftOut> {
        self.0
            .into_iter()
            .map(|(gap, (place, places))| LeftOut {
                what: gap.what().into(),
                instead: gap.instead().into(),
                place,
                places,
            })
            .collect()
    }
}

fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// A file's name without its extension.
fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

/// Why a file can't be imported: a reason other files can share, and what
/// about this one.
type Why = (&'static str, String);

const UNREAD: &str = "Couldn't be read";
const NOT_A_CHAT: &str = "Not a SillyTavern chat";

fn skipped(path: &str, (reason, detail): Why) -> Unreadable {
    Unreadable::new(path, reason, Some(detail))
}

/// The files a chat's messages have attached that were sent with the
/// folder (path in the folder → the file it's kept in), and whether some
/// weren't.
fn chat_attachments(
    chat: &sillytavern::Chat,
    files: &BTreeMap<String, PathBuf>,
) -> (BTreeMap<String, PathBuf>, bool) {
    let mut found = BTreeMap::new();
    let mut missing = false;
    for a in chat.messages.iter().flat_map(|m| m.attachments.iter().flatten()) {
        if let AttachedFrom::Folder(p) = &a.from {
            match files.get(p) {
                Some(file) => {
                    found.insert(p.clone(), file.clone());
                }
                None => missing = true,
            }
        }
    }
    (found, missing)
}

fn reason(e: impl std::fmt::Display) -> String {
    let text = e.to_string();
    let mut chars = text.chars();
    chars.next().map_or(text.clone(), |c| c.to_uppercase().chain(chars).collect())
}

/// Read the staged files and decide what to do with each.
fn analyze(files: &BTreeMap<String, PathBuf>, here: &Existing) -> (Plan, ImportPlan) {
    let mut plan = Plan::default();
    let mut shown = ImportPlan::default();
    let mut gaps = Gaps::default();
    let mut unreadable: Vec<Unreadable> = Vec::new();
    let of_kind = |kind: FileKind| files.iter().filter(move |(p, _)| FileKind::of(p) == Some(kind));
    let read_json = |file: &Path| -> Result<Value, Why> {
        let bytes = std::fs::read(file).map_err(|e| (UNREAD, reason(e)))?;
        serde_json::from_slice(&bytes).map_err(|e| ("Not valid JSON", reason(e)))
    };

    let settings = match files.get("settings.json").map(|f| read_json(f)) {
        Some(Ok(v)) => folder::settings(&v),
        Some(Err(why)) => {
            unreadable.push(skipped("settings.json", why));
            folder::Settings::default()
        }
        None => folder::Settings::default(),
    };

    // Lorebooks: SillyTavern refers to them by their file's name.
    for (path, file) in of_kind(FileKind::Lorebook) {
        let name = stem(path.rsplit('/').next().unwrap_or(path)).to_owned();
        let value = match read_json(file) {
            Ok(v) => v,
            Err(why) => {
                unreadable.push(skipped(path, why));
                continue;
            }
        };
        if let Err(e) = parse_lorebook_file(&serde_json::to_vec(&value).unwrap_or_default()) {
            unreadable.push(skipped(path, ("Not a lorebook", reason(e))));
            continue;
        }
        let reuse = here.lorebooks.iter().find(|(_, n)| same(n, &name)).map(|(id, _)| *id);
        if reuse.is_some() {
            shown.reused_lorebooks.push(name.clone());
        } else {
            shown.lorebooks += 1;
            gaps.add_all(folder::lorebook_gaps(&value), Place::Lorebook, &name);
        }
        plan.lorebooks.push(BookPlan { path: path.clone(), file: file.clone(), name, reuse });
    }
    let lorebook_known = |name: &str| {
        plan.lorebooks.iter().any(|b| same(&b.name, name))
            || here.lorebooks.iter().any(|(_, n)| same(n, name))
    };
    for name in &settings.global_lorebooks {
        if lorebook_known(name) {
            shown.global_lorebooks.push(name.clone());
        }
    }
    plan.global_lorebooks.clone_from(&shown.global_lorebooks);

    // Personas.
    for p in &settings.personas {
        let reuse = here.personas.iter().find(|h| same(&h.name, &p.name)).map(|h| h.id);
        if reuse.is_some() {
            shown.reused_personas.push(p.name.clone());
        } else {
            shown.personas += 1;
            gaps.add_all(folder::persona_gaps(p), Place::Persona, &p.name);
        }
        plan.personas.push(PersonaPlan {
            avatar: p.avatar.clone(),
            name: p.name.clone(),
            description: p.description.clone(),
            picture: files.get(&format!("User Avatars/{}", p.avatar)).cloned(),
            reuse,
        });
    }
    if here.personas.is_empty() {
        plan.default_persona.clone_from(&settings.default_persona);
    }

    // Characters: one already here with the same name is used, unless the
    // name is ambiguous; one imported from the same file wins.
    let mut cards: Vec<(String, PathBuf, String, CharacterCard, Option<u64>)> = Vec::new();
    for (path, file) in of_kind(FileKind::Card) {
        let file_name = path.rsplit('/').next().unwrap_or(path).to_owned();
        match std::fs::read(file).map_err(|e| (UNREAD, reason(e))).and_then(|b| {
            let made = card::png_payload(&b).as_ref().and_then(sillytavern::card_created);
            card::import(&b).map(|i| (i, made)).map_err(|e| ("Not a character card", reason(e)))
        }) {
            Ok((imported, made)) => cards.push((path.clone(), file.clone(), file_name, imported.card, made)),
            Err(why) => unreadable.push(skipped(path, why)),
        }
    }
    for (path, file, file_name, card, made) in &cards {
        let name = card.data.name.trim().to_owned();
        let named: Vec<_> = here.characters.iter().filter(|(_, n, _)| same(n, &name)).collect();
        let twins = cards.iter().filter(|c| same(&c.3.data.name, &name)).count();
        let reuse = named
            .iter()
            .copied()
            .find(|(_, _, source)| source.as_deref() == Some(file_name.as_str()))
            .or_else(|| (named.len() == 1 && twins == 1).then(|| named[0]))
            .map(|(id, _, _)| *id);
        let mut lorebooks: Vec<String> = Vec::new();
        let mut card_lorebook = None;
        if reuse.is_none() {
            shown.characters += 1;
            gaps.add_all(folder::card_gaps(card), Place::Character, &name);
            let own = folder::card_lorebook(card).filter(|w| {
                // SillyTavern uses the linked lorebook, and writes it into
                // the card when it exports one: the card's own is a copy,
                // maybe an old one. The linked one takes its place.
                let Some(book) = &card.data.character_book else { return true };
                let linked = plan.lorebooks.iter().find(|b| same(&b.name, w));
                card_lorebook = linked.filter(|b| !same_entries(&b.file, book)).map(|b| b.file.clone());
                false
            });
            let extra = settings.character_lorebooks.iter().filter(|(s, _)| s.as_str() == stem(file_name));
            for book in own.into_iter().chain(extra.flat_map(|(_, b)| b.iter().cloned())) {
                if !lorebook_known(&book) {
                    gaps.add(Gap::MissingLorebooks, Place::Character, &name);
                } else if !lorebooks.iter().any(|b| same(b, &book)) {
                    lorebooks.push(book);
                }
            }
        } else {
            shown.reused_characters.push(name.clone());
        }
        let persona = settings.personas.iter().find(|p| p.characters.iter().any(|c| c == file_name));
        plan.characters.push(CharacterPlan {
            path: path.clone(),
            file: file.clone(),
            file_name: file_name.clone(),
            name,
            reuse,
            lorebooks,
            card_lorebook,
            persona: persona.map(|p| p.avatar.clone()),
            created_at: *made,
        });
    }
    let by_file = |file_name: &str| plan.characters.iter().position(|c| c.file_name == file_name);
    // A character the folder has no card for, by name: one here, or one
    // being imported.
    let by_name = |name: &str| {
        let here: Vec<_> = here.characters.iter().filter(|(_, n, _)| same(n, name)).collect();
        match here[..] {
            [(id, _, _)] => Some(CharacterRef::Here(*id)),
            _ => plan.characters.iter().position(|c| same(&c.name, name)).map(CharacterRef::Planned),
        }
    };
    let card_of = |i: usize| &cards[i].3;

    // Chats, in a folder named after their character's card.
    for (path, file) in of_kind(FileKind::Chat) {
        let mut parts = path.split('/').skip(1);
        let (folder_name, file_name) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        let title = stem(file_name).to_owned();
        if here.imported.contains(&import_key(path)) {
            shown.already_imported.push(title);
            continue;
        }
        let chat = match std::fs::read_to_string(file)
            .map_err(|e| (UNREAD, reason(e)))
            .and_then(|t| sillytavern::chat(&t, 0).map_err(|e| (NOT_A_CHAT, reason(e))))
        {
            Ok(c) => c,
            Err(why) => {
                unreadable.push(skipped(path, why));
                continue;
            }
        };
        if chat.messages.is_empty() {
            shown.empty_chats.push(title);
            continue;
        }
        let who = by_file(&format!("{folder_name}.png"))
            .map(CharacterRef::Planned)
            .or_else(|| by_name(&chat.character_name));
        let Some(who) = who else {
            let why =
                ("Character missing", format!("characters/{folder_name}.png, “{}”", chat.character_name));
            unreadable.push(skipped(path, why));
            continue;
        };
        gaps.add_all(folder::chat_gaps(&chat), Place::Chat, &title);
        let (attachments, missing) = chat_attachments(&chat, files);
        if missing {
            gaps.add(Gap::MissingAttachments, Place::Chat, &title);
        }
        shown.chats += 1;
        plan.chats.push(ChatPlan {
            path: path.clone(),
            file: file.clone(),
            title,
            group: false,
            cast: vec![(who, false, 100)],
            cards: vec![format!("{folder_name}.png")],
            metadata: serde_json::Map::new(),
            attachments,
        });
    }

    // Group chats: each group lists its chats, in `group chats/`.
    let mut in_groups = HashSet::new();
    for (path, file) in of_kind(FileKind::Group) {
        let group =
            match read_json(file).and_then(|v| folder::group(&v).map_err(|e| ("Not a group", reason(e)))) {
                Ok(g) => g,
                Err(why) => {
                    unreadable.push(skipped(path, why));
                    continue;
                }
            };
        let mut cast = Vec::new();
        let mut cast_cards = Vec::new();
        for member in &group.members {
            let Some(i) = by_file(member) else {
                gaps.add(Gap::MissingMembers, Place::Group, &group.name);
                continue;
            };
            let muted = group.activation == Activation::Manual || group.disabled.contains(member);
            let chance = match group.activation {
                Activation::Natural | Activation::Pooled => folder::talkativeness(card_of(i)),
                Activation::List | Activation::Manual => 100,
            };
            cast.push((CharacterRef::Planned(i), muted, chance));
            cast_cards.push(member.clone());
        }
        for id in &group.chats {
            let chat_path = format!("group chats/{id}.jsonl");
            let Some(chat_file) = files.get(&chat_path) else { continue };
            in_groups.insert(chat_path.clone());
            let title =
                if id.starts_with(&group.name) { id.clone() } else { format!("{} – {id}", group.name) };
            if here.imported.contains(&import_key(&chat_path)) {
                shown.already_imported.push(title);
                continue;
            }
            let chat = match std::fs::read_to_string(chat_file)
                .map_err(|e| (UNREAD, reason(e)))
                .and_then(|t| sillytavern::group_chat(&t, 0).map_err(|e| (NOT_A_CHAT, reason(e))))
            {
                Ok(c) => c,
                Err(why) => {
                    unreadable.push(skipped(&chat_path, why));
                    continue;
                }
            };
            if chat.messages.is_empty() {
                shown.empty_chats.push(title);
                continue;
            }
            if cast.is_empty() {
                let why = ("Characters missing", format!("group “{}”", group.name));
                unreadable.push(skipped(&chat_path, why));
                continue;
            }
            let (attachments, missing) = chat_attachments(&chat, files);
            if missing {
                gaps.add(Gap::MissingAttachments, Place::Chat, &title);
            }
            let mut metadata = chat.metadata.clone();
            if metadata.is_empty()
                && let Some(Value::Object(m)) = group.past_metadata.get(id)
            {
                metadata.clone_from(m);
            }
            gaps.add_all(
                folder::chat_gaps(&sillytavern::Chat { metadata: metadata.clone(), ..chat }),
                Place::Chat,
                &title,
            );
            gaps.add(Gap::Groups, Place::Group, &group.name);
            if group.activation == Activation::Pooled {
                gaps.add(Gap::PooledOrder, Place::Group, &group.name);
            }
            if group.joined_cards {
                gaps.add(Gap::JoinedCards, Place::Group, &group.name);
            }
            shown.group_chats += 1;
            plan.chats.push(ChatPlan {
                path: chat_path,
                file: chat_file.clone(),
                title,
                group: true,
                cast: cast.clone(),
                cards: cast_cards.clone(),
                metadata,
                attachments,
            });
        }
    }
    for (path, _) in of_kind(FileKind::GroupChat).filter(|(p, _)| !in_groups.contains(*p)) {
        if !here.imported.contains(&import_key(path)) {
            unreadable.push(Unreadable::new(path, "Group missing", None));
        }
    }

    shown.left_out = gaps.into_list();
    shown.unreadable = unreadable;
    (plan, shown)
}

/// Whether a World Info file has the same entries (by their text) as a
/// card's lorebook.
fn same_entries(file: &Path, book: &shima_core::lorebook::Lorebook) -> bool {
    let Ok(linked) = std::fs::read(file).map_err(drop).and_then(|b| parse_lorebook_file(&b).map_err(drop))
    else {
        return true;
    };
    let texts = |b: &shima_core::lorebook::Lorebook| {
        let mut t: Vec<String> = b.entries.iter().map(|e| e.content.trim().to_owned()).collect();
        t.sort();
        t
    };
    texts(&linked) == texts(book)
}

fn import_key(path: &str) -> String {
    format!("sillytavern:{path}")
}

// ------------------------------------------------------------ running

async fn execute(state: &AppState, user: &UserInfo, session: &Session, plan: &Plan) {
    let step = |failed: Option<Unreadable>| {
        let mut staged = session.staged();
        if let Some(p) = staged.progress.as_mut() {
            p.done += 1;
            p.failed.extend(failed);
        }
    };
    let fail =
        |path: &str, e: &dyn std::fmt::Display| Some(skipped(path, ("Couldn't be imported", reason(e))));

    // Lorebooks, by the name SillyTavern refers to them by.
    let mut books: HashMap<String, Uuid> =
        state.lorebooks.list().await.into_iter().map(|b| (b.name.trim().to_lowercase(), b.id)).collect();
    for b in &plan.lorebooks {
        if let Some(id) = b.reuse {
            books.insert(b.name.to_lowercase(), id);
            continue;
        }
        let result = async {
            let bytes = tokio::fs::read(&b.file).await?;
            let mut book = parse_lorebook_file(&bytes)?;
            if book.name.as_deref().is_none_or(|n| n.trim().is_empty()) {
                book.name = Some(b.name.clone());
            }
            anyhow::Ok(state.lorebooks.create(book).await?)
        };
        match result.await {
            Ok(summary) => {
                books.insert(b.name.to_lowercase(), summary.id);
                books.entry(book_name_key(&summary.name)).or_insert(summary.id);
                step(None);
            }
            Err(e) => step(fail(&b.path, &e)),
        }
    }
    state.notify(Resource::Lorebooks);
    let book_ids = |names: &[String]| -> Vec<Uuid> {
        let mut ids: Vec<Uuid> = Vec::new();
        for id in names.iter().filter_map(|n| books.get(&n.trim().to_lowercase())) {
            if !ids.contains(id) {
                ids.push(*id);
            }
        }
        ids
    };

    // Personas, all at once, then their pictures.
    let mut settings = state.settings.get(user.id).await;
    let mut personas: HashMap<String, Uuid> = HashMap::new();
    let mut pictures = Vec::new();
    for p in &plan.personas {
        let id = p.reuse.unwrap_or_else(|| {
            let id = Uuid::new_v4();
            settings.personas.push(Persona {
                id,
                name: p.name.clone(),
                description: p.description.clone(),
                avatar: 0,
            });
            pictures.extend(p.picture.as_ref().map(|f| (id, f.clone(), p.avatar.clone())));
            id
        });
        personas.insert(p.avatar.clone(), id);
    }
    if let Some(id) = plan.default_persona.as_ref().and_then(|a| personas.get(a)) {
        settings.persona_id = Some(*id);
    }
    for id in book_ids(&plan.global_lorebooks) {
        if !settings.lorebook_ids.contains(&id) {
            settings.lorebook_ids.push(id);
        }
    }
    let new_personas = plan.personas.iter().filter(|p| p.reuse.is_none()).count();
    match state.settings.set(user.id, settings).await {
        Ok(_) => {
            for (id, file, avatar) in pictures {
                let set = async {
                    let image = tokio::fs::read(&file).await?;
                    // SillyTavern's stand-in for no picture isn't the persona's.
                    if sillytavern::is_default_picture(&image) {
                        return anyhow::Ok(());
                    }
                    state.settings.set_avatar(user.id, id, Some(image)).await?;
                    anyhow::Ok(())
                };
                if let Err(e) = set.await
                    && let Some(p) = session.staged().progress.as_mut()
                {
                    p.failed.extend(fail(&format!("User Avatars/{avatar}"), &e));
                }
            }
            (0..new_personas).for_each(|_| step(None));
        }
        Err(e) => (0..new_personas).for_each(|_| step(fail("settings.json", &e))),
    }
    state.notify(Resource::Settings);

    // Characters.
    let mut characters: Vec<Option<CharacterId>> = Vec::with_capacity(plan.characters.len());
    for c in &plan.characters {
        if let Some(id) = c.reuse {
            characters.push(Some(id));
            continue;
        }
        let result = async {
            let bytes = tokio::fs::read(&c.file).await?;
            let id = state.characters.import(&bytes, Some(c.file_name.clone())).await?;
            if let Some(file) = &c.card_lorebook {
                let book = parse_lorebook_file(&tokio::fs::read(file).await?)?;
                state.characters.set_lorebook(id, Some(book)).await?;
            }
            let books = book_ids(&c.lorebooks);
            if !books.is_empty() {
                state.characters.set_linked_lorebooks(id, books).await?;
            }
            if let Some(persona) = c.persona.as_ref().and_then(|a| personas.get(a)) {
                let defaults = shima_protocol::characters::CharacterDefaults {
                    persona_id: Some(*persona),
                    preset_id: None,
                };
                state.characters.set_defaults(id, defaults).await?;
            }
            anyhow::Ok(id)
        };
        match result.await {
            Ok(id) => {
                characters.push(Some(id));
                step(None);
            }
            Err(e) => {
                characters.push(None);
                step(fail(&c.path, &e));
            }
        }
    }
    state.notify(Resource::Characters);

    // Chats.
    let all_personas = state.settings.get(user.id).await.personas;
    let resolve = |r: CharacterRef| match r {
        CharacterRef::Here(id) => Some(id),
        CharacterRef::Planned(i) => characters.get(i).copied().flatten(),
    };
    for c in &plan.chats {
        let result = add_chat(state, user, c, &resolve, &personas, &all_personas, &book_ids).await;
        step(result.err().and_then(|e| fail(&c.path, &e)));
        if session.staged().progress.as_ref().is_some_and(|p| p.done % 25 == 0) {
            state.notify(Resource::Chats);
        }
    }
    // The new characters were last active in their last chat (or, with
    // none, when they were made), not when they were imported.
    let chats = state.chats.list(user);
    for (c, id) in plan.characters.iter().zip(&characters) {
        let Some(id) = id.filter(|_| c.reuse.is_none()) else { continue };
        let last_chat = chats.iter().filter(|s| s.has(id)).map(|s| s.updated_at).max();
        let created = c.created_at.or_else(|| chats.iter().filter(|s| s.has(id)).map(|s| s.created_at).min());
        if let Some(created) = created.or(last_chat) {
            let _ = state.characters.set_times(id, created, last_chat.unwrap_or(created).max(created)).await;
        }
    }
    state.notify(Resource::Characters);
    state.notify(Resource::Chats);
    if let Some(p) = session.staged().progress.as_mut() {
        p.finished = true;
    }
}

fn book_name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

async fn add_chat(
    state: &AppState,
    user: &UserInfo,
    c: &ChatPlan,
    resolve: &impl Fn(CharacterRef) -> Option<CharacterId>,
    personas: &HashMap<String, Uuid>,
    all_personas: &[Persona],
    book_ids: &impl Fn(&[String]) -> Vec<Uuid>,
) -> anyhow::Result<()> {
    let text = tokio::fs::read_to_string(&c.file).await?;
    let now = now_ms();
    let mut chat =
        if c.group { sillytavern::group_chat(&text, now)? } else { sillytavern::chat(&text, now)? };
    if chat.metadata.is_empty() {
        chat.metadata.clone_from(&c.metadata);
    }
    let mut cast = Vec::new();
    let mut members: Vec<(String, CharacterId)> = Vec::new();
    for ((who, muted, chance), card) in c.cast.iter().zip(&c.cards) {
        let Some(id) = resolve(*who) else { continue };
        if cast.iter().any(|m: &CastMember| m.character_id == id) {
            continue;
        }
        cast.push(CastMember { muted: *muted, chance: *chance, ..CastMember::new(id) });
        members.push((card.clone(), id));
    }
    anyhow::ensure!(!cast.is_empty(), "its characters couldn't be imported");
    let mut names = HashMap::new();
    for m in &cast {
        names.insert(m.character_id, state.characters.name(m.character_id).await.unwrap_or_default());
    }
    let lead = cast[0].character_id;
    let persona_of = |avatar: Option<&String>, name: &str| {
        avatar
            .and_then(|a| personas.get(a))
            .copied()
            .or_else(|| all_personas.iter().find(|p| same(&p.name, name)).map(|p| p.id))
    };
    let character_of = |m: &sillytavern::ChatMessage| {
        let by_card =
            m.avatar.as_ref().and_then(|a| members.iter().find(|(card, _)| card == a)).map(|(_, id)| *id);
        let by_name = || names.iter().find(|(_, n)| same(n, &m.name)).map(|(id, _)| *id);
        if c.group { by_card.or_else(by_name) } else { Some(lead) }
    };
    // A chat began with its first message; its own date (group chats have
    // none) only counts when it has no messages.
    let created = chat.messages.first().map(|m| m.created_at).or(chat.created_at).unwrap_or(now);
    let chat_id = Uuid::new_v4();
    let files_dir = state.chats.files_dir(chat_id);
    let attached = match keep_attachments(&chat.messages, &c.attachments, &files_dir).await {
        Ok(attached) => attached,
        Err(e) => {
            let _ = tokio::fs::remove_dir_all(&files_dir).await;
            return Err(e);
        }
    };
    let ops = imported_ops(chat.messages, attached, |m| match m.speaker {
        Speaker::User => Author::User {
            user_id: user.id,
            name: m.name.clone(),
            persona_id: persona_of(m.avatar.as_ref(), &m.name),
        },
        Speaker::Character => Author::Character { character_id: character_of(m), name: m.name.clone() },
        Speaker::System => Author::System,
    });
    let mut header = ChatHeader::new(chat_id, user.id, cast, c.title.clone(), created);
    header.imported_from = Some(import_key(&c.path));
    let meta =
        |k: &str| chat.metadata.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    header.persona_id = meta("persona").and_then(|a| personas.get(a)).copied();
    header.authors_note = folder::authors_note(&chat.metadata).unwrap_or_default();
    header.lorebooks = meta("world_info").map(|w| book_ids(&[w.to_owned()])).unwrap_or_default();
    if let Err(e) = state.chats.add(header, ops, &names).await {
        let _ = tokio::fs::remove_dir_all(files_dir.parent().unwrap_or(&files_dir)).await;
        return Err(e);
    }
    Ok(())
}

/// Keep the files each message's swipes have attached in the chat's files
/// folder `dir`: those in the folder sent, and those in `data:` URLs.
async fn keep_attachments(
    messages: &[sillytavern::ChatMessage],
    files: &BTreeMap<String, PathBuf>,
    dir: &Path,
) -> anyhow::Result<Vec<Vec<Vec<Attachment>>>> {
    let mut out = Vec::with_capacity(messages.len());
    for m in messages {
        let mut swipes = Vec::with_capacity(m.attachments.len());
        for attached in &m.attachments {
            let mut kept: Vec<Attachment> = Vec::new();
            for a in attached {
                let bytes = match &a.from {
                    AttachedFrom::Folder(p) => match files.get(p) {
                        Some(file) => tokio::fs::read(file).await?,
                        None => continue,
                    },
                    AttachedFrom::Data(bytes) => bytes.clone(),
                    AttachedFrom::Link(_) => continue,
                };
                let attachment = crate::chats::files::store(dir, bytes, &a.name).await?;
                if !kept.iter().any(|k| k.id == attachment.id) {
                    kept.push(attachment);
                }
            }
            swipes.push(kept);
        }
        out.push(swipes);
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
