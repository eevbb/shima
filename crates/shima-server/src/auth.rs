//! Login, first-run setup and the `AuthUser` extractor.

use std::net::SocketAddr;
use std::time::Duration;

use axum::extract::{ConnectInfo, FromRequestParts, State};
use axum::http::{HeaderMap, HeaderValue, header, request::Parts};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use shima_protocol::UserInfo;
use shima_protocol::auth::{AuthStatus, Credentials};

use crate::error::{ApiErr, ApiResult};
use crate::sessions::COOKIE_NAME;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/status", get(status))
        .route("/setup", post(setup))
        .route("/login", post(login))
        .route("/logout", post(logout))
}

/// The logged-in user. Using this as a handler argument makes the route require login.
pub struct AuthUser(pub UserInfo);

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiErr;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, ApiErr> {
        current_user(&parts.headers, state).await.map(AuthUser).ok_or_else(ApiErr::unauthorized)
    }
}

async fn current_user(headers: &HeaderMap, state: &AppState) -> Option<UserInfo> {
    let token = session_token(headers)?;
    let user_id = state.sessions.lookup(token).await?;
    state.users.get(user_id).await
}

fn session_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE_NAME)
        .map(|(_, value)| value)
}

fn session_cookie(token: &str, max_age_secs: i64) -> HeaderValue {
    // Not `Secure`: shima is usually reached over plain HTTP on a LAN.
    // SameSite=Lax keeps cross-site POSTs and WebSocket connects from carrying it.
    HeaderValue::from_str(&format!(
        "{COOKIE_NAME}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age_secs}"
    ))
    .expect("cookie is ASCII")
}

async fn status(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Json<AuthStatus> {
    Json(AuthStatus {
        setup_required: state.users.is_empty().await,
        setup_allowed: peer.ip().is_loopback(),
        user: current_user(&headers, &state).await,
        server_version: env!("CARGO_PKG_VERSION").to_owned(),
    })
}

async fn start_session(state: &AppState, user: UserInfo) -> ApiResult<Response> {
    let token = state.sessions.create(user.id).await?;
    let cookie = session_cookie(&token, state.sessions.lifetime_secs());
    Ok(([(header::SET_COOKIE, cookie)], Json(user)).into_response())
}

/// Create the first (admin) account. Only allowed from this PC and only once.
async fn setup(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(creds): Json<Credentials>,
) -> ApiResult<Response> {
    if !peer.ip().is_loopback() {
        return Err(ApiErr::forbidden("the first account must be created on the PC running shima"));
    }
    let user = state
        .users
        .create(creds.username.trim(), &creds.password, true, true)
        .await
        .map_err(|e| ApiErr::bad_request(e.to_string()))?;
    tracing::info!("created admin account {:?}", user.username);
    state.settings.ensure_persona(user.id, &user.username).await?;
    start_session(&state, user).await
}

async fn login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Json(creds): Json<Credentials>,
) -> ApiResult<Response> {
    if let Some(user) = state.users.verify(creds.username.trim(), &creds.password).await {
        tracing::info!("{:?} logged in from {}", user.username, peer.ip());
        start_session(&state, user).await
    } else {
        tracing::warn!("failed login for {:?} from {}", creds.username, peer.ip());
        // Slow down password guessing.
        tokio::time::sleep(Duration::from_millis(750)).await;
        Err(ApiErr::new(axum::http::StatusCode::UNAUTHORIZED, "wrong username or password"))
    }
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(token) = session_token(&headers) {
        state.sessions.revoke(token).await?;
    }
    Ok(([(header::SET_COOKIE, session_cookie("", 0))], Json(())).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_session_cookie_among_others() {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_static("a=1; shima_session=abc ; b=2"));
        assert_eq!(session_token(&headers), Some("abc"));
        headers.insert(header::COOKIE, HeaderValue::from_static("other=1"));
        assert_eq!(session_token(&headers), None);
    }
}
