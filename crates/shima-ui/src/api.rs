//! REST calls to the shima server. Errors are user-facing strings.

use gloo_net::http::{Request, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use shima_protocol::UserInfo;
use shima_protocol::auth::{ApiError, AuthStatus, Credentials};

async fn decode<T: DeserializeOwned>(resp: Response) -> Result<T, String> {
    if resp.ok() {
        resp.json().await.map_err(|e| format!("unexpected response: {e}"))
    } else {
        let status = resp.status();
        Err(resp
            .json::<ApiError>()
            .await
            .map_or_else(|_| format!("server error (HTTP {status})"), |e| e.error))
    }
}

fn network_error(e: gloo_net::Error) -> String {
    format!("couldn't reach the shima server: {e}")
}

async fn get_json<T: DeserializeOwned>(url: &str) -> Result<T, String> {
    decode(Request::get(url).send().await.map_err(network_error)?).await
}

async fn post_json<B: Serialize, T: DeserializeOwned>(url: &str, body: &B) -> Result<T, String> {
    let req = Request::post(url).json(body).map_err(|e| e.to_string())?;
    decode(req.send().await.map_err(network_error)?).await
}

pub async fn auth_status() -> Result<AuthStatus, String> {
    get_json("/api/auth/status").await
}

pub async fn setup(creds: Credentials) -> Result<UserInfo, String> {
    post_json("/api/auth/setup", &creds).await
}

pub async fn login(creds: Credentials) -> Result<UserInfo, String> {
    post_json("/api/auth/login", &creds).await
}

pub async fn logout() -> Result<(), String> {
    post_json("/api/auth/logout", &()).await
}
