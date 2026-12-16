//! Named things kept one file each, `<dir>/<id>.json`, that come with some
//! built in: themes (`data/themes`) and layouts (`data/layouts`). A thing
//! may have files of its own beside it, `<id>.<name>` (a theme's
//! background picture).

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
    /// Keep the fields only the server sets from what's stored (`None` for
    /// a new one).
    fn keep(&mut self, stored: Option<&Self>);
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
        // The built-in ones are added once; after that they're like any
        // other. (They can be imported again as new ones.)
        let added = dir.join(".built-in-added");
        if !added.exists() {
            for item in T::built_in() {
                if let Entry::Vacant(slot) = items.entry(item.id()) {
                    let path = dir.join(format!("{}.json", item.id()));
                    std::fs::write(&path, serde_json::to_vec_pretty(&item)?)
                        .with_context(|| format!("writing {}", path.display()))?;
                    slot.insert(Arc::new(item));
                }
            }
            std::fs::write(&added, b"").with_context(|| format!("writing {}", added.display()))?;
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
        item.keep(None);
        item.set_updated(now_ms());
        self.save(item).await
    }

    pub async fn update(&self, id: Uuid, item: T) -> Result<T, LibraryError> {
        let stored = self.get(id).await.ok_or(LibraryError::NotFound(T::WHAT))?;
        let mut item = Self::tidy(item)?;
        item.set_id(id);
        item.keep(Some(&stored));
        item.set_updated(now_ms());
        self.save(item).await
    }

    /// Change what only the server sets (with no checks: `change` is the
    /// server's own).
    pub async fn change(&self, id: Uuid, change: impl FnOnce(&mut T)) -> Result<T, LibraryError> {
        let mut item = (*self.get(id).await.ok_or(LibraryError::NotFound(T::WHAT))?).clone();
        change(&mut item);
        item.set_updated(now_ms());
        self.save(item).await
    }

    /// A copy of `id` named `name`, with copies of its own files.
    pub async fn copy(&self, id: Uuid, name: String) -> Result<T, LibraryError> {
        let mut item = (*self.get(id).await.ok_or(LibraryError::NotFound(T::WHAT))?).clone();
        item.set_name(name);
        let mut item = Self::tidy(item)?;
        item.set_id(Uuid::new_v4());
        item.set_updated(now_ms());
        for (from, file) in self.files_of(id).await? {
            let to = self.file(item.id(), &file);
            tokio::fs::copy(&from, &to).await.with_context(|| format!("copying {}", from.display()))?;
        }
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
        for (path, _) in self.files_of(id).await? {
            let _ = tokio::fs::remove_file(path).await;
        }
        Ok(())
    }

    /// Where `id`'s own file `name` is.
    pub fn file(&self, id: Uuid, name: &str) -> PathBuf {
        self.dir.join(format!("{id}.{name}"))
    }

    /// `id`'s own files: their paths and names.
    async fn files_of(&self, id: Uuid) -> anyhow::Result<Vec<(PathBuf, String)>> {
        let prefix = format!("{id}.");
        let mut out = Vec::new();
        let mut entries = tokio::fs::read_dir(&self.dir).await?;
        while let Some(entry) = entries.next_entry().await? {
            let file = entry.file_name().to_string_lossy().into_owned();
            if let Some(name) = file.strip_prefix(&prefix)
                && name != "json"
            {
                out.push((entry.path(), name.to_owned()));
            }
        }
        Ok(out)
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
        themes::built_in().into()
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

    /// The background picture is set apart, by uploading it.
    fn keep(&mut self, stored: Option<&Self>) {
        self.background = stored.map_or(0, |t| t.background);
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
    fn keep(&mut self, _: Option<&Self>) {}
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
        assert!(matches!(store.create(Theme::new(" ")).await, Err(LibraryError::Invalid(_))));
        let mut bad = Theme::new("Bad");
        bad.colors.text = "red".into();
        assert!(matches!(store.create(bad).await, Err(LibraryError::Invalid(_))));
        let mut bad = Theme::new("Bad");
        bad.style.font = "x; }".into();
        assert!(matches!(store.create(bad).await, Err(LibraryError::Invalid(_))));

        let mut theme = Theme::new(" Paper ");
        theme.colors.background = "#FAFAFA".into();
        // Only uploading sets the picture.
        theme.background = 7;
        let made = store.create(theme).await.unwrap();
        assert_eq!(
            (made.name.as_str(), made.colors.background.as_str(), made.background),
            ("Paper", "#fafafa", 0)
        );

        // A picture of its own goes with copies, and away with it.
        tokio::fs::write(store.file(made.id, "background"), b"picture").await.unwrap();
        let made = store.change(made.id, |t| t.background = 3).await.unwrap();
        let copy = store.copy(made.id, "Paper 2".into()).await.unwrap();
        assert_eq!((copy.name.as_str(), copy.background), ("Paper 2", 3));
        assert_eq!(tokio::fs::read(store.file(copy.id, "background")).await.unwrap(), b"picture");
        let updated = store.update(copy.id, Theme { background: 0, ..copy.clone() }).await.unwrap();
        assert_eq!(updated.background, 3);
        store.delete(copy.id).await.unwrap();
        assert!(!store.file(copy.id, "background").exists());

        let reloaded = Library::<Theme>::load(dir.clone()).unwrap();
        assert_eq!(reloaded.list().await, vec![made.clone()]);
        reloaded.delete(made.id).await.unwrap();
        assert!(Library::<Theme>::load(dir.clone()).unwrap().list().await.is_empty());
        std::fs::remove_dir_all(dir).ok();
    }
}
