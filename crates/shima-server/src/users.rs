//! User accounts (`data/users.json`). Passwords are stored as argon2id PHC strings.
//!
//! P0 only ever has one admin, but everything is keyed by `UserId` so that
//! multi-user chats can be added without a data migration.

use std::path::PathBuf;
use std::sync::LazyLock;

use anyhow::bail;
use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash};
use serde::{Deserialize, Serialize};
use shima_protocol::{UserId, UserInfo};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::storage;

pub const MIN_PASSWORD_LEN: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredUser {
    id: UserId,
    username: String,
    password_hash: String,
    is_admin: bool,
    created_at: i64,
}

impl StoredUser {
    fn info(&self) -> UserInfo {
        UserInfo { id: self.id, username: self.username.clone(), is_admin: self.is_admin }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct UsersFile {
    users: Vec<StoredUser>,
}

pub struct UserStore {
    path: PathBuf,
    file: RwLock<UsersFile>,
}

/// Verified against when the username doesn't exist, so a failed login takes
/// the same time whether or not the account exists.
static DUMMY_HASH: LazyLock<String> =
    LazyLock::new(|| hash_password("not-a-real-password").expect("hashing a fixed password works"));

fn hash_password(password: &str) -> anyhow::Result<String> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|e| anyhow::anyhow!("hashing password: {e}"))
}

fn verify_password(password: &str, phc: &str) -> bool {
    PasswordHash::new(phc)
        .is_ok_and(|hash| Argon2::default().verify_password(password.as_bytes(), &hash).is_ok())
}

pub fn validate_username(username: &str) -> anyhow::Result<()> {
    let ok_chars = username.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if username.is_empty() || username.chars().count() > 32 || !ok_chars {
        bail!("username must be 1-32 characters: letters, digits, '_', '-' or '.'");
    }
    Ok(())
}

pub fn validate_password(password: &str) -> anyhow::Result<()> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        bail!("password must be at least {MIN_PASSWORD_LEN} characters");
    }
    Ok(())
}

impl UserStore {
    pub fn load(path: PathBuf) -> anyhow::Result<Self> {
        let file = storage::read_json_or_default(&path)?;
        Ok(Self { path, file: RwLock::new(file) })
    }

    pub async fn is_empty(&self) -> bool {
        self.file.read().await.users.is_empty()
    }

    pub async fn all(&self) -> Vec<UserInfo> {
        self.file.read().await.users.iter().map(StoredUser::info).collect()
    }

    pub async fn get(&self, id: UserId) -> Option<UserInfo> {
        self.file.read().await.users.iter().find(|u| u.id == id).map(StoredUser::info)
    }

    /// Create an account. With `only_if_empty`, fails unless no accounts exist
    /// (checked under the write lock, so two racing setup requests can't both win).
    pub async fn create(
        &self,
        username: &str,
        password: &str,
        is_admin: bool,
        only_if_empty: bool,
    ) -> anyhow::Result<UserInfo> {
        validate_username(username)?;
        validate_password(password)?;
        let password_hash = {
            let password = password.to_owned();
            tokio::task::spawn_blocking(move || hash_password(&password)).await??
        };

        let mut file = self.file.write().await;
        if only_if_empty && !file.users.is_empty() {
            bail!("setup has already been completed");
        }
        if file.users.iter().any(|u| u.username.eq_ignore_ascii_case(username)) {
            bail!("username is already taken");
        }
        let user = StoredUser {
            id: Uuid::new_v4(),
            username: username.to_owned(),
            password_hash,
            is_admin,
            created_at: now_unix(),
        };
        let info = user.info();
        file.users.push(user);
        storage::write_json(&self.path, &*file).await?;
        Ok(info)
    }

    /// Check a username/password pair.
    pub async fn verify(&self, username: &str, password: &str) -> Option<UserInfo> {
        let (hash, info) = {
            let file = self.file.read().await;
            match file.users.iter().find(|u| u.username.eq_ignore_ascii_case(username)) {
                Some(u) => (u.password_hash.clone(), Some(u.info())),
                None => (DUMMY_HASH.clone(), None),
            }
        };
        let password = password.to_owned();
        let ok = tokio::task::spawn_blocking(move || verify_password(&password, &hash)).await.ok()?;
        if ok { info } else { None }
    }

    pub async fn set_password(&self, username: &str, password: &str) -> anyhow::Result<UserInfo> {
        validate_password(password)?;
        let password_hash = {
            let password = password.to_owned();
            tokio::task::spawn_blocking(move || hash_password(&password)).await??
        };
        let mut file = self.file.write().await;
        let Some(user) = file.users.iter_mut().find(|u| u.username.eq_ignore_ascii_case(username)) else {
            bail!("no such user: {username}");
        };
        user.password_hash = password_hash;
        let info = user.info();
        storage::write_json(&self.path, &*file).await?;
        Ok(info)
    }
}

/// Unix time in milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store() -> (UserStore, PathBuf) {
        let path = std::env::temp_dir().join(format!("shima-users-{}.json", Uuid::new_v4()));
        (UserStore::load(path.clone()).unwrap(), path)
    }

    #[tokio::test]
    async fn create_verify_and_persist() {
        let (store, path) = temp_store();
        let admin = store.create("Admin", "correct horse", true, true).await.unwrap();
        assert!(store.verify("admin", "correct horse").await.is_some(), "username is case-insensitive");
        assert!(store.verify("admin", "wrong password").await.is_none());
        assert!(store.verify("nobody", "correct horse").await.is_none());
        assert!(store.create("second", "password123", true, true).await.is_err(), "setup only once");
        assert!(store.create("ADMIN", "password123", false, false).await.is_err(), "duplicate name");

        let reloaded = UserStore::load(path.clone()).unwrap();
        assert_eq!(reloaded.get(admin.id).await, Some(admin));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn validation() {
        assert!(validate_username("ok_name-1.x").is_ok());
        assert!(validate_username("").is_err());
        assert!(validate_username("has space").is_err());
        assert!(validate_password("short").is_err());
    }
}
