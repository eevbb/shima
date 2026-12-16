//! `/api/presets`: completion presets. Importing is creating from a JSON
//! file; exporting is downloading one.

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use shima_protocol::presets::Preset;
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{ApiErr, ApiResult};
use crate::presets::PresetError;
use crate::state::AppState;
use crate::versions::{IfMatch, versioned};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/import", post(import))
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
) -> ApiResult<Response> {
    Ok(versioned(&*state.presets.get(id).await.ok_or(PresetError::NotFound)?))
}

async fn create(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Json(preset): Json<Preset>,
) -> ApiResult<Json<Preset>> {
    let preset = state.presets.create(preset).await?;
    state.notify(Resource::Presets);
    state.used(user.id, [(Used::Preset, preset.id)]).await;
    Ok(Json(preset))
}

#[derive(Deserialize)]
struct ImportQuery {
    filename: Option<String>,
}

/// The body is a preset file: shima's own export, or a SillyTavern Chat
/// Completion preset (named after the file).
async fn import(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Query(query): Query<ImportQuery>,
    body: Bytes,
) -> ApiResult<Json<Preset>> {
    use shima_core::sillytavern;
    let value: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| ApiErr::bad_request(format!("not valid JSON: {e}")))?;
    let name = sillytavern::name_from_file(query.filename.as_deref()).unwrap_or_else(|| "Imported".into());
    let preset = if sillytavern::is_preset(&value) {
        sillytavern::preset(&value, &name).map_err(|e| ApiErr::bad_request(e.to_string()))?
    } else {
        serde_json::from_value::<Preset>(value).map_err(|_| {
            ApiErr::bad_request(
                "not a preset: expected a shima preset or a SillyTavern Chat Completion preset",
            )
        })?
    };
    let preset = state.presets.create(preset).await?;
    state.notify(Resource::Presets);
    state.used(user.id, [(Used::Preset, preset.id)]).await;
    Ok(Json(preset))
}

async fn update(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    if_match: IfMatch,
    Json(preset): Json<Preset>,
) -> ApiResult<Response> {
    let _edit = state.edits.lock().await;
    let current = state.presets.get(id).await.ok_or(PresetError::NotFound)?;
    if let Err(conflict) = if_match.check(&*current) {
        return Ok(conflict);
    }
    let preset = state.presets.update(id, preset).await?;
    state.notify(Resource::Presets);
    state.used(user.id, crate::usage::regexes_added(&current.regexes, &preset.regexes)).await;
    Ok(versioned(&preset))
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
