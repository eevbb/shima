//! Saved AI provider connections (`data/connections.json`) and the keyring
//! of named keys they use (`data/secrets.json`, never sent to browsers).
//! One key can serve several connections.

use std::collections::HashMap;
use std::path::PathBuf;

use axum::http::{HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use shima_protocol::connections::{
    AuthHeader, ConnectionInfo, ConnectionInput, HeaderPair, KeyInfo, KeyInput, ProviderKind,
};
use shima_providers::Endpoint;
use shima_providers::reqwest::Url;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::storage;
use crate::users::now_unix;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredConnection {
    id: Uuid,
    name: String,
    provider: ProviderKind,
    model: String,
    base_url: Option<String>,
    auth_header: AuthHeader,
    extra_headers: Vec<HeaderPair>,
    api_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_id: Option<Uuid>,
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ConnectionsFile {
    connections: Vec<StoredConnection>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredKey {
    id: Uuid,
    name: String,
    value: String,
    created_at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SecretsFile {
    #[serde(default)]
    keys: Vec<StoredKey>,
    /// Before the keyring: connection id → key. Moved into `keys` on load.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    credentials: HashMap<Uuid, String>,
}

impl SecretsFile {
    fn key(&self, id: Option<Uuid>) -> Option<&StoredKey> {
        id.and_then(|id| self.keys.iter().find(|k| k.id == id))
    }
}

/// Enough of a key to tell it apart: its start if that's a known prefix,
/// and its last four characters.
fn hint(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() < 12 {
        return "•".repeat(chars.len().clamp(3, 8));
    }
    let prefix: String = value
        .split_inclusive(['-', '_'])
        .next()
        .filter(|p| p.len() <= 8 && p.len() < value.len())
        .unwrap_or("")
        .to_owned();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}…{tail}")
}

struct State {
    connections: ConnectionsFile,
    secrets: SecretsFile,
}

pub struct ConnectionStore {
    connections_path: PathBuf,
    secrets_path: PathBuf,
    state: RwLock<State>,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{0}")]
    Invalid(String),
    #[error("no such connection")]
    NotFound,
    #[error("no such key")]
    NoSuchKey,
    #[error(transparent)]
    Io(#[from] anyhow::Error),
}

/// Validated, normalized connection settings.
struct Clean {
    name: String,
    provider: ProviderKind,
    model: String,
    base_url: Option<String>,
    auth_header: AuthHeader,
    extra_headers: Vec<HeaderPair>,
    api_version: Option<String>,
    key_id: Option<Uuid>,
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn invalid(message: impl Into<String>) -> StoreError {
    StoreError::Invalid(message.into())
}

fn validate(input: ConnectionInput) -> Result<Clean, StoreError> {
    let name = input.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(invalid("give the connection a name (up to 80 characters)"));
    }
    let base_url = non_empty(input.base_url);
    if let Some(url) = &base_url {
        let parsed = Url::parse(url).map_err(|_| invalid(format!("{url:?} isn't a valid URL")))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(invalid("the base URL must start with http:// or https://"));
        }
    } else if input.provider.default_base_url().is_none() {
        return Err(invalid("custom connections need a base URL, e.g. http://127.0.0.1:5000/v1"));
    }
    if let AuthHeader::Header { name } = &input.auth_header
        && HeaderName::from_bytes(name.trim().as_bytes()).is_err()
    {
        return Err(invalid(format!("{name:?} isn't a valid header name")));
    }
    let mut extra_headers = Vec::new();
    for HeaderPair { name, value } in input.extra_headers {
        let (name, value) = (name.trim().to_owned(), value.trim().to_owned());
        if name.is_empty() && value.is_empty() {
            continue;
        }
        if HeaderName::from_bytes(name.as_bytes()).is_err() {
            return Err(invalid(format!("{name:?} isn't a valid header name")));
        }
        if HeaderValue::from_str(&value).is_err() {
            return Err(invalid(format!("the value of header {name} contains invalid characters")));
        }
        extra_headers.push(HeaderPair { name, value });
    }
    let api_version = non_empty(input.api_version);
    if let Some(v) = &api_version
        && !v.chars().all(|c| c.is_ascii_digit() || c == '-')
    {
        return Err(invalid("the API version looks like a date, e.g. 2023-06-01"));
    }
    Ok(Clean {
        name,
        provider: input.provider,
        model: input.model.trim().to_owned(),
        base_url,
        auth_header: input.auth_header,
        extra_headers,
        api_version,
        key_id: input.key_id,
    })
}

fn clean_key_value(value: &str) -> Result<String, StoreError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(invalid("paste the key"));
    }
    if HeaderValue::from_str(value).is_err() {
        return Err(invalid("the key contains characters that can't be sent"));
    }
    Ok(value.to_owned())
}

fn clean_key_name(name: &str) -> Result<String, StoreError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err(invalid("give the key a name (up to 80 characters)"));
    }
    Ok(name.to_owned())
}

