//! Named things kept one file each, `<dir>/<id>.json`, that come with some
//! built in: themes (`data/themes`) and layouts (`data/layouts`).

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use serde::Serialize;
use serde::de::DeserializeOwned;
use shima_protocol::layouts::Layout;
use shima_protocol::themes::{self, Theme};
use shima_protocol::ws::Resource;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::state::AppState;
use crate::storage;
use crate::users::now_ms;

/// Something a [`Library`] keeps.
pub trait Item: Clone + PartialEq + Serialize + DeserializeOwned + Send + Sync + 'static {
    /// What one is called, as in "no such theme".
    const WHAT: &'static str;
    const RESOURCE: Resource;
    fn id(&self) -> Uuid;
    fn set_id(&mut self, id: Uuid);
    fn name(&self) -> &str;
    fn set_name(&mut self, name: String);
    fn set_updated(&mut self, at: u64);
    fn built_in() -> Vec<Self>;
    /// It made valid and tidy, or why it can't be.
    fn tidy(self) -> Result<Self, String>;
    fn library(state: &AppState) -> &Library<Self>;
}

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("{0}")]
    Invalid(String),
    #[error("no such {0}")]
    NotFound(&'static str),
    #[error(transparent)]
    Io(#[from] anyhow::Error),
}

pub struct Library<T> {
    dir: PathBuf,
    items: RwLock<HashMap<Uuid, Arc<T>>>,
}

impl<T: Item> Library<T> {
    pub fn load(dir: PathBuf) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut items = HashMap::new();
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let parsed = std::fs::read(&path)
                .context("reading")
                .and_then(|b| serde_json::from_slice::<T>(&b).context("parsing"));
            match parsed {
                Ok(t) => {
                    items.insert(t.id(), Arc::new(t));
                }
                Err(e) => tracing::warn!("skipping {} {}: {e:#}", T::WHAT, path.display()),
            }
        }
        // Each built-in one is added once; after that it's like any other
        // (deleted, it stays so; it can be imported again as a new one). The
        // file lists those added, one id a line; empty, it's from before it
        // listed them, when there were two, with the ids 0 and 1.
        let added_path = dir.join(".built-in-added");
        let mut added: Vec<Uuid> = match std::fs::read_to_string(&added_path) {
            Ok(text) if text.trim().is_empty() => vec![Uuid::from_u128(0), Uuid::from_u128(1)],
            Ok(text) => text.lines().filter_map(|l| Uuid::parse_str(l.trim()).ok()).collect(),
            Err(_) => Vec::new(),
        };
        let new: Vec<T> = T::built_in().into_iter().filter(|b| !added.contains(&b.id())).collect();
        if !new.is_empty() {
            for item in new {
                added.push(item.id());
                if let Entry::Vacant(slot) = items.entry(item.id()) {
                    let path = dir.join(format!("{}.json", item.id()));
                    std::fs::write(&path, serde_json::to_vec_pretty(&item)?)
                        .with_context(|| format!("writing {}", path.display()))?;
                    slot.insert(Arc::new(item));
                }
            }
            let list = added.iter().map(Uuid::to_string).collect::<Vec<_>>().join("\n");
            std::fs::write(&added_path, list).with_context(|| format!("writing {}", added_path.display()))?;
        }
        Ok(Self { dir, items: RwLock::new(items) })
    }

    pub async fn list(&self) -> Vec<T> {
        let mut list: Vec<T> = self.items.read().await.values().map(|t| (**t).clone()).collect();
        list.sort_by_key(|t| t.name().to_lowercase());
        list
    }

    pub async fn get(&self, id: Uuid) -> Option<Arc<T>> {
        self.items.read().await.get(&id).cloned()
    }

    fn tidy(item: T) -> Result<T, LibraryError> {
        let name = item.name().trim().to_owned();
        if name.is_empty() || name.chars().count() > 80 {
            return Err(LibraryError::Invalid(format!("give the {} a name (up to 80 characters)", T::WHAT)));
        }
        let mut item = item.tidy().map_err(LibraryError::Invalid)?;
        item.set_name(name);
        Ok(item)
    }

    async fn save(&self, item: T) -> Result<T, LibraryError> {
        storage::write_json(&self.dir.join(format!("{}.json", item.id())), &item).await?;
        self.items.write().await.insert(item.id(), Arc::new(item.clone()));
        Ok(item)
    }

    pub async fn create(&self, item: T) -> Result<T, LibraryError> {
        let mut item = Self::tidy(item)?;
        item.set_id(Uuid::new_v4());
        item.set_updated(now_ms());
        self.save(item).await
    }

    pub async fn update(&self, id: Uuid, item: T) -> Result<T, LibraryError> {
        if self.get(id).await.is_none() {
            return Err(LibraryError::NotFound(T::WHAT));
        }
        let mut item = Self::tidy(item)?;
        item.set_id(id);
        item.set_updated(now_ms());
        self.save(item).await
    }

    /// A copy of `id` named `name`.
    pub async fn copy(&self, id: Uuid, name: String) -> Result<T, LibraryError> {
        let mut item = (*self.get(id).await.ok_or(LibraryError::NotFound(T::WHAT))?).clone();
        item.set_name(name);
        let mut item = Self::tidy(item)?;
        item.set_id(Uuid::new_v4());
        item.set_updated(now_ms());
        self.save(item).await
    }

    pub async fn delete(&self, id: Uuid) -> Result<(), LibraryError> {
        let mut items = self.items.write().await;
        if !items.contains_key(&id) {
            return Err(LibraryError::NotFound(T::WHAT));
        }
        let path = self.dir.join(format!("{id}.json"));
        tokio::fs::remove_file(&path).await.with_context(|| format!("deleting {}", path.display()))?;
        items.remove(&id);
        Ok(())
    }
}

