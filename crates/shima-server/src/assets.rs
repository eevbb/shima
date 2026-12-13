//! Serves the Leptos UI. In release builds the files are compiled into the
//! binary; debug builds read `crates/shima-ui/dist` from disk on each request.

use axum::http::{StatusCode, Uri, header};
use axum::response::{Html, IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../shima-ui/dist"]
#[allow_missing = true]
struct UiAssets;

const NOT_BUILT: &str = "<!doctype html><title>shima</title>\
<p>The shima UI hasn't been built. Run <code>cargo xtask build</code> \
(or <code>cargo xtask run</code>) from the repository root.</p>";

pub async fn serve(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if let Some(file) = (!path.is_empty()).then(|| UiAssets::get(path)).flatten() {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        // Trunk puts a content hash in asset names, so they never go stale.
        return (
            [
                (header::CONTENT_TYPE, mime.as_ref().to_owned()),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable".to_owned()),
            ],
            file.data,
        )
            .into_response();
    }
    // Anything else is a client-side route: hand out the app shell.
    match UiAssets::get("index.html") {
        Some(index) => ([(header::CACHE_CONTROL, "no-cache")], Html(index.data)).into_response(),
        None => (StatusCode::SERVICE_UNAVAILABLE, Html(NOT_BUILT)).into_response(),
    }
}
