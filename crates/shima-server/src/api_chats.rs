//! `/api/chats`: list, create, branch and delete chats. Everything that
//! happens inside a chat goes over the WebSocket instead.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use shima_core::rewrite::Purpose;
use shima_protocol::chat::{Attachment, AttachmentKind, BranchChat, ChatSummary, NewChat, NextReply};
use shima_protocol::pictures::PictureBox;
use shima_protocol::presets::{AssembledPrompt, MessageTokens, PromptPreview};
use shima_protocol::regexes::{ChatRegexes, RegexFrom, UsedRegex};
use shima_protocol::ws::Resource;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::chats::actor::ActorMsg;
use crate::chats::{ChatError, files};
use crate::error::{ApiErr, ApiResult};
use crate::pictures;
use crate::presets::PresetStore;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/import", post(import).layer(DefaultBodyLimit::max(64 * 1024 * 1024)))
        .route("/{id}", delete(remove))
        .route("/{id}/branch", post(branch))
        .route("/{id}/prompt", post(preview))
        .route("/{id}/next-reply", get(next_reply))
        .route("/{id}/regexes", get(regexes))
        .route("/{id}/tokens", get(tokens))
        .route("/{id}/files", post(upload_file).layer(DefaultBodyLimit::max(files::MAX_BYTES)))
        .route("/{id}/files/{file}", get(file))
}

#[derive(serde::Deserialize)]
struct FileQuery {
    #[serde(default)]
    name: String,
}

/// Keep a file to attach to one of the chat's messages (with
/// `ChatCommand::Attach`). The body is the file.
async fn upload_file(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(query): Query<FileQuery>,
    body: Bytes,
) -> ApiResult<Json<Attachment>> {
    state.chats.summary(id).filter(|c| c.owner == user.id).ok_or(ChatError::NotFound)?;
    Ok(Json(files::store(&state.chats.files_dir(id), body.to_vec(), &query.name).await?))
}

/// An attached file: pictures, video and sound to show, anything else to
/// download as `?name=`. Ranges are served, for seeking in video. A picture
/// shown as an avatar can be asked for in its size ([`PictureBox`]).
async fn file(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path((id, file)): Path<(Uuid, String)>,
    Query(query): Query<FileQuery>,
    Query(shown): Query<PictureBox>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    state.chats.summary(id).filter(|c| c.owner == user.id).ok_or(ChatError::NotFound)?;
    let missing = || ApiErr::new(StatusCode::NOT_FOUND, "no such file");
    let path = files::path_of(&state.chats.files_dir(id), &file).ok_or_else(missing)?;
    let mut f = tokio::fs::File::open(&path).await.map_err(|_| missing())?;
    let size = f.metadata().await.map_err(anyhow::Error::from)?.len();
    let mut head = vec![0; 64.min(usize::try_from(size).unwrap_or(64))];
    f.read_exact(&mut head).await.map_err(anyhow::Error::from)?;
    let (kind, mime) = files::sniff(&head);
    if kind == AttachmentKind::Picture && shown.size().is_some() {
        let bytes = state.pictures.get(&path, shown).await.ok_or_else(missing)?;
        return Ok(pictures::response(bytes, "private, max-age=31536000, immutable"));
    }
    let mut out = HeaderMap::new();
    out.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=31536000, immutable"));
    out.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    out.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if kind == AttachmentKind::File {
        let name = if query.name.is_empty() { "file".to_owned() } else { files::clean_name(&query.name) };
        out.insert(header::CONTENT_DISPOSITION, disposition(&name));
    }
    let range = headers.get(header::RANGE).and_then(|r| r.to_str().ok()).and_then(|r| byte_range(r, size));
    let (status, start, len) = match range {
        Some((start, end)) => {
            let value = format!("bytes {start}-{end}/{size}");
            out.insert(header::CONTENT_RANGE, HeaderValue::from_str(&value).map_err(anyhow::Error::from)?);
            (StatusCode::PARTIAL_CONTENT, start, end - start + 1)
        }
        None => (StatusCode::OK, 0, size),
    };
    f.seek(std::io::SeekFrom::Start(start)).await.map_err(anyhow::Error::from)?;
    let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or_default());
    f.take(len).read_to_end(&mut bytes).await.map_err(anyhow::Error::from)?;
    Ok((status, out, bytes).into_response())
}

