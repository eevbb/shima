//! `/api/lorebooks`: standalone lorebooks.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use shima_core::lorebook::{Lorebook, to_lorebook_file};
use shima_protocol::lorebooks::LorebookSummary;
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{ApiErr, ApiResult};
use crate::lorebooks::{LorebookError, book_name};
use crate::state::AppState;
use crate::versions::{IfMatch, versioned};

pub const MAX_BOOK_BYTES: usize = 32 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/import", post(import))
        .route("/{id}", get(get_one).put(update).delete(remove))
        .route("/{id}/export", get(export))
        .layer(DefaultBodyLimit::max(MAX_BOOK_BYTES))
}

impl From<LorebookError> for ApiErr {
    fn from(err: LorebookError) -> Self {
        match err {
            LorebookError::Invalid(message) => ApiErr::bad_request(message),
            LorebookError::NotFound => ApiErr::new(StatusCode::NOT_FOUND, "no such lorebook"),
            LorebookError::Io(e) => e.into(),
        }
    }
}

async fn list(AuthUser(_): AuthUser, State(state): State<AppState>) -> Json<Vec<LorebookSummary>> {
    Json(state.lorebooks.list().await)
}

async fn get_one(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    Ok(versioned(&*state.lorebooks.get(id).await.ok_or(LorebookError::NotFound)?))
}

async fn create(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Json(book): Json<Lorebook>,
) -> ApiResult<Json<LorebookSummary>> {
    let summary = state.lorebooks.create(book).await?;
    state.notify(Resource::Lorebooks);
    state.used(user.id, [(Used::Lorebook, summary.id)]).await;
    Ok(Json(summary))
}

#[derive(Deserialize)]
struct ImportQuery {
    filename: Option<String>,
}

/// The body is a lorebook file (`lorebook_v3`, or a bare character book).
async fn import(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Query(query): Query<ImportQuery>,
    body: Bytes,
) -> ApiResult<Json<LorebookSummary>> {
    let summary = state.lorebooks.import(&body, query.filename.as_deref()).await?;
    state.notify(Resource::Lorebooks);
    state.used(user.id, [(Used::Lorebook, summary.id)]).await;
    Ok(Json(summary))
}

async fn update(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    if_match: IfMatch,
    Json(book): Json<Lorebook>,
) -> ApiResult<Response> {
    let _edit = state.edits.lock().await;
    let current = state.lorebooks.get(id).await.ok_or(LorebookError::NotFound)?;
    if let Err(conflict) = if_match.check(&*current) {
        return Ok(conflict);
    }
    state.lorebooks.update(id, book).await?;
    state.notify(Resource::Lorebooks);
    Ok(versioned(&*state.lorebooks.get(id).await.ok_or(LorebookError::NotFound)?))
}

async fn remove(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state.lorebooks.delete(id).await?;
    state.notify(Resource::Lorebooks);
    Ok(StatusCode::NO_CONTENT)
}

async fn export(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let book = state.lorebooks.get(id).await.ok_or(LorebookError::NotFound)?;
    download(&book, &book_name(&book))
}

/// `book` as a lorebook file named after `name`.
pub fn download(book: &Lorebook, name: &str) -> ApiResult<Response> {
    let stem: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let disposition = format!("attachment; filename=\"{stem}.lorebook.json\"");
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("application/json")),
            (header::CONTENT_DISPOSITION, HeaderValue::from_str(&disposition).map_err(anyhow::Error::from)?),
        ],
        to_lorebook_file(book),
    )
        .into_response())
}
