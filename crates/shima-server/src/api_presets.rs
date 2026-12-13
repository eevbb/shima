//! `/api/presets`: completion presets. Importing is creating from a JSON
//! file; exporting is downloading one.

use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use shima_protocol::presets::Preset;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{ApiErr, ApiResult};
use crate::presets::PresetError;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/{id}", get(get_one).put(update).delete(remove))
        .route("/{id}/export", get(export))
}

impl From<PresetError> for ApiErr {
    fn from(err: PresetError) -> Self {
        match err {
            PresetError::Invalid(message) => ApiErr::bad_request(message),
            PresetError::NotFound => ApiErr::new(StatusCode::NOT_FOUND, "no such preset"),
            PresetError::Io(e) => e.into(),
        }
    }
}

async fn list(AuthUser(_): AuthUser, State(state): State<AppState>) -> Json<Vec<Preset>> {
    Json(state.presets.list().await)
}

async fn get_one(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<Preset>> {
    Ok(Json((*state.presets.get(id).await.ok_or(PresetError::NotFound)?).clone()))
}

async fn create(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Json(preset): Json<Preset>,
) -> ApiResult<Json<Preset>> {
    let preset = state.presets.create(preset).await?;
    state.notify(Resource::Presets);
    Ok(Json(preset))
}

async fn update(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(preset): Json<Preset>,
) -> ApiResult<Json<Preset>> {
    let preset = state.presets.update(id, preset).await?;
    state.notify(Resource::Presets);
    Ok(Json(preset))
}

async fn remove(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state.presets.delete(id).await?;
    state.notify(Resource::Presets);
    Ok(StatusCode::NO_CONTENT)
}

async fn export(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let preset = state.presets.get(id).await.ok_or(PresetError::NotFound)?;
    let stem: String =
        preset.name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let disposition = format!("attachment; filename=\"{stem}.preset.json\"");
    let body = serde_json::to_vec_pretty(&*preset).map_err(anyhow::Error::from)?;
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("application/json")),
            (header::CONTENT_DISPOSITION, HeaderValue::from_str(&disposition).map_err(anyhow::Error::from)?),
        ],
        body,
    )
        .into_response())
}
