//! `/api/connections`: manage AI provider connections and try them out.

use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use shima_core::Role;
use shima_protocol::UserInfo;
use shima_protocol::connections::{
    ConnectionInfo, ConnectionInput, KeyInfo, KeyInput, ModelInfo, ProbeModels, TestResult,
};
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use shima_providers::{ChatMessage, ChatRequest, Endpoint, ProviderError, ReplyOptions, Sampling, Wire};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::connections::StoreError;
use crate::error::{ApiErr, ApiResult};
use crate::logs::Target;
use crate::state::AppState;
use shima_protocol::logs::{LogState, LogWhat};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/probe-models", post(probe_models))
        .route("/probe-test", post(probe_test))
        .route("/{id}", put(update).delete(remove))
        .route("/{id}/models", post(models))
        .route("/{id}/model", put(set_model))
        .route("/{id}/test", post(test))
}

/// `/api/keys`: the keyring connections take their keys from.
pub fn key_routes() -> Router<AppState> {
    Router::new().route("/", get(keys).post(add_key)).route("/{id}", put(update_key).delete(delete_key))
}

async fn keys(AuthUser(user): AuthUser, State(state): State<AppState>) -> ApiResult<Json<Vec<KeyInfo>>> {
    require_admin(&user)?;
    Ok(Json(state.connections.keys().await))
}

async fn add_key(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Json(input): Json<KeyInput>,
) -> ApiResult<Json<KeyInfo>> {
    require_admin(&user)?;
    let key = state.connections.add_key(input).await?;
    state.notify(Resource::Connections);
    state.used(user.id, [(Used::Key, key.id)]).await;
    Ok(Json(key))
}

async fn update_key(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(input): Json<KeyInput>,
) -> ApiResult<Json<KeyInfo>> {
    require_admin(&user)?;
    let key = state.connections.update_key(id, input).await?;
    state.notify(Resource::Connections);
    Ok(Json(key))
}

