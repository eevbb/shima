//! `/api/regexes`: regex scripts. Import takes SillyTavern's files (one
//! script or a list) and shima's own; export writes SillyTavern's.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::Value;
use shima_core::sillytavern;
use shima_protocol::regexes::RegexScript;
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{ApiErr, ApiResult};
use crate::regexes::RegexError;
use crate::state::AppState;
use crate::versions::{IfMatch, versioned};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/import", post(import))
        .route("/export", get(export_all))
        .route("/{id}", get(get_one).put(update).delete(remove))
        .route("/{id}/export", get(export))
}

impl From<RegexError> for ApiErr {
    fn from(err: RegexError) -> Self {
        match err {
            RegexError::Invalid(message) => ApiErr::bad_request(message),
            RegexError::NotFound => ApiErr::new(StatusCode::NOT_FOUND, "no such regex"),
            RegexError::Io(e) => e.into(),
        }
    }
}

async fn list(AuthUser(_): AuthUser, State(state): State<AppState>) -> Json<Vec<RegexScript>> {
    Json(state.regexes.list().await)
}

async fn get_one(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    Ok(versioned(&*state.regexes.get(id).await.ok_or(RegexError::NotFound)?))
}

async fn create(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Json(script): Json<RegexScript>,
) -> ApiResult<Json<RegexScript>> {
    let script = state.regexes.create(script).await?;
    state.notify(Resource::Regexes);
    state.used(user.id, [(Used::Regex, script.id)]).await;
    Ok(Json(script))
}

/// The body is a SillyTavern regex file (one script, or a list) or shima's
/// own scripts (one, or a list). Returns the scripts made.
async fn import(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    body: Bytes,
) -> ApiResult<Json<Vec<RegexScript>>> {
    let value: Value =
        serde_json::from_slice(&body).map_err(|e| ApiErr::bad_request(format!("not valid JSON: {e}")))?;
    let scripts = if sillytavern::is_regex(&value) {
        sillytavern::regexes(&value).map_err(|e| ApiErr::bad_request(e.to_string()))?
    } else {
        let list = if value.is_array() { value } else { Value::Array(vec![value]) };
        serde_json::from_value::<Vec<RegexScript>>(list).map_err(|_| {
            ApiErr::bad_request("not a regex: expected SillyTavern regex scripts or shima's own")
        })?
    };
    let mut made = Vec::with_capacity(scripts.len());
    for script in scripts {
        made.push(state.regexes.create(script).await?);
    }
    state.notify(Resource::Regexes);
    state.used(user.id, made.iter().map(|s| (Used::Regex, s.id))).await;
    Ok(Json(made))
}

async fn update(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    if_match: IfMatch,
    Json(script): Json<RegexScript>,
) -> ApiResult<Response> {
    let _edit = state.edits.lock().await;
    let current = state.regexes.get(id).await.ok_or(RegexError::NotFound)?;
    if let Err(conflict) = if_match.check(&*current) {
        return Ok(conflict);
    }
    let script = state.regexes.update(id, script).await?;
    state.notify(Resource::Regexes);
    Ok(versioned(&script))
}

async fn remove(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state.regexes.delete(id).await?;
    state.notify(Resource::Regexes);
    Ok(StatusCode::NO_CONTENT)
}

fn download(body: &Value, stem: &str) -> ApiResult<Response> {
    let stem: String =
        stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let disposition = format!("attachment; filename=\"{stem}.json\"");
    let body = serde_json::to_vec_pretty(body).map_err(anyhow::Error::from)?;
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("application/json")),
            (header::CONTENT_DISPOSITION, HeaderValue::from_str(&disposition).map_err(anyhow::Error::from)?),
        ],
        body,
    )
        .into_response())
}

/// One script, as SillyTavern writes it.
async fn export(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let script = state.regexes.get(id).await.ok_or(RegexError::NotFound)?;
    download(&sillytavern::regex_export(&script), &format!("regex-{}", script.name))
}

/// Every script, as a list SillyTavern can import.
async fn export_all(AuthUser(_): AuthUser, State(state): State<AppState>) -> ApiResult<Response> {
    let all: Vec<Value> = state.regexes.list().await.iter().map(sillytavern::regex_export).collect();
    download(&Value::Array(all), "regexes")
}
