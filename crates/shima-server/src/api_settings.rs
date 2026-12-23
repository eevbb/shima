//! `/api/settings`: the logged-in user's preferences.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use axum::{Json, Router};
use shima_protocol::pictures::PictureBox;
use shima_protocol::settings::UserSettings;
use shima_protocol::usage::LastUsed;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::characters::image_type;
use crate::error::{ApiErr, ApiResult};
use crate::pictures;
use crate::state::AppState;
use crate::versions::{IfMatch, versioned};

const MAX_AVATAR_BYTES: usize = 16 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new().route("/", get(get_settings).put(put_settings))
}

/// `/api/personas/{id}/avatar`: a persona's picture.
pub fn persona_routes() -> Router<AppState> {
    Router::new().route(
        "/{id}/avatar",
        get(avatar).put(set_avatar).delete(delete_avatar).layer(DefaultBodyLimit::max(MAX_AVATAR_BYTES)),
    )
}

/// Cached for good: the URL carries the picture's version (`?v=`).
async fn avatar(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(shown): Query<PictureBox>,
) -> ApiResult<Response> {
    let missing = || ApiErr::new(StatusCode::NOT_FOUND, "no picture");
    let path = state.settings.avatar_path(user.id, id).await.ok_or_else(missing)?;
    let bytes = state.pictures.get(&path, shown).await.ok_or_else(missing)?;
    Ok(pictures::response(bytes, "private, max-age=31536000, immutable"))
}

async fn set_avatar(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> ApiResult<Json<UserSettings>> {
    if image_type(&body).is_none() {
        return Err(ApiErr::bad_request("That isn't a PNG, JPEG, WebP, GIF or AVIF image."));
    }
    if !state.settings.set_avatar(user.id, id, Some(body.to_vec())).await? {
        return Err(ApiErr::new(StatusCode::NOT_FOUND, "no such persona (save it first)"));
    }
    state.notify(Resource::Settings);
    Ok(Json(state.settings.get(user.id).await))
}

async fn delete_avatar(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<UserSettings>> {
    if !state.settings.set_avatar(user.id, id, None).await? {
        return Err(ApiErr::new(StatusCode::NOT_FOUND, "no such persona"));
    }
    state.notify(Resource::Settings);
    Ok(Json(state.settings.get(user.id).await))
}

async fn get_settings(AuthUser(user): AuthUser, State(state): State<AppState>) -> Response {
    versioned(&state.settings.get(user.id).await)
}

async fn put_settings(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    if_match: IfMatch,
    Json(settings): Json<UserSettings>,
) -> ApiResult<Response> {
    if settings.personas.is_empty() {
        return Err(ApiErr::bad_request("keep at least one persona"));
    }
    let _edit = state.edits.lock().await;
    if let Err(conflict) = if_match.check(&state.settings.get(user.id).await) {
        return Ok(conflict);
    }
    let old = state.settings.get(user.id).await;
    let saved = state.settings.set(user.id, settings).await?;
    state.notify(Resource::Settings);
    state.used(user.id, crate::usage::chosen_in_settings(&old, &saved)).await;
    Ok(versioned(&saved))
}

/// When each of the user's things was last used.
pub async fn usage(AuthUser(user): AuthUser, State(state): State<AppState>) -> Json<LastUsed> {
    Json(state.usage.get(user.id).await)
}