fn info(c: &StoredConnection, secrets: &SecretsFile) -> ConnectionInfo {
    ConnectionInfo {
        id: c.id,
        name: c.name.clone(),
        provider: c.provider,
        model: c.model.clone(),
        base_url: c.base_url.clone(),
        auth_header: c.auth_header.clone(),
        extra_headers: c.extra_headers.clone(),
        api_version: c.api_version.clone(),
        key_id: secrets.key(c.key_id).map(|k| k.id),
    }
}

fn endpoint_for(
    provider: ProviderKind,
    base_url: Option<String>,
    auth_header: AuthHeader,
    extra_headers: &[HeaderPair],
    api_version: Option<String>,
    credential: Option<String>,
) -> Endpoint {
    Endpoint {
        provider,
        base_url,
        credential,
        auth_header,
        extra_headers: extra_headers.iter().map(|h| (h.name.clone(), h.value.clone())).collect(),
        api_version,
    }
}

impl ConnectionStore {
    pub fn load(connections_path: PathBuf, secrets_path: PathBuf) -> anyhow::Result<Self> {
        let mut connections: ConnectionsFile = storage::read_json_or_default(&connections_path)?;
        let mut secrets: SecretsFile = storage::read_json_or_default(&secrets_path)?;
        // Each connection's own key becomes a named key in the keyring
        // (one per distinct key).
        if !secrets.credentials.is_empty() {
            for c in &mut connections.connections {
                let Some(value) = secrets.credentials.remove(&c.id) else { continue };
                let id = if let Some(k) = secrets.keys.iter().find(|k| k.value == value) {
                    k.id
                } else {
                    let key = StoredKey {
                        id: Uuid::new_v4(),
                        name: format!("{} key", c.name),
                        value,
                        created_at: now_unix(),
                    };
                    let id = key.id;
                    secrets.keys.push(key);
                    id
                };
                c.key_id = Some(id);
            }
            secrets.credentials.clear();
            storage::write_secret_json_sync(&secrets_path, &secrets)?;
            storage::write_atomic_sync(&connections_path, &serde_json::to_vec_pretty(&connections)?)?;
        }
        Ok(Self { connections_path, secrets_path, state: RwLock::new(State { connections, secrets }) })
    }

    pub async fn keys(&self) -> Vec<KeyInfo> {
        let state = self.state.read().await;
        let mut keys: Vec<KeyInfo> = state
            .secrets
            .keys
            .iter()
            .map(|k| KeyInfo {
                id: k.id,
                name: k.name.clone(),
                hint: hint(&k.value),
                used_by: state
                    .connections
                    .connections
                    .iter()
                    .filter(|c| c.key_id == Some(k.id))
                    .map(|c| c.id)
                    .collect(),
            })
            .collect();
        keys.sort_by_key(|k| k.name.to_lowercase());
        keys
    }

    pub async fn add_key(&self, input: KeyInput) -> Result<KeyInfo, StoreError> {
        let name = clean_key_name(&input.name)?;
        let value = clean_key_value(input.value.as_deref().unwrap_or_default())?;
        let id = Uuid::new_v4();
        {
            let mut state = self.state.write().await;
            state.secrets.keys.push(StoredKey { id, name, value, created_at: now_unix() });
            self.save(&state, true).await?;
        }
        Ok(self.keys().await.into_iter().find(|k| k.id == id).expect("just added"))
    }

    /// Rename a key, and replace it if a new value is given.
    pub async fn update_key(&self, id: Uuid, input: KeyInput) -> Result<KeyInfo, StoreError> {
        let name = clean_key_name(&input.name)?;
        let value =
            input.value.as_deref().filter(|v| !v.trim().is_empty()).map(clean_key_value).transpose()?;
        {
            let mut state = self.state.write().await;
            let key = state.secrets.keys.iter_mut().find(|k| k.id == id).ok_or(StoreError::NoSuchKey)?;
            key.name = name;
            if let Some(value) = value {
                key.value = value;
            }
            self.save(&state, true).await?;
        }
        Ok(self.keys().await.into_iter().find(|k| k.id == id).expect("exists"))
    }

    /// Delete a key; connections using it are left without one.
    pub async fn delete_key(&self, id: Uuid) -> Result<(), StoreError> {
        let mut state = self.state.write().await;
        let before = state.secrets.keys.len();
        state.secrets.keys.retain(|k| k.id != id);
        if state.secrets.keys.len() == before {
            return Err(StoreError::NoSuchKey);
        }
        for c in &mut state.connections.connections {
            if c.key_id == Some(id) {
                c.key_id = None;
            }
        }
        self.save(&state, true).await?;
        Ok(())
    }

