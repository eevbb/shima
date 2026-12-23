use std::sync::Arc;

use shima_protocol::UserId;
use shima_protocol::layouts::Layout;
use shima_protocol::themes::Theme;
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

use crate::characters::CharacterStore;
use crate::chats::ChatHub;
use crate::config::Config;
use crate::connections::ConnectionStore;
use crate::library::Library;
use crate::lorebooks::LorebookStore;
use crate::presets::PresetStore;
use crate::regexes::RegexStore;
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
    pub regexes: RegexStore,
    pub themes: Library<Theme>,
    pub layouts: Library<Layout>,
    pub usage: crate::usage::UsageStore,
    pub chats: ChatHub,
    pub imports: crate::st_import::Imports,
    /// Requests to providers and their responses, in memory.
    pub logs: crate::logs::LogStore,
    /// Checks and applies saves of versioned things one at a time.
    pub edits: crate::versions::EditLock,
    /// The models each provider lists, fetched once.
    pub models: crate::model_cache::ModelCache,
    /// Avatars made smaller.
    pub pictures: crate::pictures::Pictures,
    /// Shared HTTP client for provider requests (connection pooling).
    pub http: shima_providers::reqwest::Client,
    /// Tells every WebSocket when a list (characters, chats...) changed.
    pub changes: broadcast::Sender<Resource>,
    /// Messages for every tab of one user.
    pub to_user: broadcast::Sender<(UserId, shima_protocol::ws::ServerMsg)>,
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

    /// Marks `items` as just used by `user` (usage.rs); a connection's key
    /// is used with it. Failing to record it fails nothing else.
    pub async fn used(&self, user: UserId, items: impl IntoIterator<Item = (Used, Uuid)>) {
        let mut items: Vec<_> = items.into_iter().collect();
        if items.iter().any(|(kind, _)| *kind == Used::Connection) {
            let connections = self.connections.list().await;
            let keys = items
                .iter()
                .filter(|(kind, _)| *kind == Used::Connection)
                .filter_map(|(_, id)| connections.iter().find(|c| c.id == *id)?.key_id)
                .collect::<Vec<_>>();
            items.extend(keys.into_iter().map(|k| (Used::Key, k)));
        }
        if items.is_empty() {
            return;
        }
        match self.usage.touch(user, &items).await {
            Ok(()) => self.notify(Resource::Usage),
            Err(e) => tracing::warn!("couldn't record what was used: {e:#}"),
        }
    }
}

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}
