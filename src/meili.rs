//! The Meilisearch adapter: people's search over passages and documents.
//!
//! Two indexes: passages for hybrid search, and a small document index for
//! browsing and facets (ADR 0004). Passages carry the same dense vectors as
//! Qdrant, given to Meilisearch as user-provided vectors, so a query embedded
//! locally finds passages that share no keyword with it. Every record carries
//! the workspace id, and every search filters by it (ADR 0001).

use std::{collections::HashMap, time::Duration};

use anyhow::{Result, bail};
use meilisearch_sdk::{
    client::Client,
    documents::DocumentDeletionQuery,
    search::Selectors,
    settings::{Embedder, EmbedderSource, Settings},
    task_info::TaskInfo,
    tasks::Task,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{converter::Region, documents::Document, qdrant::{DENSE_DIMENSIONS, IndexedPassage}};

/// The user-provided embedder holding multilingual-e5-small vectors (ADR 0005).
const EMBEDDER: &str = "e5";
/// How much hybrid search leans on meaning over keywords: an even mix.
const SEMANTIC_RATIO: f32 = 0.5;
/// Words of passage text shown around the matches.
const CROP_WORDS: usize = 40;
/// Highlight markers: control characters that extracted text does not hold; swapped for `<mark>` after escaping.
const MARK_START: &str = "\u{2}";
const MARK_END: &str = "\u{3}";

/// Handles on Atlas's two Meilisearch indexes.
#[derive(Clone)]
pub struct Search {
    client: Client,
    passages: String,
    documents: String,
}

/// A passage as people's search returns it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PassageRecord {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub document_id: Uuid,
    pub text: String,
    pub headings: Vec<String>,
    /// The page the passage starts on.
    pub page: i32,
    pub regions: Vec<Region>,
    /// passage, or figure for a figure's caption.
    #[serde(default = "crate::qdrant::passage_kind")]
    pub kind: String,
}

/// A passage that matched, with its text cropped around the matches.
#[derive(Clone, Debug, Serialize)]
pub struct PassageMatch {
    #[serde(flatten)]
    pub passage: PassageRecord,
    /// The cropped text as HTML: escaped, with matched words in `<mark>`.
    pub highlight: String,
}

/// A document as the Knowledge tab browses it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DocumentRecord {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub filename: String,
    /// processing, indexed or failed.
    pub status: String,
    pub tags: Vec<String>,
    /// Upload time, in seconds since the epoch, so it can be filtered by range.
    pub created_at: i64,
    pub page_count: Option<i32>,
    pub passage_count: Option<i32>,
}

impl From<&Document> for DocumentRecord {
    fn from(document: &Document) -> Self {
        Self {
            id: document.id,
            workspace_id: document.workspace_id,
            filename: document.filename.clone(),
            status: document.status().into(),
            tags: document.tags.clone(),
            created_at: document.created_at.timestamp(),
            page_count: document.page_count,
            passage_count: document.passage_count,
        }
    }
}

/// Which documents to browse; `None` means any.
#[derive(Clone, Debug, Default)]
pub struct DocumentFilter {
    pub status: Option<String>,
    pub tag: Option<String>,
    /// Only documents uploaded at or after this time, in seconds since the epoch.
    pub since: Option<i64>,
}

/// A page of documents and how many match each status and tag.
#[derive(Debug, Default)]
pub struct Browse {
    pub documents: Vec<DocumentRecord>,
    pub statuses: Vec<(String, usize)>,
    pub tags: Vec<(String, usize)>,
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

    /// Creates both indexes if they are missing and applies their settings.
    pub async fn ensure_indexes(&self) -> Result<()> {
        for uid in self.index_names() {
            if self.client.get_index(uid).await.is_err() {
                self.done(self.client.create_index(uid, Some("id")).await?).await?;
            }
        }
        let embedder = Embedder { source: EmbedderSource::UserProvided, dimensions: Some(DENSE_DIMENSIONS as usize), ..Default::default() };
        let passages = Settings::new()
            .with_searchable_attributes(["text", "headings"])
            .with_filterable_attributes(["workspace_id", "document_id"])
            .with_embedders(HashMap::from([(EMBEDDER, embedder)]));
        self.done(self.client.index(&self.passages).set_settings(&passages).await?).await?;
        let documents = Settings::new()
            .with_searchable_attributes(["filename", "tags"])
            .with_filterable_attributes(["workspace_id", "status", "tags", "created_at"])
            .with_sortable_attributes(["created_at"]);
        self.done(self.client.index(&self.documents).set_settings(&documents).await?).await?;
        Ok(())
    }

    /// Replaces a document's passages, each with its dense vector.
    pub async fn index_passages(&self, document_id: Uuid, passages: &[IndexedPassage]) -> Result<()> {
        self.delete_passages(document_id).await?;
        self.upsert_passages(passages).await
    }

