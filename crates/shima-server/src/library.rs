//! Named things kept one file each, `<dir>/<id>.json`, that come with some
//! built in: themes (`data/themes`) and layouts (`data/layouts`).
//!
//! Built-in ones:
//! - Each is added once, when the version of shima that has it first runs
//!   (`.built-in-added` lists them). After that it's like any other: it
//!   can be changed, or deleted (it stays so).
//! - An item that's exactly a built-in one is linked to it (its
//!   `built_in`), set by the server each time it's saved: changed, it's
//!   not; changed back, it is again.
//! - When a later version of shima changes a built-in one, the items
//!   linked to it are changed to match.
//! - Imported again ([`Library::restore`]), one gets its own id back if
//!   it's free; else it comes as another item. Either is linked.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::{Path, PathBuf};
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
    /// When it was last saved; 0 if it never was.
    fn updated(&self) -> u64;
    fn set_updated(&mut self, at: u64);
    /// The built-in one it's exactly, if any (see the module's notes).
    fn built_in_id(&self) -> Option<Uuid>;
    fn set_built_in(&mut self, id: Option<Uuid>);
    /// The built-in ones, each with its own id (as an item, its id too).
    fn built_in() -> Vec<Self>;
    /// It made valid and tidy, or why it can't be.
    fn tidy(self) -> Result<Self, String>;
    /// It with what has no effect left out, to compare it by what it does.
    fn effective(self) -> Self {
        self
    }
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
        Self::keep_built_in(&dir, &mut items)?;
        Ok(Self { dir, items: RwLock::new(items) })
    }

    /// Adds the built-in ones new to this install, and makes those linked
    /// to one match it as it is now (see the module's notes).
    fn keep_built_in(dir: &Path, items: &mut HashMap<Uuid, Arc<T>>) -> anyhow::Result<()> {
        let built_ins = T::built_in();
        // The ids of those added, one a line; empty, it's from before it
        // listed them, when there were two, with the ids 0 and 1.
        let added_path = dir.join(".built-in-added");
        let mut added: Vec<Uuid> = match std::fs::read_to_string(&added_path) {
            Ok(text) if text.trim().is_empty() => vec![Uuid::from_u128(0), Uuid::from_u128(1)],
            Ok(text) => text.lines().filter_map(|l| Uuid::parse_str(l.trim()).ok()).collect(),
            Err(_) => Vec::new(),
        };
        let write = |item: &T| -> anyhow::Result<()> {
            let path = dir.join(format!("{}.json", item.id()));
            std::fs::write(&path, serde_json::to_vec_pretty(item)?)
                .with_context(|| format!("writing {}", path.display()))
        };
        let mut listed = false;
        for built_in in &built_ins {
            let id = built_in.id();
            if !added.contains(&id) {
                added.push(id);
                listed = true;
                if let Entry::Vacant(slot) = items.entry(id) {
                    let item = linked(built_in.clone(), &built_ins);
                    write(&item)?;
                    slot.insert(Arc::new(item));
                }
            }
        }
        for item in items.values_mut() {
            let mut link = item.built_in_id();
            // From before links: a built-in one never saved since.
            if link.is_none() && item.updated() == 0 && built_ins.iter().any(|b| b.id() == item.id()) {
                link = Some(item.id());
            }
            let now = match link.and_then(|l| built_ins.iter().find(|b| b.id() == l)) {
                // As the built-in one is now.
                Some(built_in) => {
                    let mut now = built_in.clone();
                    now.set_id(item.id());
                    now.set_updated(item.updated());
                    now.set_built_in(link);
                    now
                }
                // Not linked, or to one shima no longer has.
                None => linked((**item).clone(), &built_ins),
            };
            if now != **item {
                if content(&now) != content(item) {
                    tracing::info!("updating the built-in {} {}", T::WHAT, now.name());
                }
                write(&now)?;
                *item = Arc::new(now);
            }
        }
        if listed {
            let list = added.iter().map(Uuid::to_string).collect::<Vec<_>>().join("\n");
            std::fs::write(&added_path, list).with_context(|| format!("writing {}", added_path.display()))?;
        }
        Ok(())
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

    /// Saves `item`, linked to the built-in one it's exactly, if any.
    async fn save(&self, item: T) -> Result<T, LibraryError> {
        let item = linked(item, &T::built_in());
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

    /// The built-in one `id` again, with its id if that's free, else as
    /// another item; linked either way.
    pub async fn restore(&self, id: Uuid) -> Result<T, LibraryError> {
        let mut item =
            T::built_in().into_iter().find(|b| b.id() == id).ok_or(LibraryError::NotFound(T::WHAT))?;
        if self.get(id).await.is_some() {
            item.set_id(Uuid::new_v4());
        }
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

/// `item`'s content: what it does, its id, when it was saved and its link
/// aside.
fn content<T: Item>(item: &T) -> T {
    let mut c = item.clone().effective();
    c.set_id(Uuid::nil());
    c.set_updated(0);
    c.set_built_in(None);
    c
}

/// `item`, linked to the one of `built_ins` it's exactly, if any.
fn linked<T: Item>(mut item: T, built_ins: &[T]) -> T {
    let mine = content(&item);
    item.set_built_in(built_ins.iter().find(|b| content(*b) == mine).map(Item::id));
    item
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
    fn updated(&self) -> u64 {
        self.updated_at
    }
    fn set_updated(&mut self, at: u64) {
        self.updated_at = at;
    }
    fn built_in_id(&self) -> Option<Uuid> {
        self.built_in
    }
    fn set_built_in(&mut self, id: Option<Uuid>) {
        self.built_in = id;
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

    /// A blur kept for a color that isn't set (its toggle remembers it)
    /// blurs nothing.
    fn effective(mut self) -> Self {
        let inert: Vec<String> =
            self.colors.blurred.iter().filter(|v| !self.colors.blurs(v)).cloned().collect();
        for v in inert {
            self.colors.blurred.remove(&v);
        }
        self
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
    fn updated(&self) -> u64 {
        self.updated_at
    }
    fn set_updated(&mut self, at: u64) {
        self.updated_at = at;
    }
    fn built_in_id(&self) -> Option<Uuid> {
        self.built_in
    }
    fn set_built_in(&mut self, id: Option<Uuid>) {
        self.built_in = id;
    }
    fn built_in() -> Vec<Self> {
        shima_protocol::layouts::built_in()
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

    #[tokio::test]
    async fn built_in_ones_are_linked_updated_and_had_again() {
        let dir = std::env::temp_dir().join(format!("shima-test-{}", Uuid::new_v4()));
        let built_in = themes::built_in();
        let (one, legacy, edited, deleted) = (&built_in[2], &built_in[3], &built_in[4], &built_in[5]);
        let store = Library::<Theme>::load(dir.clone()).unwrap();
        assert!(store.list().await.iter().all(|t| t.built_in == Some(t.id)), "added, linked");

        // Changed, it's not linked; changed back, it is again.
        let mut changed = (*store.get(one.id).await.unwrap()).clone();
        changed.colors.text = "#123456".into();
        assert_eq!(store.update(one.id, changed).await.unwrap().built_in, None);
        assert_eq!(store.update(one.id, one.clone()).await.unwrap().built_in, Some(one.id));
        // A blur for a color it doesn't set blurs nothing: still linked.
        assert_eq!(one.colors.chat_background, None);
        let mut inert = one.clone();
        inert.colors.blurred.insert("--chat-bg".into());
        assert_eq!(store.update(one.id, inert).await.unwrap().built_in, Some(one.id));
        // Had again while it's here: another item, linked too.
        let again = store.restore(one.id).await.unwrap();
        assert_ne!(again.id, one.id);
        assert_eq!(again.built_in, Some(one.id));

        // As an earlier version of shima had them:
        let older = |id: Uuid, link: Option<Uuid>, updated_at: u64| {
            let mut old = (*built_in.iter().find(|t| t.id == link.unwrap_or(id)).unwrap()).clone();
            old.id = id;
            old.colors.text = "#123456".into();
            old.built_in = link;
            old.updated_at = updated_at;
            std::fs::write(dir.join(format!("{id}.json")), serde_json::to_vec(&old).unwrap()).unwrap();
        };
        older(one.id, Some(one.id), 1); // linked: both are updated
        older(again.id, Some(one.id), 2);
        older(legacy.id, None, 0); // from before links, never saved: updated
        older(edited.id, None, 1234); // changed: kept
        std::fs::remove_file(dir.join(format!("{}.json", deleted.id))).unwrap(); // deleted: stays so
        let gone = Theme { id: Uuid::new_v4(), built_in: Some(Uuid::new_v4()), ..Theme::new("Gone") };
        std::fs::write(dir.join(format!("{}.json", gone.id)), serde_json::to_vec(&gone).unwrap()).unwrap();

        let store = Library::<Theme>::load(dir.clone()).unwrap();
        let all = store.list().await;
        let now = |id: Uuid| all.iter().find(|t| t.id == id).unwrap().clone();
        for (id, built_in) in [(one.id, one), (again.id, one), (legacy.id, legacy)] {
            let t = now(id);
            assert_eq!((&t.colors, t.built_in), (&built_in.colors, Some(built_in.id)), "{}", t.name);
        }
        assert_eq!((now(edited.id).colors.text, now(edited.id).built_in), ("#123456".into(), None));
        assert!(store.get(deleted.id).await.is_none());
        assert_eq!(now(gone.id).built_in, None, "linked to one shima no longer has: not");

        // Had again once deleted: with its own id.
        assert_eq!(store.restore(deleted.id).await.unwrap().id, deleted.id);
        assert!(matches!(store.restore(Uuid::new_v4()).await, Err(LibraryError::NotFound(_))));
        std::fs::remove_dir_all(dir).ok();
    }
}
