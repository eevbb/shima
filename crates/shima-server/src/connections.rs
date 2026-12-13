//! Saved AI provider connections (`data/connections.json`) and their
//! credentials (`data/secrets.json`, never sent to browsers).

use std::collections::HashMap;
use std::path::PathBuf;

use axum::http::{HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use shima_protocol::connections::{
    AuthHeader, ConnectionInfo, ConnectionInput, CredentialUpdate, HeaderPair, ProviderKind,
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
    created_at: i64,
    updated_at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ConnectionsFile {
    connections: Vec<StoredConnection>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SecretsFile {
    /// Connection id → API key or proxy password.
    credentials: HashMap<Uuid, String>,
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
    credential: CredentialUpdate,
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
    let credential = match input.credential {
        CredentialUpdate::Set { value } if value.trim().is_empty() => CredentialUpdate::Clear,
        CredentialUpdate::Set { value } => {
            if HeaderValue::from_str(value.trim()).is_err() {
                return Err(invalid("the API key contains invalid characters"));
            }
            CredentialUpdate::Set { value: value.trim().to_owned() }
        }
        other => other,
    };
    Ok(Clean {
        name,
        provider: input.provider,
        model: input.model.trim().to_owned(),
        base_url,
        auth_header: input.auth_header,
        extra_headers,
        api_version,
        credential,
    })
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
        has_credential: secrets.credentials.contains_key(&c.id),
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
        let connections = storage::read_json_or_default(&connections_path)?;
        let secrets = storage::read_json_or_default(&secrets_path)?;
        Ok(Self { connections_path, secrets_path, state: RwLock::new(State { connections, secrets }) })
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

    fn apply_credential(secrets: &mut SecretsFile, id: Uuid, update: CredentialUpdate) -> bool {
        match update {
            CredentialUpdate::Keep => false,
            CredentialUpdate::Clear => secrets.credentials.remove(&id).is_some(),
            CredentialUpdate::Set { value } => {
                secrets.credentials.insert(id, value);
                true
            }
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
            created_at: now,
            updated_at: now,
        };
        let mut state = self.state.write().await;
        let secrets_changed = Self::apply_credential(&mut state.secrets, stored.id, clean.credential);
        let result = info(&stored, &state.secrets);
        state.connections.connections.push(stored);
        self.save(&state, secrets_changed).await?;
        Ok(result)
    }

    pub async fn update(&self, id: Uuid, input: ConnectionInput) -> Result<ConnectionInfo, StoreError> {
        let clean = validate(input)?;
        let mut state = self.state.write().await;
        let State { connections, secrets } = &mut *state;
        let stored = connections.connections.iter_mut().find(|c| c.id == id).ok_or(StoreError::NotFound)?;
        stored.name = clean.name;
        stored.provider = clean.provider;
        stored.model = clean.model;
        stored.base_url = clean.base_url;
        stored.auth_header = clean.auth_header;
        stored.extra_headers = clean.extra_headers;
        stored.api_version = clean.api_version;
        stored.updated_at = now_unix();
        let secrets_changed = Self::apply_credential(secrets, id, clean.credential);
        let result = info(stored, secrets);
        self.save(&state, secrets_changed).await?;
        Ok(result)
    }

    pub async fn delete(&self, id: Uuid) -> Result<(), StoreError> {
        let mut state = self.state.write().await;
        let before = state.connections.connections.len();
        state.connections.connections.retain(|c| c.id != id);
        if state.connections.connections.len() == before {
            return Err(StoreError::NotFound);
        }
        let secrets_changed = state.secrets.credentials.remove(&id).is_some();
        self.save(&state, secrets_changed).await?;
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
            state.secrets.credentials.get(&id).cloned(),
        );
        Ok((endpoint, c.model.clone()))
    }

    /// An endpoint for unsaved settings. `Keep` uses the stored credential of
    /// `existing`, if given.
    pub async fn probe_endpoint(
        &self,
        existing: Option<Uuid>,
        input: ConnectionInput,
    ) -> Result<Endpoint, StoreError> {
        let mut input = input;
        if input.name.trim().is_empty() {
            input.name = "probe".into(); // the name doesn't matter here
        }
        let clean = validate(input)?;
        let credential = match clean.credential {
            CredentialUpdate::Set { value } => Some(value),
            CredentialUpdate::Clear => None,
            CredentialUpdate::Keep => match existing {
                Some(id) => self.state.read().await.secrets.credentials.get(&id).cloned(),
                None => None,
            },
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

    fn input(credential: CredentialUpdate) -> ConnectionInput {
        ConnectionInput {
            name: " My proxy ".into(),
            provider: ProviderKind::OpenAi,
            model: "m".into(),
            base_url: Some(" https://proxy.example/v1 ".into()),
            auth_header: AuthHeader::ProviderDefault,
            extra_headers: vec![HeaderPair { name: "".into(), value: "".into() }],
            api_version: None,
            credential,
        }
    }

    fn temp_store() -> (ConnectionStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!("shima-conn-{}", Uuid::new_v4()));
        let store = ConnectionStore::load(dir.join("connections.json"), dir.join("secrets.json")).unwrap();
        (store, dir)
    }

    #[tokio::test]
    async fn credentials_are_stored_apart_and_write_only() {
        let (store, dir) = temp_store();
        let created = store.create(input(CredentialUpdate::Set { value: "sk-secret".into() })).await.unwrap();
        assert_eq!(created.name, "My proxy");
        assert_eq!(created.base_url.as_deref(), Some("https://proxy.example/v1"));
        assert!(created.extra_headers.is_empty(), "blank header rows are dropped");
        assert!(created.has_credential);

        let public = std::fs::read_to_string(dir.join("connections.json")).unwrap();
        assert!(!public.contains("sk-secret"), "the secret must not be in connections.json");
        assert!(std::fs::read_to_string(dir.join("secrets.json")).unwrap().contains("sk-secret"));

        // Keep leaves it; Clear removes it.
        let kept = store.update(created.id, input(CredentialUpdate::Keep)).await.unwrap();
        assert!(kept.has_credential);
        let (endpoint, _) = store.endpoint(created.id).await.unwrap();
        assert_eq!(endpoint.credential.as_deref(), Some("sk-secret"));
        let probe = store.probe_endpoint(Some(created.id), input(CredentialUpdate::Keep)).await.unwrap();
        assert_eq!(probe.credential.as_deref(), Some("sk-secret"));
        let cleared = store.update(created.id, input(CredentialUpdate::Clear)).await.unwrap();
        assert!(!cleared.has_credential);

        // Reload from disk.
        let reloaded = ConnectionStore::load(dir.join("connections.json"), dir.join("secrets.json")).unwrap();
        assert_eq!(reloaded.list().await, vec![cleared]);
        reloaded.delete(created.id).await.unwrap();
        assert!(matches!(reloaded.delete(created.id).await, Err(StoreError::NotFound)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn validation_errors() {
        let mut bad = input(CredentialUpdate::Keep);
        bad.base_url = Some("ftp://x".into());
        assert!(validate(bad).is_err());

        let mut custom = input(CredentialUpdate::Keep);
        custom.provider = ProviderKind::Custom;
        custom.base_url = None;
        assert!(validate(custom).is_err(), "custom needs a base URL");

        let mut header = input(CredentialUpdate::Keep);
        header.extra_headers = vec![HeaderPair { name: "bad name".into(), value: "x".into() }];
        assert!(validate(header).is_err());

        let mut nameless = input(CredentialUpdate::Keep);
        nameless.name = "  ".into();
        assert!(validate(nameless).is_err());

        let blank_key = validate(input(CredentialUpdate::Set { value: "  ".into() })).ok().unwrap();
        assert_eq!(blank_key.credential, CredentialUpdate::Clear);
    }
}
