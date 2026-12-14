//! Knowledge retrieval for the Harness: the function behind the knowledge
//! agent's `search_knowledge` tool.
//!
//! It embeds the query locally and asks Qdrant for dense and BM25 matches,
//! fused with RRF and filtered to the workspace (ADR 0004).

use anyhow::Result;
use uuid::Uuid;

use crate::{app::App, embedder, qdrant::Hit};

/// The workspace's passages that best match `query`, best first.
pub async fn search_knowledge(app: &App, workspace_id: Uuid, query: &str, limit: u64) -> Result<Vec<Hit>> {
    let (models, text) = (app.config.models_dir.clone(), query.to_string());
    let dense = tokio::task::spawn_blocking(move || embedder::load(&models)?.query(&text)).await??;
    app.passages.search(workspace_id, query, dense, limit).await
}
