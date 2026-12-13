//! `/api/chats`: list, create, branch and delete chats. Everything that
//! happens inside a chat goes over the WebSocket instead.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use shima_protocol::chat::{BranchChat, ChatSummary, NewChat};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::chats::ChatError;
use crate::error::{ApiErr, ApiResult};
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/{id}", delete(remove))
        .route("/{id}/branch", post(branch))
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

async fn list(AuthUser(user): AuthUser, State(state): State<AppState>) -> Json<Vec<ChatSummary>> {
    let mut chats = state.chats.list(&user);
    // Show characters' current names (they may have been renamed).
    for chat in &mut chats {
        if let Some(id) = chat.character_id
            && let Some(name) = state.characters.name(id).await
        {
            chat.character_name = name;
        }
    }
    Json(chats)
}

async fn create(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Json(new): Json<NewChat>,
) -> ApiResult<Json<ChatSummary>> {
    let summary = state.chats.create(&state, &user, new.character_id, new.title).await?;
    state.notify(Resource::Chats);
    Ok(Json(summary))
}

async fn branch(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(branch): Json<BranchChat>,
) -> ApiResult<Json<ChatSummary>> {
    let summary = state.chats.branch(&state, &user, id, branch.message_id).await?;
    state.notify(Resource::Chats);
    Ok(Json(summary))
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
