//! Per-user settings (`data/settings.json`) and persona pictures
//! (`data/personas/<id>`).

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use shima_protocol::UserId;
use shima_protocol::settings::{Persona, UserSettings};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::storage;

const MAX_NAME: usize = 80;
const MAX_DESCRIPTION: usize = 20_000;

#[derive(Debug, Default, Serialize, Deserialize)]
struct SettingsFile {
    users: HashMap<UserId, UserSettings>,
}

pub struct SettingsStore {
    path: PathBuf,
    avatars: PathBuf,
    file: RwLock<SettingsFile>,
}

impl SettingsStore {
    pub fn load(path: PathBuf, avatars: PathBuf) -> anyhow::Result<Self> {
        let file = storage::read_json_or_default(&path)?;
        Ok(Self { path, avatars, file: RwLock::new(file) })
    }

    pub async fn get(&self, user: UserId) -> UserSettings {
        self.file.read().await.users.get(&user).cloned().unwrap_or_default()
    }

    pub async fn set(&self, user: UserId, settings: UserSettings) -> anyhow::Result<UserSettings> {
        let mut file = self.file.write().await;
        let old = file.users.get(&user).cloned().unwrap_or_default();
        let settings = clean(settings, &old);
        file.users.insert(user, settings.clone());
        storage::write_json(&self.path, &*file).await?;
        drop(file);
        // Pictures of deleted personas.
        for gone in old.personas.iter().filter(|p| !settings.personas.iter().any(|n| n.id == p.id)) {
            let _ = tokio::fs::remove_file(self.avatars.join(gone.id.to_string())).await;
        }
        Ok(settings)
    }

    /// Give `user` a persona named `name`, made the default, if they have
    /// none: every account has at least one.
    pub async fn ensure_persona(&self, user: UserId, name: &str) -> anyhow::Result<()> {
        let mut file = self.file.write().await;
        let settings = file.users.entry(user).or_default();
        if !settings.personas.is_empty() {
            return Ok(());
        }
        let persona = Persona { id: Uuid::new_v4(), name: name.to_owned(), ..Persona::default() };
        settings.persona_id = Some(persona.id);
        settings.personas.push(persona);
        storage::write_json(&self.path, &*file).await
    }

    /// A persona's picture, if `user` has that persona and it has one.
    pub async fn avatar(&self, user: UserId, persona: Uuid) -> Option<Vec<u8>> {
        let has = self.get(user).await.personas.iter().any(|p| p.id == persona && p.avatar != 0);
        if !has {
            return None;
        }
        tokio::fs::read(self.avatars.join(persona.to_string())).await.ok()
    }

    /// Replace (or with `None`, remove) a persona's picture. `false` if the
    /// user has no such persona.
    pub async fn set_avatar(
        &self,
        user: UserId,
        persona: Uuid,
        image: Option<Vec<u8>>,
    ) -> anyhow::Result<bool> {
        let mut file = self.file.write().await;
        let Some(p) = file.users.get_mut(&user).and_then(|s| s.personas.iter_mut().find(|p| p.id == persona))
        else {
            return Ok(false);
        };
        let path = self.avatars.join(persona.to_string());
        if let Some(image) = image {
            tokio::fs::create_dir_all(&self.avatars).await?;
            storage::write_atomic(&path, image).await?;
            // A new version, so the browser's cached copy isn't used.
            p.avatar = p.avatar.max(crate::users::now_ms()) + 1;
        } else {
            let _ = tokio::fs::remove_file(&path).await;
            p.avatar = 0;
        }
        storage::write_json(&self.path, &*file).await?;
        Ok(true)
    }
}

/// Settings as sent by a client, made valid: ids unique and present,
/// lengths bounded, and picture versions kept from what's stored (only the
/// avatar endpoints change those).
fn clean(mut s: UserSettings, old: &UserSettings) -> UserSettings {
    let mut seen = Vec::new();
    for p in &mut s.personas {
        if p.id.is_nil() || seen.contains(&p.id) {
            p.id = Uuid::new_v4();
        }
        seen.push(p.id);
        p.name = p.name.trim().chars().take(MAX_NAME).collect();
        p.description = p.description.chars().take(MAX_DESCRIPTION).collect();
        p.avatar = old.personas.iter().find(|o| o.id == p.id).map_or(0, |o| o.avatar);
    }
    if s.persona_id.is_some_and(|id| !seen.contains(&id)) {
        s.persona_id = None;
    }
    s.reply_sound.volume = s.reply_sound.volume.min(100);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personas_are_cleaned() {
        let old = UserSettings {
            personas: vec![Persona { id: Uuid::from_u128(5), avatar: 42, ..Persona::default() }],
            ..UserSettings::default()
        };
        let sent = UserSettings {
            personas: vec![
                Persona { id: Uuid::from_u128(5), name: "  Mo  ".into(), avatar: 999, ..Persona::default() },
                Persona { id: Uuid::nil(), name: "New".into(), avatar: 7, ..Persona::default() },
                Persona { id: Uuid::from_u128(5), name: "Dup".into(), ..Persona::default() },
            ],
            persona_id: Some(Uuid::from_u128(77)),
            ..UserSettings::default()
        };
        let s = clean(sent, &old);
        assert_eq!(s.personas[0].name, "Mo");
        assert_eq!(s.personas[0].avatar, 42, "the client can't set picture versions");
        assert_eq!(s.personas[1].avatar, 0);
        assert!(!s.personas[1].id.is_nil());
        assert_ne!(s.personas[2].id, Uuid::from_u128(5), "duplicate ids are replaced");
        assert_eq!(s.persona_id, None, "an unknown default is dropped");
    }

    #[tokio::test]
    async fn every_account_gets_a_persona() {
        let dir = std::env::temp_dir().join(format!("shima-settings-{}", Uuid::new_v4()));
        let store = SettingsStore::load(dir.join("settings.json"), dir.join("personas")).unwrap();
        let user = Uuid::from_u128(1);
        store.ensure_persona(user, "mo").await.unwrap();
        let s = store.get(user).await;
        assert_eq!(s.personas.len(), 1);
        assert_eq!(s.personas[0].name, "mo");
        assert_eq!(s.persona_id, Some(s.personas[0].id));
        store.ensure_persona(user, "other").await.unwrap();
        assert_eq!(store.get(user).await.personas.len(), 1, "only when there's none");
        let _ = std::fs::remove_dir_all(dir);
    }
}
