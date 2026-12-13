//! `/api/settings`: the logged-in user's preferences.

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use shima_protocol::settings::UserSettings;
use shima_protocol::ws::Resource;

use crate::auth::AuthUser;
use crate::error::ApiResult;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new().route("/", get(get_settings).put(put_settings))
}

async fn get_settings(AuthUser(user): AuthUser, State(state): State<AppState>) -> Json<UserSettings> {
    Json(state.settings.get(user.id).await)
}

async fn put_settings(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Json(settings): Json<UserSettings>,
) -> ApiResult<Json<UserSettings>> {
    let saved = state.settings.set(user.id, settings).await?;
    state.notify(Resource::Settings);
    Ok(Json(saved))
}
