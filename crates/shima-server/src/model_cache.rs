//! The models each provider lists, fetched once and kept.
//!
//! Lists are kept by endpoint (provider, address, key, headers), not by
//! connection: connections to the same account share one list, and a list
//! fetched while editing a connection is the one its chats then use. A list
//! is fetched again only when asked to (the refresh button in AI
//! Connections), or after the server restarts. Failures aren't kept.

use std::collections::HashMap;

use shima_protocol::connections::ModelInfo;
use shima_providers::{Endpoint, ProviderError, reqwest};
use tokio::sync::Mutex;

#[derive(Default)]
pub struct ModelCache {
    lists: Mutex<HashMap<Endpoint, Vec<ModelInfo>>>,
}

impl ModelCache {
    /// The endpoint's models: the kept list, unless `refresh` or there is none.
    pub async fn get(
        &self,
        http: &reqwest::Client,
        endpoint: Endpoint,
        refresh: bool,
    ) -> Result<Vec<ModelInfo>, ProviderError> {
        if !refresh && let Some(list) = self.lists.lock().await.get(&endpoint) {
            return Ok(list.clone());
        }
        // Not holding the lock while asking: other endpoints' lists stay
        // available meanwhile.
        let list = shima_providers::list_models(http, &endpoint).await?;
        self.lists.lock().await.insert(endpoint, list.clone());
        Ok(list)
    }
}
