//! REST calls to the shima server. Errors are user-facing strings.

use gloo_net::http::{Request, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use shima_protocol::UserInfo;
use shima_protocol::auth::{ApiError, AuthStatus, Credentials};
use shima_protocol::connections::{ConnectionInfo, ConnectionInput, ModelInfo, ProbeModels, TestResult};
use uuid::Uuid;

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

async fn put_json<B: Serialize, T: DeserializeOwned>(url: &str, body: &B) -> Result<T, String> {
    let req = Request::put(url).json(body).map_err(|e| e.to_string())?;
    decode(req.send().await.map_err(network_error)?).await
}

async fn delete(url: &str) -> Result<(), String> {
    decode(Request::delete(url).send().await.map_err(network_error)?).await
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

pub async fn list_connections() -> Result<Vec<ConnectionInfo>, String> {
    get_json("/api/connections").await
}

pub async fn create_connection(input: &ConnectionInput) -> Result<ConnectionInfo, String> {
    post_json("/api/connections", input).await
}

pub async fn update_connection(id: Uuid, input: &ConnectionInput) -> Result<ConnectionInfo, String> {
    put_json(&format!("/api/connections/{id}"), input).await
}

pub async fn delete_connection(id: Uuid) -> Result<(), String> {
    delete(&format!("/api/connections/{id}")).await
}

pub async fn probe_models(probe: &ProbeModels) -> Result<Vec<ModelInfo>, String> {
    post_json("/api/connections/probe-models", probe).await
}

pub async fn test_connection(id: Uuid) -> Result<TestResult, String> {
    post_json(&format!("/api/connections/{id}/test"), &()).await
}
