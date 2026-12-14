//! Versions of editable things (presets, lorebooks, characters, settings),
//! so an editor saving an edit of an old version is told instead of
//! overwriting changes made elsewhere since.
//!
//! A version is a hash of the editable value, sent as the `ETag` header. A
//! save may send the version it edited as `If-Match`; if the value has
//! changed since, the save is refused with `409 Conflict` and the current
//! value (and its `ETag`), for the editor to merge its edit into and try
//! again. A save without `If-Match` always applies.

use std::hash::{DefaultHasher, Hasher};

use axum::Json;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use tokio::sync::{Mutex, MutexGuard};

/// The version of a value: a hash of its JSON, quoted as an `ETag` is.
pub fn etag<T: Serialize>(value: &T) -> String {
    let mut hasher = DefaultHasher::new();
    hasher.write(&serde_json::to_vec(value).unwrap_or_default());
    format!("\"{:016x}\"", hasher.finish())
}

/// `body` as JSON, with `version` as its `ETag`.
pub fn tagged<T: Serialize>(body: &T, version: &str) -> Response {
    let mut resp = Json(body).into_response();
    if let Ok(v) = HeaderValue::from_str(version) {
        resp.headers_mut().insert(header::ETAG, v);
    }
    resp
}

/// `value` as JSON, tagged with its own version.
pub fn versioned<T: Serialize>(value: &T) -> Response {
    tagged(value, &etag(value))
}

/// The version a save was edited from (its `If-Match` header), if it says.
pub struct IfMatch(Option<String>);

impl<S: Send + Sync> FromRequestParts<S> for IfMatch {
    type Rejection = std::convert::Infallible;

    fn from_request_parts(
        parts: &mut Parts,
        _: &S,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        let value = parts.headers.get(header::IF_MATCH).and_then(|v| v.to_str().ok()).map(str::to_owned);
        std::future::ready(Ok(Self(value)))
    }
}

impl IfMatch {
    /// `Err` (a 409 with `current`) if the save was edited from another
    /// version than `current`.
    pub fn check<T: Serialize>(&self, current: &T) -> Result<(), Response> {
        let Some(expected) = &self.0 else { return Ok(()) };
        let version = etag(current);
        if *expected == version || expected == "*" {
            Ok(())
        } else {
            let mut resp = tagged(current, &version);
            *resp.status_mut() = StatusCode::CONFLICT;
            Err(resp)
        }
    }
}

/// Saves of versioned things are checked and applied one at a time, so a
/// check can't pass for two saves of the same version.
#[derive(Default)]
pub struct EditLock(Mutex<()>);

impl EditLock {
    pub async fn lock(&self) -> MutexGuard<'_, ()> {
        self.0.lock().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_of_the_current_version_pass_and_old_ones_conflict() {
        let old = serde_json::json!({"name": "a"});
        let now = serde_json::json!({"name": "b"});
        assert!(IfMatch(None).check(&now).is_ok(), "no If-Match: always applies");
        assert!(IfMatch(Some(etag(&now))).check(&now).is_ok());
        let conflict = IfMatch(Some(etag(&old))).check(&now).unwrap_err();
        assert_eq!(conflict.status(), StatusCode::CONFLICT);
        assert_eq!(conflict.headers()[header::ETAG], etag(&now).as_str());
    }
}
