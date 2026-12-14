//! Boots a process: connects to every service and creates what is missing.
//!
//! On every boot `atlas serve` runs migrations and creates the bucket, the
//! Qdrant collection and the Meilisearch indexes if they do not exist, so a
//! fresh install needs no setup step beyond `atlas init`.

use std::{future::Future, time::Duration};

use anyhow::Result;
use sqlx::PgPool;

use crate::{config::Config, db, gateway::Gateway, meili::Search, openrouter::OpenRouter, qdrant::Passages, storage::Storage};

/// Connected handles on every service, shared by request handlers and workers.
#[derive(Clone)]
pub struct App {
    pub config: Config,
    pub db: PgPool,
    pub storage: Storage,
    pub passages: Passages,
    pub search: Search,
    pub openrouter: OpenRouter,
    pub gateway: Gateway,
}

impl App {
    /// Connects to every service, waiting for them to come up, and creates missing resources.
    pub async fn start(config: Config) -> Result<Self> {
        let db = retry("postgres", || db::connect(&config.database_url)).await?;
        let storage = Storage::new(&config.s3)?;
        retry("seaweedfs", || storage.ensure_bucket()).await?;
        let passages = Passages::new(&config.qdrant_url, config.qdrant_api_key.clone(), &config.prefix)?;
        retry("qdrant", || passages.ensure_collection()).await?;
        let search = Search::new(&config.meili_url, config.meili_key.clone(), &config.prefix)?;
        retry("meilisearch", || search.ensure_indexes()).await?;
        let openrouter = OpenRouter::new(&config.openrouter_url);
        let gateway = Gateway::new(&config, db.clone());
        Ok(Self { config, db, storage, passages, search, openrouter, gateway })
    }
}

/// Services start in any order under Compose, so each first contact is retried for about a minute.
async fn retry<T, F: Future<Output = Result<T>>>(service: &str, mut attempt: impl FnMut() -> F) -> Result<T> {
    let mut tries = 0;
    loop {
        match attempt().await {
            Ok(value) => return Ok(value),
            Err(error) if tries < 30 => {
                tries += 1;
                tracing::warn!(service, %error, "not ready, retrying");
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Err(error) => return Err(error.context(format!("{service} unavailable"))),
        }
    }
}
