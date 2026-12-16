//! When each user last used their personas, presets, connections,
//! lorebooks, keys and regexes (`data/usage.json`), so lists show the latest first.
//!
//! Kept apart from the things themselves: using a preset isn't a change
//! to it, so it mustn't bump its version under an open editor.
//!
//! What counts as using something: creating it, choosing it (as a default,
//! for a character or a chat, as a message's author, adding a lorebook
//! somewhere, adding a regex somewhere), and writing a reply with it (connection, its key, preset,
//! persona).

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use shima_protocol::UserId;
use shima_protocol::regexes::RegexUse;
use shima_protocol::settings::UserSettings;
use shima_protocol::usage::{LastUsed, Used};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::storage;

#[derive(Debug, Default, Serialize, Deserialize)]
struct UsageFile {
    users: HashMap<UserId, LastUsed>,
}

pub struct UsageStore {
    path: PathBuf,
    file: RwLock<UsageFile>,
}

impl UsageStore {
    pub fn load(path: PathBuf) -> anyhow::Result<Self> {
        Ok(Self { file: RwLock::new(storage::read_json_or_default(&path)?), path })
    }

    pub async fn get(&self, user: UserId) -> LastUsed {
        self.file.read().await.users.get(&user).cloned().unwrap_or_default()
    }

    /// Marks `items` as used now by `user`.
    pub async fn touch(&self, user: UserId, items: &[(Used, Uuid)]) -> anyhow::Result<()> {
        let now = crate::users::now_ms();
        let mut file = self.file.write().await;
        let last = file.users.entry(user).or_default();
        for (kind, id) in items {
            // Never backwards (if the clock is set back).
            let at = last.of_mut(*kind).entry(*id).or_insert(0);
            *at = (*at).max(now);
        }
        storage::write_json(&self.path, &*file).await
    }
}

/// What a change of settings chose: personas made or made the default, the
/// default connection and preset, and lorebooks made global.
pub fn chosen_in_settings(old: &UserSettings, new: &UserSettings) -> Vec<(Used, Uuid)> {
    let mut used: Vec<(Used, Uuid)> = new
        .personas
        .iter()
        .filter(|p| !old.personas.iter().any(|o| o.id == p.id))
        .map(|p| (Used::Persona, p.id))
        .collect();
    let mut changed = |kind, old: Option<Uuid>, new: Option<Uuid>| {
        if let Some(id) = new.filter(|n| old != Some(*n)) {
            used.push((kind, id));
        }
    };
    changed(Used::Persona, old.persona_id, new.persona_id);
    changed(Used::Connection, old.connection_id, new.connection_id);
    changed(Used::Preset, old.preset_id, new.preset_id);
    used.extend(
        new.lorebook_ids.iter().filter(|id| !old.lorebook_ids.contains(id)).map(|id| (Used::Lorebook, *id)),
    );
    used.extend(regexes_added(&old.regexes, &new.regexes));
    used
}

/// Scripts newly added to a list of them.
pub fn regexes_added(old: &[RegexUse], new: &[RegexUse]) -> Vec<(Used, Uuid)> {
    new.iter().filter(|n| !old.iter().any(|o| o.id == n.id)).map(|n| (Used::Regex, n.id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use shima_protocol::settings::Persona;

    #[test]
    fn settings_changes_choose_things() {
        let p = |n| Persona { id: Uuid::from_u128(n), ..Persona::default() };
        let old = UserSettings {
            personas: vec![p(1)],
            persona_id: Some(Uuid::from_u128(1)),
            preset_id: Some(Uuid::from_u128(10)),
            lorebook_ids: vec![Uuid::from_u128(20)],
            ..UserSettings::default()
        };
        let new = UserSettings {
            personas: vec![p(1), p(2)],
            connection_id: Some(Uuid::from_u128(30)),
            lorebook_ids: vec![Uuid::from_u128(20), Uuid::from_u128(21)],
            ..old.clone()
        };
        assert_eq!(
            chosen_in_settings(&old, &new),
            vec![
                (Used::Persona, Uuid::from_u128(2)),
                (Used::Connection, Uuid::from_u128(30)),
                (Used::Lorebook, Uuid::from_u128(21)),
            ]
        );
        assert!(chosen_in_settings(&new, &new).is_empty(), "nothing chosen when nothing changed");
    }

    #[tokio::test]
    async fn touched_things_are_kept() {
        let dir = std::env::temp_dir().join(format!("shima-usage-{}", Uuid::new_v4()));
        let path = dir.join("usage.json");
        let user = UserId::from_u128(1);
        let store = UsageStore::load(path.clone()).unwrap();
        store.touch(user, &[(Used::Preset, Uuid::from_u128(5))]).await.unwrap();
        let again = UsageStore::load(path).unwrap();
        assert!(again.get(user).await.at(Used::Preset, Uuid::from_u128(5)) > 0);
        assert_eq!(again.get(UserId::from_u128(2)).await, LastUsed::default());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