    /// Adds passages with their dense vectors, replacing any with the same ids.
    pub async fn upsert_passages(&self, passages: &[IndexedPassage]) -> Result<()> {
        let records: Vec<_> = passages
            .iter()
            .map(|p| {
                json!({
                    "id": p.id,
                    "workspace_id": p.workspace_id,
                    "document_id": p.document_id,
                    "text": p.text,
                    "headings": p.headings,
                    "page": p.regions.first().map_or(1, |r| r.page),
                    "regions": p.regions,
                    "kind": p.kind,
                    "_vectors": { EMBEDDER: p.dense },
                })
            })
            .collect();
        for batch in records.chunks(256) {
            self.done(self.client.index(&self.passages).add_or_replace(batch, Some("id")).await?).await?;
        }
        Ok(())
    }

    /// Removes a document's passages.
    pub async fn delete_passages(&self, document_id: Uuid) -> Result<()> {
        let index = self.client.index(&self.passages);
        let filter = format!("document_id = {}", quote(&document_id.to_string()));
        self.done(index.delete_documents_with(DocumentDeletionQuery::new(&index).with_filter(&filter)).await?).await
    }

    /// Removes passages by id.
    pub async fn delete_passage_ids(&self, ids: &[Uuid]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        self.done(self.client.index(&self.passages).delete_documents(ids).await?).await
    }

    /// Removes a document's browse record.
    pub async fn delete_document(&self, document_id: Uuid) -> Result<()> {
        self.done(self.client.index(&self.documents).delete_document(document_id).await?).await
    }

    /// Adds or updates a document's browse record.
    pub async fn put_document(&self, record: &DocumentRecord) -> Result<()> {
        self.done(self.client.index(&self.documents).add_or_replace(std::slice::from_ref(record), Some("id")).await?).await
    }

    /// Hybrid search over one workspace's passages, optionally only within the documents `within` lists, best first.
    pub async fn search_passages(
        &self,
        workspace_id: Uuid,
        query: &str,
        vector: &[f32],
        within: Option<&[Uuid]>,
        limit: usize,
    ) -> Result<Vec<PassageMatch>> {
        let mut filter = workspace(workspace_id);
        if let Some(ids) = within {
            let ids: Vec<String> = ids.iter().map(|id| quote(&id.to_string())).collect();
            filter.push_str(&format!(" AND document_id IN [{}]", ids.join(", ")));
        }
        let index = self.client.index(&self.passages);
        let crop = [("text", Some(CROP_WORDS))];
        let results = index
            .search()
            .with_query(query)
            .with_hybrid(EMBEDDER, SEMANTIC_RATIO)
            .with_vector(vector)
            .with_filter(&filter)
            .with_limit(limit)
            .with_attributes_to_crop(Selectors::Some(&crop))
            .with_attributes_to_highlight(Selectors::Some(&["text"]))
            .with_highlight_pre_tag(MARK_START)
            .with_highlight_post_tag(MARK_END)
            .execute::<PassageRecord>()
            .await?;
        Ok(results
            .hits
            .into_iter()
            .map(|hit| {
                let cropped = hit.formatted_result.as_ref().and_then(|f| f.get("text")?.as_str().map(str::to_string));
                let highlight = highlight_html(cropped.as_deref().unwrap_or(&hit.result.text));
                PassageMatch { passage: hit.result, highlight }
            })
            .collect())
    }

    /// One workspace's documents matching `filter`, newest first, with status and tag counts.
    pub async fn browse(&self, workspace_id: Uuid, filter: &DocumentFilter, limit: usize) -> Result<Browse> {
        let mut clauses = vec![workspace(workspace_id)];
        if let Some(status) = &filter.status {
            clauses.push(format!("status = {}", quote(status)));
        }
        if let Some(tag) = &filter.tag {
            clauses.push(format!("tags = {}", quote(tag)));
        }
        if let Some(since) = filter.since {
            clauses.push(format!("created_at >= {since}"));
        }
        let filter = clauses.join(" AND ");
        let index = self.client.index(&self.documents);
        let results = index
            .search()
            .with_filter(&filter)
            .with_sort(&["created_at:desc"])
            .with_facets(Selectors::Some(&["status", "tags"]))
            .with_limit(limit)
            .execute::<DocumentRecord>()
            .await?;
        let mut facets = results.facet_distribution.unwrap_or_default();
        let mut counts = |facet: &str| {
            let mut counts: Vec<(String, usize)> = facets.remove(facet).unwrap_or_default().into_iter().collect();
            counts.sort();
            counts
        };
        Ok(Browse {
            statuses: counts("status"),
            tags: counts("tags"),
            documents: results.hits.into_iter().map(|hit| hit.result).collect(),
        })
    }

    /// Waits for a Meilisearch task and turns its failure into an error.
    async fn done(&self, task: TaskInfo) -> Result<()> {
        match task.wait_for_completion(&self.client, None, Some(Duration::from_secs(120))).await? {
            Task::Failed { content } => bail!("meilisearch task failed: {}", content.error),
            _ => Ok(()),
        }
    }
}

/// The filter every query starts from.
fn workspace(workspace_id: Uuid) -> String {
    format!("workspace_id = {}", quote(&workspace_id.to_string()))
}

/// A string as a Meilisearch filter value.
fn quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Escapes cropped text for HTML, then turns the highlight markers into `<mark>`.
fn highlight_html(text: &str) -> String {
    let escaped = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    escaped.replace(MARK_START, "<mark>").replace(MARK_END, "</mark>")
}
