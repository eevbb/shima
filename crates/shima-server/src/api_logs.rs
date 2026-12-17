//! `/api/logs`: your requests to providers and their responses (logs.rs).

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use shima_protocol::logs::{LogEntry, LogResponse, LogSummary};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{ApiErr, ApiResult};
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list).delete(clear))
        .route("/{id}", get(get_one))
        .route("/{id}/response", get(response))
}

fn gone() -> ApiErr {
    ApiErr::new(StatusCode::NOT_FOUND, "no such log: only the latest are kept, until shima restarts")
}

async fn list(AuthUser(user): AuthUser, State(state): State<AppState>) -> Json<Vec<LogSummary>> {
    Json(state.logs.list(user.id))
}

async fn get_one(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<LogEntry>> {
    Ok(Json(state.logs.get(user.id, id).ok_or_else(gone)?))
}

async fn response(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<LogResponse>> {
    Ok(Json(state.logs.response(user.id, id).ok_or_else(gone)?))
}

async fn clear(AuthUser(user): AuthUser, State(state): State<AppState>) -> StatusCode {
    state.logs.clear(user.id);
    StatusCode::NO_CONTENT
}
