//! Themes: `data/themes/<id>.json`.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use shima_protocol::themes::{self, Theme};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::storage;
use crate::users::now_ms;

pub struct ThemeStore {
    dir: PathBuf,
    themes: RwLock<HashMap<Uuid, Arc<Theme>>>,
}

#[derive(Debug, thiserror::Error)]
pub enum ThemeError {
    #[error("{0}")]
    Invalid(String),
    #[error("no such theme")]
    NotFound,
    #[error(transparent)]
    Io(#[from] anyhow::Error),
}

fn validate(mut t: Theme) -> Result<Theme, ThemeError> {
    t.name = t.name.trim().to_owned();
    if t.name.is_empty() || t.name.chars().count() > 80 {
        return Err(ThemeError::Invalid("give the theme a name (up to 80 characters)".into()));
    }
    for c in &shima_protocol::themes::COLORS {
        let v = (c.get_mut)(&mut t.colors);
        *v = v.to_ascii_lowercase();
    }
    if let Some(label) = t.colors.invalid() {
        return Err(ThemeError::Invalid(format!("{label} isn't a color like #1a2b3c")));
    }
    Ok(t)
}

impl ThemeStore {
    pub fn load(dir: PathBuf) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut themes = HashMap::new();
        for item in std::fs::read_dir(&dir)? {
            let path = item?.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let parsed = std::fs::read(&path)
                .context("reading")
                .and_then(|b| serde_json::from_slice::<Theme>(&b).context("parsing"));
            match parsed {
                Ok(t) => {
                    themes.insert(t.id, Arc::new(t));
                }
                Err(e) => tracing::warn!("skipping theme {}: {e:#}", path.display()),
            }
        }
        // The built-in themes are added once; after that they're like any
        // other, and deleting one deletes it (it can be restored).
        let added = dir.join(".built-in-added");
        if !added.exists() {
            for theme in themes::built_in() {
                if let Entry::Vacant(slot) = themes.entry(theme.id) {
                    let path = dir.join(format!("{}.json", theme.id));
                    std::fs::write(&path, serde_json::to_vec_pretty(&theme)?)
                        .with_context(|| format!("writing {}", path.display()))?;
                    slot.insert(Arc::new(theme));
                }
            }
            std::fs::write(&added, b"").with_context(|| format!("writing {}", added.display()))?;
        }
        Ok(Self { dir, themes: RwLock::new(themes) })
    }

    /// Put a built-in theme back as it came, whether it was changed or
    /// deleted.
    pub async fn restore(&self, id: Uuid) -> Result<Theme, ThemeError> {
        let mut theme = themes::built_in().into_iter().find(|t| t.id == id).ok_or(ThemeError::NotFound)?;
        theme.updated_at = now_ms();
        self.save(theme).await
    }

    pub async fn list(&self) -> Vec<Theme> {
        let mut list: Vec<Theme> = self.themes.read().await.values().map(|t| (**t).clone()).collect();
        list.sort_by_key(|t| t.name.to_lowercase());
        list
    }

    pub async fn get(&self, id: Uuid) -> Option<Arc<Theme>> {
        self.themes.read().await.get(&id).cloned()
    }

    async fn save(&self, theme: Theme) -> Result<Theme, ThemeError> {
        storage::write_json(&self.dir.join(format!("{}.json", theme.id)), &theme).await?;
        self.themes.write().await.insert(theme.id, Arc::new(theme.clone()));
        Ok(theme)
    }

    pub async fn create(&self, theme: Theme) -> Result<Theme, ThemeError> {
        let mut theme = validate(theme)?;
        theme.id = Uuid::new_v4();
        theme.updated_at = now_ms();
        self.save(theme).await
    }

    pub async fn update(&self, id: Uuid, theme: Theme) -> Result<Theme, ThemeError> {
        if self.get(id).await.is_none() {
            return Err(ThemeError::NotFound);
        }
        let mut theme = validate(theme)?;
        theme.id = id;
        theme.updated_at = now_ms();
        self.save(theme).await
    }

    pub async fn delete(&self, id: Uuid) -> Result<(), ThemeError> {
        let mut themes = self.themes.write().await;
        if !themes.contains_key(&id) {
            return Err(ThemeError::NotFound);
        }
        let path = self.dir.join(format!("{id}.json"));
        tokio::fs::remove_file(&path).await.with_context(|| format!("deleting {}", path.display()))?;
        themes.remove(&id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn saves_reloads_and_deletes() {
        let dir = std::env::temp_dir().join(format!("shima-test-{}", Uuid::new_v4()));
        let store = ThemeStore::load(dir.clone()).unwrap();
        // It starts with the built-in ones; deleted, they stay deleted.
        let built_in: Vec<Uuid> = themes::built_in().iter().map(|t| t.id).collect();
        assert_eq!(store.list().await.len(), built_in.len());
        for id in &built_in {
            store.delete(*id).await.unwrap();
        }
        assert!(ThemeStore::load(dir.clone()).unwrap().list().await.is_empty());
        let mut dark = store.restore(built_in[0]).await.unwrap();
        dark.colors.text = "#000000".into();
        store.update(dark.id, dark).await.unwrap();
        assert_eq!(store.restore(built_in[0]).await.unwrap().colors, themes::built_in()[0].colors);
        store.delete(built_in[0]).await.unwrap();
        assert!(matches!(store.create(Theme::new(" ")).await, Err(ThemeError::Invalid(_))));
        let mut bad = Theme::new("Bad");
        bad.colors.text = "red".into();
        assert!(matches!(store.create(bad).await, Err(ThemeError::Invalid(_))));
        let mut theme = Theme::new(" Paper ");
        theme.colors.background = "#FAFAFA".into();
        let made = store.create(theme).await.unwrap();
        assert_eq!((made.name.as_str(), made.colors.background.as_str()), ("Paper", "#fafafa"));

        let reloaded = ThemeStore::load(dir.clone()).unwrap();
        assert_eq!(reloaded.list().await, vec![made.clone()]);
        reloaded.delete(made.id).await.unwrap();
        assert!(ThemeStore::load(dir.clone()).unwrap().list().await.is_empty());
        std::fs::remove_dir_all(dir).ok();
    }
}