async fn delete_key(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<()>> {
    require_admin(&user)?;
    state.connections.delete_key(id).await?;
    state.notify(Resource::Connections);
    Ok(Json(()))
}

impl From<StoreError> for ApiErr {
    fn from(err: StoreError) -> Self {
        match err {
            StoreError::Invalid(message) => ApiErr::bad_request(message),
            StoreError::NotFound => ApiErr::new(StatusCode::NOT_FOUND, "no such connection"),
            StoreError::NoSuchKey => {
                ApiErr::bad_request("that key isn't in the keyring (it may have been deleted)")
            }
            StoreError::Io(e) => e.into(),
        }
    }
}

impl From<ProviderError> for ApiErr {
    fn from(err: ProviderError) -> Self {
        let status = match err {
            ProviderError::Config(_) => StatusCode::BAD_REQUEST,
            _ => StatusCode::BAD_GATEWAY,
        };
        ApiErr::new(status, err.to_string())
    }
}

/// Connections hold paid credentials, so changing or using them is admin-only.
fn require_admin(user: &UserInfo) -> ApiResult<()> {
    if user.is_admin { Ok(()) } else { Err(ApiErr::forbidden("only admins can manage connections")) }
}

async fn list(AuthUser(_): AuthUser, State(state): State<AppState>) -> Json<Vec<ConnectionInfo>> {
    Json(state.connections.list().await)
}

async fn create(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Json(input): Json<ConnectionInput>,
) -> ApiResult<Json<ConnectionInfo>> {
    require_admin(&user)?;
    let info = state.connections.create(input).await?;
    state.notify(Resource::Connections);
    state.used(user.id, [(Used::Connection, info.id)]).await;
    Ok(Json(info))
}

async fn update(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(input): Json<ConnectionInput>,
) -> ApiResult<Json<ConnectionInfo>> {
    require_admin(&user)?;
    let info = state.connections.update(id, input).await?;
    state.notify(Resource::Connections);
    Ok(Json(info))
}

async fn set_model(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(model): Json<String>,
) -> ApiResult<Json<ConnectionInfo>> {
    require_admin(&user)?;
    let info = state.connections.set_model(id, &model).await?;
    state.notify(Resource::Connections);
    Ok(Json(info))
}

async fn remove(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<()>> {
    require_admin(&user)?;
    state.connections.delete(id).await?;
    state.notify(Resource::Connections);
    Ok(Json(()))
}

#[derive(Deserialize)]
struct ModelsQuery {
    /// Ask the provider again instead of using the list fetched before.
    #[serde(default)]
    refresh: bool,
}

/// The models the connection's provider lists (fetched once, then kept).
async fn models(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(query): Query<ModelsQuery>,
) -> ApiResult<Json<Vec<ModelInfo>>> {
    require_admin(&user)?;
    let (endpoint, _) = state.connections.endpoint(id).await?;
    Ok(Json(state.models.get(&state.http, endpoint, query.refresh).await?))
}

async fn probe_models(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Json(probe): Json<ProbeModels>,
) -> ApiResult<Json<Vec<ModelInfo>>> {
    require_admin(&user)?;
    let endpoint = state.connections.probe_endpoint(probe.input).await?;
    Ok(Json(state.models.get(&state.http, endpoint, probe.refresh).await?))
}

/// Try a saved connection.
async fn test(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<TestResult>> {
    require_admin(&user)?;
    let (endpoint, model) = state.connections.endpoint(id).await?;
    let name =
        state.connections.list().await.into_iter().find(|c| c.id == id).map(|c| c.name).unwrap_or_default();
    try_endpoint(&state, &user, &name, &endpoint, model).await
}

/// Try a connection's unsaved settings, as they are in its editor.
async fn probe_test(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Json(input): Json<ConnectionInput>,
) -> ApiResult<Json<TestResult>> {
    require_admin(&user)?;
    let model = input.model.trim().to_owned();
    let name = input.name.trim().to_owned();
    let endpoint = state.connections.probe_endpoint(input).await?;
    try_endpoint(&state, &user, &name, &endpoint, model).await
}

/// Send a tiny real request and report what came back.
async fn try_endpoint(
    state: &AppState,
    user: &UserInfo,
    name: &str,
    endpoint: &Endpoint,
    model: String,
) -> ApiResult<Json<TestResult>> {
    if model.is_empty() {
        return Err(ApiErr::bad_request("choose a model for this connection first"));
    }
    let request = ChatRequest {
        model,
        messages: vec![
            ChatMessage { role: Role::System, content: "This is a connection test.".into() },
            ChatMessage { role: Role::User, content: "Reply with one short, friendly sentence.".into() },
        ],
        sampling: Sampling { max_tokens: Some(1024), ..Sampling::default() },
        options: ReplyOptions::default(),
    };
    let started = Instant::now();
    let target = Target { connection: name, provider: endpoint.provider, model: &request.model };
    let log = state.logs.start(user.id, LogWhat::ConnectionTest, &target);
    let mut ignore = |_| {};
    let mut tap = |wire: Wire<'_>| state.logs.tap(log, wire);
    let generation = shima_providers::stream_chat(&state.http, endpoint, &request, &mut ignore, &mut tap);
    let result = tokio::time::timeout(Duration::from_secs(120), generation).await;
    state.logs.finish(
        log,
        match &result {
            Ok(Ok(_)) => LogState::Done,
            Ok(Err(e)) => LogState::Failed { error: e.to_string() },
            Err(_) => LogState::Failed { error: "timed out".into() },
        },
    );
    let completion = result.map_err(|_| {
        ApiErr::new(StatusCode::GATEWAY_TIMEOUT, "the provider didn't finish within 2 minutes")
    })??;
    Ok(Json(TestResult {
        reply: completion.text,
        reasoning: completion.reasoning,
        finish_reason: completion.finish_reason,
        usage: completion.usage,
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    }))
}