    pub async fn list(&self) -> Vec<ConnectionInfo> {
        let state = self.state.read().await;
        state.connections.connections.iter().map(|c| info(c, &state.secrets)).collect()
    }

    async fn save(&self, state: &State, secrets_changed: bool) -> anyhow::Result<()> {
        storage::write_json(&self.connections_path, &state.connections).await?;
        if secrets_changed {
            storage::write_secret_json(&self.secrets_path, &state.secrets).await?;
        }
        Ok(())
    }

    fn check_key(secrets: &SecretsFile, key_id: Option<Uuid>) -> Result<(), StoreError> {
        match key_id {
            Some(_) if secrets.key(key_id).is_none() => Err(StoreError::NoSuchKey),
            _ => Ok(()),
        }
    }

    pub async fn create(&self, input: ConnectionInput) -> Result<ConnectionInfo, StoreError> {
        let clean = validate(input)?;
        let now = now_unix();
        let stored = StoredConnection {
            id: Uuid::new_v4(),
            name: clean.name,
            provider: clean.provider,
            model: clean.model,
            base_url: clean.base_url,
            auth_header: clean.auth_header,
            extra_headers: clean.extra_headers,
            api_version: clean.api_version,
            key_id: clean.key_id,
            created_at: now,
            updated_at: now,
        };
        let mut state = self.state.write().await;
        Self::check_key(&state.secrets, stored.key_id)?;
        let result = info(&stored, &state.secrets);
        state.connections.connections.push(stored);
        self.save(&state, false).await?;
        Ok(result)
    }

    pub async fn update(&self, id: Uuid, input: ConnectionInput) -> Result<ConnectionInfo, StoreError> {
        let clean = validate(input)?;
        let mut state = self.state.write().await;
        let State { connections, secrets } = &mut *state;
        Self::check_key(secrets, clean.key_id)?;
        let stored = connections.connections.iter_mut().find(|c| c.id == id).ok_or(StoreError::NotFound)?;
        stored.name = clean.name;
        stored.provider = clean.provider;
        stored.model = clean.model;
        stored.base_url = clean.base_url;
        stored.auth_header = clean.auth_header;
        stored.extra_headers = clean.extra_headers;
        stored.api_version = clean.api_version;
        stored.key_id = clean.key_id;
        stored.updated_at = now_unix();
        let result = info(stored, secrets);
        self.save(&state, false).await?;
        Ok(result)
    }

    /// Change only the model (switching models from a chat).
    pub async fn set_model(&self, id: Uuid, model: &str) -> Result<ConnectionInfo, StoreError> {
        let mut state = self.state.write().await;
        let State { connections, secrets } = &mut *state;
        let stored = connections.connections.iter_mut().find(|c| c.id == id).ok_or(StoreError::NotFound)?;
        model.trim().clone_into(&mut stored.model);
        stored.updated_at = now_unix();
        let result = info(stored, secrets);
        self.save(&state, false).await?;
        Ok(result)
    }

    pub async fn delete(&self, id: Uuid) -> Result<(), StoreError> {
        let mut state = self.state.write().await;
        let before = state.connections.connections.len();
        state.connections.connections.retain(|c| c.id != id);
        if state.connections.connections.len() == before {
            return Err(StoreError::NotFound);
        }
        // The key stays in the keyring.
        self.save(&state, false).await?;
        Ok(())
    }

    /// The saved connection as a provider endpoint, plus its model.
    pub async fn endpoint(&self, id: Uuid) -> Result<(Endpoint, String), StoreError> {
        let state = self.state.read().await;
        let c = state.connections.connections.iter().find(|c| c.id == id).ok_or(StoreError::NotFound)?;
        let endpoint = endpoint_for(
            c.provider,
            c.base_url.clone(),
            c.auth_header.clone(),
            &c.extra_headers,
            c.api_version.clone(),
            state.secrets.key(c.key_id).map(|k| k.value.clone()),
        );
        Ok((endpoint, c.model.clone()))
    }