impl Item for Theme {
    const WHAT: &'static str = "theme";
    const RESOURCE: Resource = Resource::Themes;

    fn id(&self) -> Uuid {
        self.id
    }
    fn set_id(&mut self, id: Uuid) {
        self.id = id;
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn set_name(&mut self, name: String) {
        self.name = name;
    }
    fn set_updated(&mut self, at: u64) {
        self.updated_at = at;
    }
    fn built_in() -> Vec<Self> {
        themes::built_in()
    }

    fn tidy(mut self) -> Result<Self, String> {
        for c in &themes::COLORS {
            let value = (c.get)(&self.colors).map(|v| v.trim().to_ascii_lowercase());
            (c.set)(&mut self.colors, value);
        }
        if let Some(label) = self.colors.invalid() {
            return Err(format!("{label} isn't a color like #1a2b3c"));
        }
        let style = &mut self.style;
        for font in [&mut style.font, &mut style.chat_font] {
            *font = font.trim().to_owned();
            if !themes::is_font(font) {
                return Err(format!("“{font}” isn't a font name"));
            }
        }
        self.style = self.style.clamped();
        Ok(self)
    }

    fn library(state: &AppState) -> &Library<Self> {
        &state.themes
    }
}

impl Item for Layout {
    const WHAT: &'static str = "layout";
    const RESOURCE: Resource = Resource::Layouts;

    fn id(&self) -> Uuid {
        self.id
    }
    fn set_id(&mut self, id: Uuid) {
        self.id = id;
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn set_name(&mut self, name: String) {
        self.name = name;
    }
    fn set_updated(&mut self, at: u64) {
        self.updated_at = at;
    }
    fn built_in() -> Vec<Self> {
        shima_protocol::layouts::built_in().into()
    }
    fn tidy(self) -> Result<Self, String> {
        Ok(self.clamped())
    }
    fn library(state: &AppState) -> &Library<Self> {
        &state.layouts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn saves_reloads_copies_and_deletes() {
        let dir = std::env::temp_dir().join(format!("shima-test-{}", Uuid::new_v4()));
        let store = Library::<Theme>::load(dir.clone()).unwrap();
        // It starts with the built-in ones; deleted, they stay deleted.
        let built_in: Vec<Uuid> = themes::built_in().iter().map(|t| t.id).collect();
        assert_eq!(store.list().await.len(), built_in.len());
        for id in &built_in {
            store.delete(*id).await.unwrap();
        }
        assert!(Library::<Theme>::load(dir.clone()).unwrap().list().await.is_empty());
        // Ones added to shima later are added once too.
        let added = dir.join(".built-in-added");
        let first = built_in[..2].iter().map(Uuid::to_string).collect::<Vec<_>>().join("\n");
        // The rest, once: deleted, they stay deleted.
        let later = |list: &[Theme]| {
            list.len() == built_in.len() - 2 && list.iter().all(|t| !built_in[..2].contains(&t.id))
        };
        let reloaded = |marker: &[u8]| {
            std::fs::write(&added, marker).unwrap();
            Library::<Theme>::load(dir.clone()).unwrap()
        };
        let again = reloaded(first.as_bytes());
        assert!(later(&again.list().await));
        for id in &built_in[2..] {
            again.delete(*id).await.unwrap();
        }
        assert!(Library::<Theme>::load(dir.clone()).unwrap().list().await.is_empty());
        // From before the file listed them: the first two were added.
        let again = reloaded(b"");
        assert!(later(&again.list().await));
        for id in &built_in[2..] {
            again.delete(*id).await.unwrap();
        }
        assert!(matches!(store.create(Theme::new(" ")).await, Err(LibraryError::Invalid(_))));
        let mut bad = Theme::new("Bad");
        bad.colors.text = "red".into();
        assert!(matches!(store.create(bad).await, Err(LibraryError::Invalid(_))));
        let mut bad = Theme::new("Bad");
        bad.style.font = "x; }".into();
        assert!(matches!(store.create(bad).await, Err(LibraryError::Invalid(_))));

        let mut theme = Theme::new(" Paper ");
        theme.colors.background = "#FAFAFA".into();
        let made = store.create(theme).await.unwrap();
        assert_eq!((made.name.as_str(), made.colors.background.as_str()), ("Paper", "#fafafa"));

        let copy = store.copy(made.id, "Paper 2".into()).await.unwrap();
        assert_eq!((copy.name.as_str(), copy.colors.background.as_str()), ("Paper 2", "#fafafa"));
        let mut changed = copy.clone();
        changed.colors.text = "#000000".into();
        assert_eq!(store.update(copy.id, changed).await.unwrap().colors.text, "#000000");
        store.delete(copy.id).await.unwrap();
        assert!(matches!(store.update(copy.id, copy.clone()).await, Err(LibraryError::NotFound(_))));

        let reloaded = Library::<Theme>::load(dir.clone()).unwrap();
        assert_eq!(reloaded.list().await, vec![made.clone()]);
        reloaded.delete(made.id).await.unwrap();
        assert!(Library::<Theme>::load(dir.clone()).unwrap().list().await.is_empty());
        std::fs::remove_dir_all(dir).ok();
    }
}
