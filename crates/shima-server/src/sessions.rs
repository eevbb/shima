//! Login sessions (`data/sessions.json`), persisted so phones stay logged in
//! across server restarts. Only SHA-256 hashes of tokens are stored on disk.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shima_protocol::UserId;
use tokio::sync::RwLock;

use crate::storage;
use crate::users::now_unix;

pub const COOKIE_NAME: &str = "shima_session";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Session {
    user_id: UserId,
    created_at: i64,
    expires_at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SessionsFile {
    /// Keyed by hex SHA-256 of the session token.
    sessions: HashMap<String, Session>,
}

pub struct SessionStore {
    path: PathBuf,
    lifetime_secs: i64,
    file: RwLock<SessionsFile>,
}

fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

impl SessionStore {
    pub fn load(path: PathBuf, lifetime_days: u32) -> anyhow::Result<Self> {
        let mut file: SessionsFile = storage::read_json_or_default(&path)?;
        let now = now_unix();
        file.sessions.retain(|_, s| s.expires_at > now);
        Ok(Self { path, lifetime_secs: i64::from(lifetime_days) * 86_400, file: RwLock::new(file) })
    }

    pub fn lifetime_secs(&self) -> i64 {
        self.lifetime_secs
    }

    /// Start a session and return the secret token for the cookie.
    pub async fn create(&self, user_id: UserId) -> anyhow::Result<String> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("OS random generator failed: {e}"))?;
        let token = hex::encode(bytes);
        let now = now_unix();
        let mut file = self.file.write().await;
        file.sessions.retain(|_, s| s.expires_at > now);
        file.sessions.insert(
            token_hash(&token),
            Session { user_id, created_at: now, expires_at: now + self.lifetime_secs },
        );
        storage::write_json(&self.path, &*file).await?;
        Ok(token)
    }

    pub async fn lookup(&self, token: &str) -> Option<UserId> {
        let file = self.file.read().await;
        let session = file.sessions.get(&token_hash(token))?;
        (session.expires_at > now_unix()).then_some(session.user_id)
    }

    pub async fn revoke(&self, token: &str) -> anyhow::Result<()> {
        let mut file = self.file.write().await;
        if file.sessions.remove(&token_hash(token)).is_some() {
            storage::write_json(&self.path, &*file).await?;
        }
        Ok(())
    }

    /// Log a user out everywhere (used after a password reset).
    pub async fn revoke_user(&self, user_id: UserId) -> anyhow::Result<()> {
        let mut file = self.file.write().await;
        file.sessions.retain(|_, s| s.user_id != user_id);
        storage::write_json(&self.path, &*file).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[tokio::test]
    async fn create_lookup_revoke() {
        let path = std::env::temp_dir().join(format!("shima-sessions-{}.json", Uuid::new_v4()));
        let store = SessionStore::load(path.clone(), 1).unwrap();
        let user = Uuid::new_v4();
        let token = store.create(user).await.unwrap();
        assert_eq!(store.lookup(&token).await, Some(user));
        assert_eq!(store.lookup("bogus").await, None);

        let on_disk = std::fs::read_to_string(&path).unwrap();
        assert!(!on_disk.contains(&token), "raw token must not be persisted");
        assert_eq!(SessionStore::load(path.clone(), 1).unwrap().lookup(&token).await, Some(user));

        store.revoke(&token).await.unwrap();
        assert_eq!(store.lookup(&token).await, None);
        std::fs::remove_file(path).unwrap();
    }
}