    /// An endpoint for unsaved settings.
    pub async fn probe_endpoint(&self, input: ConnectionInput) -> Result<Endpoint, StoreError> {
        let mut input = input;
        if input.name.trim().is_empty() {
            input.name = "probe".into(); // the name doesn't matter here
        }
        let clean = validate(input)?;
        let credential = {
            let state = self.state.read().await;
            Self::check_key(&state.secrets, clean.key_id)?;
            state.secrets.key(clean.key_id).map(|k| k.value.clone())
        };
        Ok(endpoint_for(
            clean.provider,
            clean.base_url,
            clean.auth_header,
            &clean.extra_headers,
            clean.api_version,
            credential,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(key_id: Option<Uuid>) -> ConnectionInput {
        ConnectionInput {
            name: " My proxy ".into(),
            provider: ProviderKind::OpenAi,
            model: "m".into(),
            base_url: Some(" https://proxy.example/v1 ".into()),
            auth_header: AuthHeader::ProviderDefault,
            extra_headers: vec![HeaderPair { name: String::new(), value: String::new() }],
            api_version: None,
            key_id,
        }
    }

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("shima-conn-{}", Uuid::new_v4()))
    }

    fn load(dir: &std::path::Path) -> ConnectionStore {
        ConnectionStore::load(dir.join("connections.json"), dir.join("secrets.json")).unwrap()
    }

    #[tokio::test]
    async fn keys_are_shared_stored_apart_and_write_only() {
        let dir = temp_dir();
        let store = load(&dir);
        let key = store
            .add_key(KeyInput { name: "Work".into(), value: Some(" sk-proj-secret-12345678 ".into()) })
            .await
            .unwrap();
        assert_eq!(key.hint, "sk-…5678");
        let a = store.create(input(Some(key.id))).await.unwrap();
        let b = store.create(input(Some(key.id))).await.unwrap();
        assert_eq!(a.name, "My proxy");
        assert!(a.extra_headers.is_empty(), "blank header rows are dropped");
        assert_eq!(store.keys().await[0].used_by, [a.id, b.id]);

        let public = std::fs::read_to_string(dir.join("connections.json")).unwrap();
        assert!(!public.contains("secret"), "the key must not be in connections.json");
        assert!(std::fs::read_to_string(dir.join("secrets.json")).unwrap().contains("sk-proj-secret"));
        let (endpoint, _) = store.endpoint(b.id).await.unwrap();
        assert_eq!(endpoint.credential.as_deref(), Some("sk-proj-secret-12345678"));
        let probe = store.probe_endpoint(input(Some(key.id))).await.unwrap();
        assert_eq!(probe.credential.as_deref(), Some("sk-proj-secret-12345678"));
        assert!(matches!(store.create(input(Some(Uuid::new_v4()))).await, Err(StoreError::NoSuchKey)));

        // Unlinking a connection, or deleting it, keeps the key.
        let unlinked = store.update(a.id, input(None)).await.unwrap();
        assert_eq!(unlinked.key_id, None);
        store.delete(b.id).await.unwrap();
        assert_eq!(store.keys().await.len(), 1);
        assert!(store.keys().await[0].used_by.is_empty());

        // Deleting the key unlinks what uses it.
        store.update(a.id, input(Some(key.id))).await.unwrap();
        store.delete_key(key.id).await.unwrap();
        let reloaded = load(&dir);
        assert_eq!(reloaded.list().await[0].key_id, None);
        assert!(reloaded.keys().await.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn old_per_connection_keys_move_to_the_keyring() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b, c) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        let conn = |id: Uuid, name: &str| {
            serde_json::json!({"id": id, "name": name, "provider": "open_ai", "model": "m", "base_url": null,
                "auth_header": {"kind": "provider_default"}, "extra_headers": [], "api_version": null,
                "created_at": 0, "updated_at": 0})
        };
        let connections = serde_json::json!({"connections": [conn(a, "A"), conn(b, "B"), conn(c, "C")]});
        std::fs::write(dir.join("connections.json"), connections.to_string()).unwrap();
        let secrets =
            serde_json::json!({"credentials": {a.to_string(): "same-key", b.to_string(): "same-key"}});
        std::fs::write(dir.join("secrets.json"), secrets.to_string()).unwrap();

        let store = load(&dir);
        let keys = store.keys().await;
        assert_eq!(keys.len(), 1, "one key per distinct value");
        assert_eq!(keys[0].name, "A key");
        assert_eq!(keys[0].used_by, [a, b]);
        assert_eq!(store.list().await[2].key_id, None);
        assert!(!std::fs::read_to_string(dir.join("secrets.json")).unwrap().contains("credentials"));
        assert_eq!(load(&dir).keys().await.len(), 1, "migrates once");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn validation_errors() {
        let mut bad = input(None);
        bad.base_url = Some("ftp://x".into());
        assert!(validate(bad).is_err());

        let mut custom = input(None);
        custom.provider = ProviderKind::Custom;
        custom.base_url = None;
        assert!(validate(custom).is_err(), "custom needs a base URL");

        let mut header = input(None);
        header.extra_headers = vec![HeaderPair { name: "bad name".into(), value: "x".into() }];
        assert!(validate(header).is_err());

        let mut nameless = input(None);
        nameless.name = "  ".into();
        assert!(validate(nameless).is_err());

        assert!(clean_key_value("  ").is_err());
        assert!(clean_key_name("").is_err());
        assert_eq!(hint("short"), "•••••");
    }
}
