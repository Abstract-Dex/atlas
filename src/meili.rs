//! The Meilisearch adapter: people's search over passages and documents.
//!
//! Two indexes: passages for hybrid search, and a small document index for
//! browsing and facets (ADR 0004). Both carry the workspace id.

use anyhow::Result;
use meilisearch_sdk::client::Client;

/// Handles on Atlas's two Meilisearch indexes.
#[derive(Clone)]
pub struct Search {
    client: Client,
    passages: String,
    documents: String,
}

impl Search {
    /// Connects to Meilisearch; `prefix` names the indexes.
    pub fn new(url: &str, key: Option<String>, prefix: &str) -> Result<Self> {
        Ok(Self {
            client: Client::new(url, key)?,
            passages: format!("{prefix}_passages"),
            documents: format!("{prefix}_documents"),
        })
    }

    /// The names of both indexes.
    pub fn index_names(&self) -> [&str; 2] {
        [&self.passages, &self.documents]
    }

    /// The underlying client, for tests and maintenance.
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Creates both indexes if they are missing.
    pub async fn ensure_indexes(&self) -> Result<()> {
        for uid in self.index_names() {
            if self.client.get_index(uid).await.is_err() {
                self.client.create_index(uid, Some("id")).await?.wait_for_completion(&self.client, None, None).await?;
            }
        }
        Ok(())
    }
}
