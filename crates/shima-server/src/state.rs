use std::sync::Arc;

use shima_protocol::ws::Resource;
use tokio::sync::{broadcast, watch};

use crate::characters::CharacterStore;
use crate::chats::ChatHub;
use crate::config::Config;
use crate::connections::ConnectionStore;
use crate::lorebooks::LorebookStore;
use crate::presets::PresetStore;
use crate::sessions::SessionStore;
use crate::settings::SettingsStore;
use crate::users::UserStore;

#[derive(Clone)]
pub struct AppState(Arc<Inner>);

pub struct Inner {
    pub config: Config,
    pub users: UserStore,
    pub sessions: SessionStore,
    pub connections: ConnectionStore,
    pub characters: CharacterStore,
    pub settings: SettingsStore,
    pub presets: PresetStore,
    pub lorebooks: LorebookStore,
    pub chats: ChatHub,
    /// Checks and applies saves of versioned things one at a time.
    pub edits: crate::versions::EditLock,
    /// The models each provider lists, fetched once.
    pub models: crate::model_cache::ModelCache,
    /// Shared HTTP client for provider requests (connection pooling).
    pub http: shima_providers::reqwest::Client,
    /// Tells every WebSocket when a list (characters, chats...) changed.
    pub changes: broadcast::Sender<Resource>,
    /// Flips to `true` when the server is shutting down, so long-lived
    /// connections (WebSockets) can close instead of blocking shutdown.
    pub shutdown: watch::Receiver<bool>,
}

impl AppState {
    pub fn new(inner: Inner) -> Self {
        Self(Arc::new(inner))
    }

    /// Let open tabs know they should refresh a list.
    pub fn notify(&self, resource: Resource) {
        let _ = self.changes.send(resource);
    }
}

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}
