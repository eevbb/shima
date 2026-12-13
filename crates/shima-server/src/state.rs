use std::sync::Arc;

use tokio::sync::watch;

use crate::config::Config;
use crate::sessions::SessionStore;
use crate::storage::DataDir;
use crate::users::UserStore;

#[derive(Clone)]
pub struct AppState(Arc<Inner>);

pub struct Inner {
    pub config: Config,
    #[expect(dead_code, reason = "used once characters and chats are stored (P1)")]
    pub data: DataDir,
    pub users: UserStore,
    pub sessions: SessionStore,
    /// Flips to `true` when the server is shutting down, so long-lived
    /// connections (WebSockets) can close instead of blocking shutdown.
    pub shutdown: watch::Receiver<bool>,
}

impl AppState {
    pub fn new(inner: Inner) -> Self {
        Self(Arc::new(inner))
    }
}

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}
