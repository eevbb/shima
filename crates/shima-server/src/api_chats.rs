//! `/api/chats`: list, create, branch and delete chats. Everything that
//! happens inside a chat goes over the WebSocket instead.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use shima_core::rewrite::Purpose;
use shima_protocol::chat::{BranchChat, ChatSummary, NewChat, NextReply};
use shima_protocol::presets::{AssembledPrompt, MessageTokens, PromptPreview};
use shima_protocol::regexes::{ChatRegexes, RegexFrom, UsedRegex};
use shima_protocol::ws::Resource;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::chats::ChatError;
use crate::chats::actor::ActorMsg;
use crate::error::{ApiErr, ApiResult};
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
