//! Standalone lorebooks: `data/lorebooks/<id>.json`, each a CCv3
//! `lorebook_v3` file, so they can be copied in and out as they are.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use shima_core::lorebook::{Lorebook, parse_lorebook_file, to_lorebook_file};
use shima_protocol::lorebooks::LorebookSummary;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::storage;
use crate::users::now_ms;

#[derive(Clone)]
struct Entry {
    book: Arc<Lorebook>,
    updated_at: u64,
}

pub struct LorebookStore {
    dir: PathBuf,
    books: RwLock<HashMap<Uuid, Entry>>,
}

#[derive(Debug, thiserror::Error)]
pub enum LorebookError {
    #[error("{0}")]
    Invalid(String),
    #[error("no such lorebook")]
    NotFound,
    #[error(transparent)]
    Io(#[from] anyhow::Error),
}

/// The name shown for a book.
pub fn book_name(book: &Lorebook) -> String {
    book.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Untitled lorebook").to_owned()
}

fn summary(id: Uuid, e: &Entry) -> LorebookSummary {
    LorebookSummary {
        id,
        name: book_name(&e.book),
        description: e.book.description.clone().unwrap_or_default(),
        entries: e.book.entries.len(),
        updated_at: e.updated_at,
    }
}

fn tidy(mut book: Lorebook) -> Lorebook {
    book.give_entries_ids();
    book.name = book.name.map(|n| n.trim().chars().take(120).collect()).filter(|n: &String| !n.is_empty());
    for entry in &mut book.entries {
        entry.keys.retain(|k| !k.trim().is_empty());
        if let Some(keys) = &mut entry.secondary_keys {
            keys.retain(|k| !k.trim().is_empty());
        }
    }
    book
}

fn modified_ms(path: &std::path::Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl LorebookStore {
    pub fn load(dir: PathBuf) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut books = HashMap::new();
        for item in std::fs::read_dir(&dir)? {
            let path = item?.path();
            let Some(id) = path
                .extension()
                .filter(|e| *e == "json")
                .and(path.file_stem())
                .and_then(|s| s.to_str())
                .and_then(|s| Uuid::parse_str(s).ok())
            else {
                continue;
            };
            let parsed = std::fs::read(&path)
                .context("reading")
                .and_then(|b| parse_lorebook_file(&b).context("parsing"));
            match parsed {
                Ok(mut book) => {
                    book.give_entries_ids();
                    books.insert(id, Entry { book: Arc::new(book), updated_at: modified_ms(&path) });
                }
                Err(e) => tracing::warn!("skipping lorebook {}: {e:#}", path.display()),
            }
        }
        Ok(Self { dir, books: RwLock::new(books) })
    }

    pub async fn list(&self) -> Vec<LorebookSummary> {
        let books = self.books.read().await;
        let mut list: Vec<_> = books.iter().map(|(id, e)| summary(*id, e)).collect();
        list.sort_by_key(|s| s.name.to_lowercase());
        list
    }

    pub async fn get(&self, id: Uuid) -> Option<Arc<Lorebook>> {
        self.books.read().await.get(&id).map(|e| e.book.clone())
    }

    async fn save(&self, id: Uuid, book: Lorebook) -> Result<LorebookSummary, LorebookError> {
        let book = tidy(book);
        storage::write_atomic(&self.dir.join(format!("{id}.json")), to_lorebook_file(&book)).await?;
        let entry = Entry { book: Arc::new(book), updated_at: now_ms() };
        let out = summary(id, &entry);
        self.books.write().await.insert(id, entry);
        Ok(out)
    }

    pub async fn create(&self, book: Lorebook) -> Result<LorebookSummary, LorebookError> {
        self.save(Uuid::new_v4(), book).await
    }

    /// Import a lorebook file; it's named after the file if it has no name.
    pub async fn import(
        &self,
        bytes: &[u8],
        file_name: Option<&str>,
    ) -> Result<LorebookSummary, LorebookError> {
        let mut book =
            parse_lorebook_file(bytes).map_err(|e| LorebookError::Invalid(format!("not a lorebook: {e}")))?;
        if book.name.as_deref().is_none_or(|n| n.trim().is_empty()) {
            book.name = file_name
                .map(|f| f.rsplit(['/', '\\']).next().unwrap_or(f))
                .map(|f| f.split('.').next().unwrap_or(f).to_owned())
                .filter(|n| !n.is_empty());
        }
        self.create(book).await
    }

    pub async fn update(&self, id: Uuid, book: Lorebook) -> Result<LorebookSummary, LorebookError> {
        if self.get(id).await.is_none() {
            return Err(LorebookError::NotFound);
        }
        self.save(id, book).await
    }

    pub async fn delete(&self, id: Uuid) -> Result<(), LorebookError> {
        self.books.write().await.remove(&id).ok_or(LorebookError::NotFound)?;
        let path = self.dir.join(format!("{id}.json"));
        tokio::fs::remove_file(&path).await.with_context(|| format!("deleting {}", path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shima_core::lorebook::LorebookEntry;

    #[tokio::test]
    async fn import_edit_reload() {
        let dir = std::env::temp_dir().join(format!("shima-lorebooks-{}", Uuid::new_v4()));
        let store = LorebookStore::load(dir.clone()).unwrap();
        let file = br#"{"spec":"lorebook_v3","data":{"entries":[{"keys":["a", " "],"content":"A","x":1}]}}"#;
        let s = store.import(file, Some("C:\\books\\World.lorebook.json")).await.unwrap();
        assert_eq!((s.name.as_str(), s.entries), ("World", 1));
        assert!(store.import(b"{}", None).await.is_err());

        let mut book = (*store.get(s.id).await.unwrap()).clone();
        assert_eq!(book.entries[0].keys, ["a"]);
        book.entries.push(LorebookEntry { content: "B".into(), ..LorebookEntry::default() });
        store.update(s.id, book).await.unwrap();

        let again = LorebookStore::load(dir.clone()).unwrap();
        let book = again.get(s.id).await.unwrap();
        assert_eq!(book.entries.len(), 2);
        assert_eq!(book.entries[0].extra["x"], 1, "unknown fields survive");
        again.delete(s.id).await.unwrap();
        assert!(again.list().await.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
