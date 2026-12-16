//! The on-disk data directory and crash-safe file writes.

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Serialize, de::DeserializeOwned};

#[derive(Debug, Clone)]
pub struct DataDir {
    root: PathBuf,
}

impl DataDir {
    pub fn open(root: PathBuf) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&root).with_context(|| format!("creating data dir {}", root.display()))?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn users_file(&self) -> PathBuf {
        self.root.join("users.json")
    }

    pub fn sessions_file(&self) -> PathBuf {
        self.root.join("sessions.json")
    }

    pub fn connections_file(&self) -> PathBuf {
        self.root.join("connections.json")
    }

    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    /// When things were last used (usage.rs).
    pub fn usage_file(&self) -> PathBuf {
        self.root.join("usage.json")
    }

    /// Persona pictures, one file per persona id.
    pub fn personas_dir(&self) -> PathBuf {
        self.root.join("personas")
    }

    pub fn characters_dir(&self) -> PathBuf {
        self.root.join("characters")
    }

    pub fn presets_dir(&self) -> PathBuf {
        self.root.join("presets")
    }

    pub fn lorebooks_dir(&self) -> PathBuf {
        self.root.join("lorebooks")
    }

    pub fn regexes_dir(&self) -> PathBuf {
        self.root.join("regexes")
    }

    pub fn themes_dir(&self) -> PathBuf {
        self.root.join("themes")
    }

    pub fn layouts_dir(&self) -> PathBuf {
        self.root.join("layouts")
    }

    pub fn chats_dir(&self) -> PathBuf {
        self.root.join("chats")
    }

    /// API keys and proxy passwords. Plain text, so it's kept owner-only on Unix.
    pub fn secrets_file(&self) -> PathBuf {
        self.root.join("secrets.json")
    }
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}

/// Write via a temp file + rename, so a crash never leaves a half-written file.
pub fn write_atomic_sync(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    write_atomic_impl(path, bytes, false)
}

fn write_atomic_impl(path: &Path, bytes: &[u8], owner_only: bool) -> anyhow::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = temp_path(path);
    if owner_only {
        // A leftover temp file from a crash would keep its old permissions.
        let _ = std::fs::remove_file(&tmp);
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if owner_only {
        // Set at creation, so the secret is never readable by others, even briefly.
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = owner_only;
    let mut file = options.open(&tmp).with_context(|| format!("writing {}", tmp.display()))?;
    file.write_all(bytes).with_context(|| format!("writing {}", tmp.display()))?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

pub async fn write_atomic(path: &Path, bytes: Vec<u8>) -> anyhow::Result<()> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || write_atomic_sync(&path, &bytes)).await?
}

pub async fn write_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    write_atomic(path, serde_json::to_vec_pretty(value)?).await
}

/// Like [`write_json`], but the file is readable only by its owner (Unix).
pub async fn write_secret_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || write_atomic_impl(&path, &bytes, true)).await?
}

/// [`write_secret_json`], blocking (for startup).
pub fn write_secret_json_sync<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    write_atomic_impl(path, &serde_json::to_vec_pretty(value)?, true)
}

/// Read a JSON file, returning `T::default()` if it doesn't exist yet.
pub fn read_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> anyhow::Result<T> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_replaces_existing_file() {
        let dir = std::env::temp_dir().join(format!("shima-test-{}", uuid::Uuid::new_v4()));
        let file = dir.join("a.json");
        write_atomic_sync(&file, b"one").unwrap();
        write_atomic_sync(&file, b"two").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"two");
        assert!(!temp_path(&file).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
