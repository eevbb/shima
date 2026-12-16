//! `/api/themes`: the routes every library has, and a theme's background
//! picture.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use shima_protocol::themes::Theme;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::characters::image_type;
use crate::error::{ApiErr, ApiResult};
use crate::library::LibraryError;
use crate::state::AppState;
use crate::storage;
use crate::users::now_ms;

const MAX_BACKGROUND_BYTES: usize = 32 * 1024 * 1024;
const BACKGROUND: &str = "background";

pub fn routes() -> Router<AppState> {
    crate::api_library::routes::<Theme>().route(
        "/{id}/background",
        get(background)
            .put(set_background)
            .delete(delete_background)
            .layer(DefaultBodyLimit::max(MAX_BACKGROUND_BYTES)),
    )
}

/// Cached for good: the URL carries the picture's version (`?v=`).
async fn background(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let none = || ApiErr::new(StatusCode::NOT_FOUND, "no picture");
    if state.themes.get(id).await.is_none_or(|t| t.background == 0) {
        return Err(none());
    }
    let bytes = tokio::fs::read(state.themes.file(id, BACKGROUND)).await.map_err(|_| none())?;
    let mime = image_type(&bytes).map_or("application/octet-stream", |(mime, _)| mime);
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(mime)),
            (header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=31536000, immutable")),
            (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        ],
        bytes,
    )
        .into_response())
}

async fn set_background(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> ApiResult<Json<Theme>> {
    if image_type(&body).is_none() {
        return Err(ApiErr::bad_request("That isn't a PNG, JPEG, WebP, GIF or AVIF image."));
    }
    let _edit = state.edits.lock().await;
    if state.themes.get(id).await.is_none() {
        return Err(LibraryError::NotFound("theme").into());
    }
    storage::write_atomic(&state.themes.file(id, BACKGROUND), body.to_vec()).await?;
    // A new version, so the browser's cached copy isn't used.
    let theme = state.themes.change(id, |t| t.background = t.background.max(now_ms()) + 1).await?;
    state.notify(Resource::Themes);
    Ok(Json(theme))
}

async fn delete_background(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Theme>> {
    let _edit = state.edits.lock().await;
    let theme = state.themes.change(id, |t| t.background = 0).await?;
    let _ = tokio::fs::remove_file(state.themes.file(id, BACKGROUND)).await;
    state.notify(Resource::Themes);
    Ok(Json(theme))
}
