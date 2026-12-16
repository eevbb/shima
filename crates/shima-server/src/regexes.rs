//! Regex scripts: `data/regexes/<id>.json`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use shima_protocol::regexes::{RegexScript, RegexUse};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::storage;
use crate::users::now_ms;

pub struct RegexStore {
    dir: PathBuf,
    scripts: RwLock<HashMap<Uuid, Arc<RegexScript>>>,
}

#[derive(Debug, thiserror::Error)]
pub enum RegexError {
    #[error("{0}")]
    Invalid(String),
    #[error("no such regex")]
    NotFound,
    #[error(transparent)]
    Io(#[from] anyhow::Error),
}

/// Check a script and tidy it up. A pattern that doesn't compile is kept:
/// it may be half written, and it's skipped until it's fixed.
fn validate(mut s: RegexScript) -> Result<RegexScript, RegexError> {
    s.name = s.name.trim().to_owned();
    if s.name.is_empty() || s.name.chars().count() > 80 {
        return Err(RegexError::Invalid("give the regex a name (up to 80 characters)".into()));
    }
    if s.pattern.len() > 10_000 || s.replacement.len() > 100_000 {
        return Err(RegexError::Invalid("the pattern or replacement is too long".into()));
    }
    s.trim.retain(|t| !t.is_empty());
    s.trim.truncate(32);
    s.min_depth = s.min_depth.map(|d| d.min(100_000));
    s.max_depth = s.max_depth.map(|d| d.min(100_000));
    Ok(s)
}

/// A list of scripts in use without repeats, and without scripts that
/// don't exist (any more).
pub fn tidy_uses(uses: &mut Vec<RegexUse>, exists: impl Fn(Uuid) -> bool) {
    let mut seen = std::collections::HashSet::new();
    uses.retain(|u| exists(u.id) && seen.insert(u.id));
}

impl RegexStore {
    pub fn load(dir: PathBuf) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut scripts = HashMap::new();
        for item in std::fs::read_dir(&dir)? {
            let path = item?.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let parsed = std::fs::read(&path)
                .context("reading")
                .and_then(|b| serde_json::from_slice::<RegexScript>(&b).context("parsing"));
            match parsed {
                Ok(s) => {
                    scripts.insert(s.id, Arc::new(s));
                }
                Err(e) => tracing::warn!("skipping regex {}: {e:#}", path.display()),
            }
        }
        Ok(Self { dir, scripts: RwLock::new(scripts) })
    }

    pub async fn list(&self) -> Vec<RegexScript> {
        let mut list: Vec<RegexScript> = self.scripts.read().await.values().map(|s| (**s).clone()).collect();
        list.sort_by_key(|s| s.name.to_lowercase());
        list
    }

    pub async fn get(&self, id: Uuid) -> Option<Arc<RegexScript>> {
        self.scripts.read().await.get(&id).cloned()
    }

    /// The scripts switched on in `uses`, in order.
    /// The scripts `uses` names (that still exist), each with whether it's
    /// switched on.
    pub async fn used(&self, uses: &[RegexUse]) -> Vec<(RegexScript, bool)> {
        let scripts = self.scripts.read().await;
        uses.iter().filter_map(|u| scripts.get(&u.id).map(|s| ((**s).clone(), u.enabled))).collect()
    }

    pub async fn enabled(&self, uses: &[RegexUse]) -> Vec<RegexScript> {
        let scripts = self.scripts.read().await;
        uses.iter().filter(|u| u.enabled).filter_map(|u| scripts.get(&u.id)).map(|s| (**s).clone()).collect()
    }

    async fn save(&self, script: RegexScript) -> Result<RegexScript, RegexError> {
        storage::write_json(&self.dir.join(format!("{}.json", script.id)), &script).await?;
        self.scripts.write().await.insert(script.id, Arc::new(script.clone()));
        Ok(script)
    }

    pub async fn create(&self, script: RegexScript) -> Result<RegexScript, RegexError> {
        let mut script = validate(script)?;
        script.id = Uuid::new_v4();
        script.updated_at = now_ms();
        self.save(script).await
    }

    pub async fn update(&self, id: Uuid, script: RegexScript) -> Result<RegexScript, RegexError> {
        if self.get(id).await.is_none() {
            return Err(RegexError::NotFound);
        }
        let mut script = validate(script)?;
        script.id = id;
        script.updated_at = now_ms();
        self.save(script).await
    }

    pub async fn delete(&self, id: Uuid) -> Result<(), RegexError> {
        let mut scripts = self.scripts.write().await;
        if !scripts.contains_key(&id) {
            return Err(RegexError::NotFound);
        }
        let path = self.dir.join(format!("{id}.json"));
        tokio::fs::remove_file(&path).await.with_context(|| format!("deleting {}", path.display()))?;
        scripts.remove(&id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn saves_reloads_and_deletes() {
        let dir = std::env::temp_dir().join(format!("shima-test-{}", Uuid::new_v4()));
        let store = RegexStore::load(dir.clone()).unwrap();
        assert!(store.list().await.is_empty());
        assert!(matches!(store.create(RegexScript::new("  ")).await, Err(RegexError::Invalid(_))));
        let mut script = RegexScript::new(" Italics ");
        script.trim = vec![String::new(), "!".into()];
        let made = store.create(script).await.unwrap();
        assert_eq!((made.name.as_str(), made.trim.len()), ("Italics", 1));
        let other = store.create(RegexScript::new("Other")).await.unwrap();

        let reloaded = RegexStore::load(dir.clone()).unwrap();
        assert_eq!(reloaded.list().await.len(), 2);
        let uses = [
            RegexUse { id: other.id, enabled: true },
            RegexUse { id: made.id, enabled: false },
            RegexUse { id: Uuid::new_v4(), enabled: true },
        ];
        let enabled = reloaded.enabled(&uses).await;
        assert_eq!(enabled.iter().map(|s| s.id).collect::<Vec<_>>(), [other.id]);

        reloaded.delete(made.id).await.unwrap();
        assert_eq!(RegexStore::load(dir.clone()).unwrap().list().await.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