/// The first and last byte of a `Range: bytes=a-b` header (one range;
/// `a-` and `-n` too) within a file of `size` bytes.
fn byte_range(header: &str, size: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?;
    if spec.contains(',') || size == 0 {
        return None;
    }
    let (a, b) = spec.split_once('-')?;
    let (a, b) = (a.trim(), b.trim());
    let (start, end) = if a.is_empty() {
        let n: u64 = b.parse().ok()?;
        (size.saturating_sub(n), size - 1)
    } else {
        let start: u64 = a.parse().ok()?;
        let end = if b.is_empty() { size - 1 } else { b.parse::<u64>().ok()?.min(size - 1) };
        (start, end)
    };
    (start <= end && start < size).then_some((start, end))
}

/// `attachment` with the file's name, for any characters in it.
fn disposition(name: &str) -> HeaderValue {
    let ascii: String = name
        .chars()
        .map(|c| if c.is_ascii() && !c.is_ascii_control() && c != '"' && c != '\\' { c } else { '_' })
        .collect();
    let encoded: String = name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    HeaderValue::from_str(&format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}"))
        .unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

/// The size of each message, as shown, with the user's tokenizer.
async fn tokens(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<MessageTokens>> {
    state.chats.summary(id).filter(|c| c.owner == user.id).ok_or(ChatError::NotFound)?;
    let chat = state.chats.snapshot(&state, id).await?;
    let settings = state.settings.get(user.id).await;
    let tokenizer = crate::chats::choice::tokenizer(&state, &settings).await;
    let (counts, summaries) = tokio::task::spawn_blocking(move || {
        let count = |text: &str| shima_core::tokens::count(tokenizer, text);
        let messages = chat.messages.iter().map(|m| (m.id, count(m.text()))).collect();
        let summaries = chat.header.summaries.iter().map(|s| (s.id, count(s.text()))).collect();
        (messages, summaries)
    })
    .await
    .map_err(|e| ApiErr::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(MessageTokens { tokenizer, counts, summaries }))
}

/// The regex scripts the chat uses: shown messages go through those of
/// every character in it.
async fn regexes(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<ChatRegexes>> {
    let chat = state.chats.summary(id).filter(|c| c.owner == user.id).ok_or(ChatError::NotFound)?;
    let settings = state.settings.get(user.id).await;
    let lead = chat.lead().map(|c| c.character_id);
    let preset = crate::chats::choice::preset(&state, &settings, lead).await.0;
    let mut scripts = crate::chats::actor::regex_scripts(&state, &settings, &preset, &[]).await;
    let mut character = Vec::new();
    for member in &chat.cast {
        for used in state.characters.regexes(member.character_id).await {
            if !character.iter().any(|u: &shima_protocol::regexes::RegexUse| u.id == used.id) {
                character.push(used);
            }
        }
    }
    scripts.extend(state.regexes.enabled(&character).await);
    scripts.retain(|s| Purpose::Display.wants(s.mode));
    let mut in_order = Vec::new();
    for (uses, from) in [
        (&settings.regexes, RegexFrom::Global),
        (&preset.regexes, RegexFrom::Preset),
        (&character, RegexFrom::Character),
    ] {
        in_order.extend(state.regexes.used(uses).await.into_iter().map(|(script, enabled)| UsedRegex {
            script,
            from,
            enabled,
        }));
    }
    Ok(Json(ChatRegexes { scripts, used: in_order }))
}

impl From<ChatError> for ApiErr {
    fn from(err: ChatError) -> Self {
        match err {
            ChatError::Invalid(message) => ApiErr::bad_request(message),
            ChatError::NotFound => ApiErr::new(StatusCode::NOT_FOUND, "no such chat"),
            ChatError::Io(e) => e.into(),
        }
    }
}

/// Fill in what a summary shows of its characters as they are now: they may
/// have been renamed or given a new picture since the chat last changed.
async fn current(state: &AppState, mut chat: ChatSummary) -> ChatSummary {
    for member in &mut chat.cast {
        if let Some(c) = state.characters.summary(member.character_id).await {
            member.name = c.name;
            member.avatar = c.has_avatar.then_some(c.updated_at);
        }
    }
    chat
}

async fn list(AuthUser(user): AuthUser, State(state): State<AppState>) -> Json<Vec<ChatSummary>> {
    let mut chats = Vec::new();
    for chat in state.chats.list(&user) {
        chats.push(current(&state, chat).await);
    }
    Json(chats)
}

async fn create(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Json(new): Json<NewChat>,
) -> ApiResult<Json<ChatSummary>> {
    let summary = state.chats.create(&state, &user, new.characters, new.title).await?;
    state.notify(Resource::Chats);
    Ok(Json(current(&state, summary).await))
}

#[derive(serde::Deserialize)]
struct ImportQuery {
    filename: Option<String>,
    /// The chat's character; without it, the one named in the file.
    character_id: Option<Uuid>,
}

/// The body is a SillyTavern chat (`.jsonl`).
async fn import(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Query(query): Query<ImportQuery>,
    body: Bytes,
) -> ApiResult<Json<ChatSummary>> {
    let text = std::str::from_utf8(&body).map_err(|_| ApiErr::bad_request("the file isn't text"))?;
    let summary =
        state.chats.import(&state, &user, text, query.character_id, query.filename.as_deref()).await?;
    state.notify(Resource::Chats);
    Ok(Json(current(&state, summary).await))
}

async fn branch(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(branch): Json<BranchChat>,
) -> ApiResult<Json<ChatSummary>> {
    let summary = state.chats.branch(&state, &user, id, branch.message_id).await?;
    state.notify(Resource::Chats);
    Ok(Json(current(&state, summary).await))
}

/// The prompt the next reply would be written from (for the inspector).
async fn preview(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(preview): Json<PromptPreview>,
) -> ApiResult<Json<AssembledPrompt>> {
    let preset = preview.preset.map(PresetStore::check).transpose()?.map(Box::new);
    let (reply, rx) = oneshot::channel();
    let msg = ActorMsg::Preview { user, preset, reply };
    state.chats.send(&state, id, msg).map_err(|_| ApiErr::new(StatusCode::NOT_FOUND, "no such chat"))?;
    let result = rx.await.map_err(|_| ApiErr::new(StatusCode::NOT_FOUND, "no such chat"))?;
    Ok(Json(result.map_err(ApiErr::bad_request)?))
}

/// What the chat's next reply will be written with.
async fn next_reply(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<NextReply>> {
    let chat = state.chats.summary(id).filter(|c| c.owner == user.id).ok_or(ChatError::NotFound)?;
    let settings = state.settings.get(user.id).await;
    Ok(Json(crate::chats::choice::next_reply(&state, &settings, chat.lead().map(|c| c.character_id)).await))
}

async fn remove(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state.chats.delete(&user, id).await?;
    state.notify(Resource::Chats);
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::byte_range;

    #[test]
    fn ranges() {
        assert_eq!(byte_range("bytes=0-99", 1000), Some((0, 99)));
        assert_eq!(byte_range("bytes=500-", 1000), Some((500, 999)));
        assert_eq!(byte_range("bytes=-100", 1000), Some((900, 999)));
        assert_eq!(byte_range("bytes=900-5000", 1000), Some((900, 999)));
        assert_eq!(byte_range("bytes=1000-", 1000), None);
        assert_eq!(byte_range("bytes=0-1,5-9", 1000), None);
        assert_eq!(byte_range("items=0-1", 1000), None);
        assert_eq!(byte_range("bytes=0-0", 0), None);
    }
}
