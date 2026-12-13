//! Per-user settings (`data/settings.json`).

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use shima_protocol::UserId;
use shima_protocol::settings::UserSettings;
use tokio::sync::RwLock;

use crate::storage;

#[derive(Debug, Default, Serialize, Deserialize)]
struct SettingsFile {
    users: HashMap<UserId, UserSettings>,
}

pub struct SettingsStore {
    path: PathBuf,
    file: RwLock<SettingsFile>,
}

impl SettingsStore {
    pub fn load(path: PathBuf) -> anyhow::Result<Self> {
        let file = storage::read_json_or_default(&path)?;
        Ok(Self { path, file: RwLock::new(file) })
    }

    pub async fn get(&self, user: UserId) -> UserSettings {
        self.file.read().await.users.get(&user).cloned().unwrap_or_default()
    }

    pub async fn set(&self, user: UserId, mut settings: UserSettings) -> anyhow::Result<UserSettings> {
        settings.display_name = settings.display_name.trim().chars().take(80).collect();
        settings.context_tokens = settings.context_tokens.clamp(512, 10_000_000);
        settings.max_tokens = settings.max_tokens.clamp(16, settings.context_tokens / 2);
        settings.temperature = settings.temperature.filter(|t| t.is_finite()).map(|t| t.clamp(0.0, 2.0));
        let mut file = self.file.write().await;
        file.users.insert(user, settings.clone());
        storage::write_json(&self.path, &*file).await?;
        Ok(settings)
    }
}
