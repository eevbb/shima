//! `/api/themes`: the app's colors.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use shima_protocol::themes::Theme;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{ApiErr, ApiResult};
use crate::state::AppState;
use crate::themes::ThemeError;
use crate::versions::{IfMatch, versioned};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/{id}", get(get_one).put(update).delete(remove))
        .route("/built-in/{id}", axum::routing::post(restore))
}

impl From<ThemeError> for ApiErr {
    fn from(err: ThemeError) -> Self {
        match err {
            ThemeError::Invalid(message) => ApiErr::bad_request(message),
            ThemeError::NotFound => ApiErr::new(StatusCode::NOT_FOUND, "no such theme"),
            ThemeError::Io(e) => e.into(),
        }
    }
}

async fn list(AuthUser(_): AuthUser, State(state): State<AppState>) -> Json<Vec<Theme>> {
    Json(state.themes.list().await)
}

async fn get_one(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    Ok(versioned(&*state.themes.get(id).await.ok_or(ThemeError::NotFound)?))
}

async fn create(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Json(theme): Json<Theme>,
) -> ApiResult<Json<Theme>> {
    let theme = state.themes.create(theme).await?;
    state.notify(Resource::Themes);
    Ok(Json(theme))
}

async fn update(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    if_match: IfMatch,
    Json(theme): Json<Theme>,
) -> ApiResult<Response> {
    let _edit = state.edits.lock().await;
    let current = state.themes.get(id).await.ok_or(ThemeError::NotFound)?;
    if let Err(conflict) = if_match.check(&*current) {
        return Ok(conflict);
    }
    let theme = state.themes.update(id, theme).await?;
    state.notify(Resource::Themes);
    Ok(versioned(&theme))
}

/// Put a built-in theme back as it came.
async fn restore(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Theme>> {
    let _edit = state.edits.lock().await;
    let theme = state.themes.restore(id).await?;
    state.notify(Resource::Themes);
    Ok(Json(theme))
}

async fn remove(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state.themes.delete(id).await?;
    state.notify(Resource::Themes);
    Ok(StatusCode::NO_CONTENT)
}
