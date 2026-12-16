//! Rejects requests whose `Host` header isn't a name we expect.
//!
//! Defends against DNS rebinding: a malicious website pointing its own domain
//! at 127.0.0.1 would otherwise be "same-origin" with shima in the browser and
//! could, for example, create the first admin account before you do.

use std::net::IpAddr;

use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::state::AppState;

/// Strip the port from a `Host`/authority value: `host:8420`, `[::1]:8420`, `host`.
pub fn host_without_port(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[') {
        return rest.split_once(']').map_or(rest, |(h, _)| h);
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => authority,
    }
}

pub fn is_allowed_host(host: &str, extra: &[String]) -> bool {
    host.parse::<IpAddr>().is_ok()
        || host.eq_ignore_ascii_case("localhost")
        || extra.iter().any(|h| h.eq_ignore_ascii_case(host))
}

pub async fn check_host(State(state): State<AppState>, req: Request, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let host = host_without_port(host);
    if is_allowed_host(host, &state.config.server.allowed_hosts) {
        next.run(req).await
    } else {
        tracing::warn!("rejected request for unknown host {host:?}");
        let msg = format!(
            "shima does not recognize the host name {host:?}. \
             If you meant to use it, add it to server.allowed_hosts in config.toml."
        );
        (StatusCode::MISDIRECTED_REQUEST, msg).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ports() {
        assert_eq!(host_without_port("localhost:8420"), "localhost");
        assert_eq!(host_without_port("[::1]:8420"), "::1");
        assert_eq!(host_without_port("192.168.1.5"), "192.168.1.5");
        assert_eq!(host_without_port("mypc.local"), "mypc.local");
    }

    #[test]
    fn allows_ips_localhost_and_configured_names() {
        let extra = vec!["mypc.local".to_owned()];
        assert!(is_allowed_host("127.0.0.1", &extra));
        assert!(is_allowed_host("::1", &extra));
        assert!(is_allowed_host("LOCALHOST", &extra));
        assert!(is_allowed_host("MyPC.local", &extra));
        assert!(!is_allowed_host("evil.example.com", &extra));
        assert!(!is_allowed_host("", &extra));
    }
}
