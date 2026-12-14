//! Searching a workspace's knowledge, both ways ADR 0004 describes.
//!
//! `search_knowledge` is Harness retrieval: Qdrant's dense and BM25 matches
//! fused with RRF. `search_documents` is people's search: Meilisearch hybrid
//! search, grouped by document. Both embed the query locally and filter by
//! workspace, then keep only live passages: those of a document's live
//! generation, of a document that is not deleted. `sync_document` keeps
//! Meilisearch's document index in step with Postgres, which stays the
//! record of truth.

use anyhow::Result;
use serde::Serialize;
use uuid::Uuid;

use crate::{
    app::App,
    documents,
    embedder,
    meili::{DocumentRecord, PassageMatch},
    qdrant::Hit,
};

/// The workspace's passages that best match `query`, optionally only within the documents `within` lists, best first.
pub async fn search_knowledge(app: &App, workspace_id: Uuid, query: &str, within: Option<&[Uuid]>, limit: u64) -> Result<Vec<Hit>> {
    let dense = embed_query(app, query).await?;
    let mut hits = app.passages.search(workspace_id, query, dense, within, limit).await?;
    let live = documents::live_passages(&app.db, &hits.iter().map(|h| h.passage.id).collect::<Vec<_>>()).await?;
    hits.retain(|h| live.contains(&h.passage.id));
    Ok(hits)
}

/// One document's passages that matched a people's search.
#[derive(Debug, Serialize)]
pub struct DocumentMatches {
    pub document_id: Uuid,
    pub filename: String,
    pub passages: Vec<PassageMatch>,
}

/// Hybrid search over the workspace's passages, optionally only within the documents
/// `within` lists, grouped by document in order of each document's best passage.
pub async fn search_documents(
    app: &App,
    workspace_id: Uuid,
    query: &str,
    within: Option<&[Uuid]>,
    limit: usize,
) -> Result<Vec<DocumentMatches>> {
    let vector = embed_query(app, query).await?;
    let mut matches = app.search.search_passages(workspace_id, query, &vector, within, limit).await?;
    let live = documents::live_passages(&app.db, &matches.iter().map(|m| m.passage.id).collect::<Vec<_>>()).await?;
    matches.retain(|m| live.contains(&m.passage.id));
    let mut groups: Vec<DocumentMatches> = Vec::new();
    for hit in matches {
        match groups.iter_mut().find(|g| g.document_id == hit.passage.document_id) {
            Some(group) => group.passages.push(hit),
            None => {
                let Some(document) = documents::get(&app.db, workspace_id, hit.passage.document_id).await? else { continue };
                groups.push(DocumentMatches { document_id: document.id, filename: document.filename, passages: vec![hit] });
            }
        }
    }
    Ok(groups)
}

/// Writes a document's current state to the browse index.
pub async fn sync_document(app: &App, document_id: Uuid) -> Result<()> {
    let document = documents::for_job(&app.db, document_id).await?;
    app.search.put_document(&DocumentRecord::from(&document)).await
}

async fn embed_query(app: &App, query: &str) -> Result<Vec<f32>> {
    let (models, text) = (app.config.models_dir.clone(), query.to_string());
    tokio::task::spawn_blocking(move || embedder::load(&models)?.query(&text)).await?
}
