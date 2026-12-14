//! Documents: uploading them, their stage in the ingestion pipeline, and what
//! conversion made of them (pages, passages and figures).
//!
//! A document is identified by its content within a workspace, so uploading
//! the same bytes again returns the existing document. Originals live in
//! SeaweedFS under the workspace id (ADR 0001).

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, types::Json};
use uuid::Uuid;

use crate::{
    converter::{Converted, Page, PassageDraft, Region},
    jobs,
    storage::Storage,
};

/// The largest file an upload may be.
pub const MAX_BYTES: usize = 100 * 1024 * 1024;

/// Where a document is in the ingestion pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Uploaded,
    Converting,
    Chunking,
    Embedding,
    Indexing,
    Indexed,
    Failed,
}

impl Stage {
    /// The name stored and shown in the Pipeline tab.
    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Uploaded => "uploaded",
            Stage::Converting => "converting",
            Stage::Chunking => "chunking",
            Stage::Embedding => "embedding",
            Stage::Indexing => "indexing",
            Stage::Indexed => "indexed",
            Stage::Failed => "failed",
        }
    }
}

/// Why an upload was refused.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("Only PDF files can be uploaded.")]
    NotPdf,
    #[error("Files can be at most 100 MB.")]
    TooLarge,
}

/// An accepted upload.
#[derive(Debug)]
pub struct Uploaded {
    pub document_id: Uuid,
    /// Whether the workspace already had this content.
    pub existing: bool,
}

/// Stores an uploaded PDF and queues it, or returns the document that already has its content.
pub async fn upload(db: &PgPool, storage: &Storage, workspace_id: Uuid, filename: &str, bytes: Vec<u8>) -> Result<Uploaded> {
    if bytes.len() > MAX_BYTES {
        return Err(Refused::TooLarge.into());
    }
    if !bytes.starts_with(b"%PDF-") {
        return Err(Refused::NotPdf.into());
    }
    let sha256 = format!("{:x}", Sha256::digest(&bytes));
    let existing = sqlx::query_scalar!("SELECT id FROM documents WHERE workspace_id = $1 AND sha256 = $2", workspace_id, sha256)
        .fetch_optional(db)
        .await?;
    if let Some(document_id) = existing {
        return Ok(Uploaded { document_id, existing: true });
    }
    let document_id = Uuid::new_v4();
    let storage_key = format!("{workspace_id}/documents/{document_id}.pdf");
    let size = bytes.len() as i64;
    storage.put(&storage_key, bytes, "application/pdf").await?;
    let mut tx = db.begin().await?;
    let inserted = sqlx::query_scalar!(
        "INSERT INTO documents (id, workspace_id, sha256, filename, size_bytes, storage_key)
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (workspace_id, sha256) DO NOTHING RETURNING id",
        document_id,
        workspace_id,
        sha256,
        filename,
        size,
        storage_key
    )
    .fetch_optional(&mut *tx)
    .await?;
    if inserted.is_none() {
        // The same content arrived twice at once; the other upload won.
        tx.rollback().await?;
        storage.delete_prefix(&storage_key).await?;
        let document_id = sqlx::query_scalar!("SELECT id FROM documents WHERE workspace_id = $1 AND sha256 = $2", workspace_id, sha256)
            .fetch_one(db)
            .await?;
        return Ok(Uploaded { document_id, existing: true });
    }
    jobs::enqueue(&mut tx, document_id).await?;
    tx.commit().await?;
    Ok(Uploaded { document_id, existing: false })
}

/// A document as the Pipeline tab shows it.
#[derive(Debug)]
pub struct Document {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub filename: String,
    pub size_bytes: i64,
    pub storage_key: String,
    pub stage: String,
    pub timings: Value,
    pub error: Option<String>,
    pub page_count: Option<i32>,
    pub passage_count: Option<i32>,
    pub tags: Vec<String>,
    pub created_at: DateTime<Utc>,
}

impl Document {
    /// processing, indexed or failed: the stage as the Knowledge tab filters it.
    pub fn status(&self) -> &'static str {
        match self.stage.as_str() {
            "indexed" => "indexed",
            "failed" => "failed",
            _ => "processing",
        }
    }

    /// Milliseconds spent in each finished stage, in pipeline order.
    pub fn durations(&self) -> Vec<(String, i64)> {
        let order = ["uploaded", "converting", "chunking", "embedding", "indexing"];
        let mut durations: Vec<(String, i64)> = self
            .timings
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(stage, ms)| Some((stage.clone(), ms.as_i64()?)))
            .collect();
        durations.sort_by_key(|(stage, _)| order.iter().position(|s| s == stage).unwrap_or(order.len()));
        durations
    }
}

/// One document of a workspace.
pub async fn get(db: &PgPool, workspace_id: Uuid, id: Uuid) -> Result<Option<Document>> {
    Ok(sqlx::query_as!(Document, "SELECT id, workspace_id, filename, size_bytes, storage_key, stage, timings, error, page_count, passage_count, tags, created_at FROM documents WHERE id = $1 AND workspace_id = $2", id, workspace_id)
        .fetch_optional(db)
        .await?)
}

/// A workspace's documents, newest first.
pub async fn list(db: &PgPool, workspace_id: Uuid) -> Result<Vec<Document>> {
    Ok(sqlx::query_as!(Document, "SELECT id, workspace_id, filename, size_bytes, storage_key, stage, timings, error, page_count, passage_count, tags, created_at FROM documents WHERE workspace_id = $1 ORDER BY created_at DESC", workspace_id)
        .fetch_all(db)
        .await?)
}

/// A document by id alone, for the worker.
pub async fn for_job(db: &PgPool, id: Uuid) -> Result<Document> {
    Ok(sqlx::query_as!(Document, "SELECT id, workspace_id, filename, size_bytes, storage_key, stage, timings, error, page_count, passage_count, tags, created_at FROM documents WHERE id = $1", id)
        .fetch_one(db)
        .await?)
}

/// Moves a document to `stage`, recording how long the previous stage took.
pub async fn set_stage(db: &PgPool, id: Uuid, stage: Stage, error: Option<&str>) -> Result<()> {
    sqlx::query!(
        "UPDATE documents SET
            timings = CASE WHEN stage IN ('failed', $2) THEN timings
                      ELSE timings || jsonb_build_object(stage, (extract(epoch FROM now() - stage_started_at) * 1000)::bigint) END,
            stage = $2, stage_started_at = now(), error = $3
         WHERE id = $1",
        id,
        stage.as_str(),
        error
    )
    .execute(db)
    .await?;
    Ok(())
}

/// A document's pages in order, with their sizes; look the document up in its workspace first.
pub async fn pages(db: &PgPool, document_id: Uuid) -> Result<Vec<Page>> {
    Ok(sqlx::query_as!(Page, "SELECT number, width, height FROM pages WHERE document_id = $1 ORDER BY number", document_id)
        .fetch_all(db)
        .await?)
}

/// The regions of one of a workspace's passages, if it belongs to `document_id`.
pub async fn passage_regions(db: &PgPool, workspace_id: Uuid, document_id: Uuid, passage_id: Uuid) -> Result<Option<Vec<Region>>> {
    let regions = sqlx::query_scalar!(
        r#"SELECT regions AS "regions: Json<Vec<Region>>" FROM passages WHERE id = $1 AND document_id = $2 AND workspace_id = $3"#,
        passage_id,
        document_id,
        workspace_id
    )
    .fetch_optional(db)
    .await?;
    Ok(regions.map(|Json(regions)| regions))
}

/// The ids and text of a document's passages that have a region on `page`, in reading order.
pub async fn passages_on_page(db: &PgPool, workspace_id: Uuid, document_id: Uuid, page: i32) -> Result<Vec<(Uuid, String)>> {
    let rows = sqlx::query!(
        "SELECT id, text FROM passages WHERE document_id = $1 AND workspace_id = $2
           AND regions @> jsonb_build_array(jsonb_build_object('page', $3::int)) ORDER BY ordinal",
        document_id,
        workspace_id,
        page
    )
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r.text)).collect())
}

/// A document's section headings in reading order, each once.
pub async fn outline(db: &PgPool, workspace_id: Uuid, document_id: Uuid) -> Result<Vec<String>> {
    let rows = sqlx::query_scalar!(
        "SELECT headings FROM passages WHERE document_id = $1 AND workspace_id = $2 ORDER BY ordinal",
        document_id,
        workspace_id
    )
    .fetch_all(db)
    .await?;
    let mut outline: Vec<String> = Vec::new();
    for heading in rows.into_iter().flatten() {
        if !outline.contains(&heading) {
            outline.push(heading);
        }
    }
    Ok(outline)
}

/// Replaces a document's tags: trimmed, without blanks or repeats.
pub async fn set_tags(db: &PgPool, workspace_id: Uuid, id: Uuid, tags: &[String]) -> Result<()> {
    let mut clean: Vec<String> = tags.iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect();
    clean.sort();
    clean.dedup();
    sqlx::query!("UPDATE documents SET tags = $3 WHERE id = $1 AND workspace_id = $2", id, workspace_id, &clean).execute(db).await?;
    Ok(())
}

/// Queues a failed document again; false if it was not failed.
pub async fn retry(db: &PgPool, workspace_id: Uuid, id: Uuid) -> Result<bool> {
    let updated = sqlx::query!(
        "UPDATE documents SET stage = 'uploaded', stage_started_at = now(), timings = '{}', error = NULL
         WHERE id = $1 AND workspace_id = $2 AND stage = 'failed'",
        id,
        workspace_id
    )
    .execute(db)
    .await?;
    if updated.rows_affected() == 1 {
        jobs::retry(db, id).await?;
    }
    Ok(updated.rows_affected() == 1)
}

/// Replaces a document's pages, passages and figures with a conversion's; figure crops go to storage.
/// Returns the new passages' ids, in order.
pub async fn store_conversion(
    db: &PgPool,
    storage: &Storage,
    document: &Document,
    converted: &Converted,
    passages: &[PassageDraft],
) -> Result<Vec<Uuid>> {
    let mut image_keys = Vec::new();
    for (ordinal, figure) in converted.figures.iter().enumerate() {
        let key = match &figure.png {
            Some(png) => {
                let key = format!("{}/documents/{}/figures/{ordinal}.png", document.workspace_id, document.id);
                storage.put(&key, png.clone(), "image/png").await?;
                Some(key)
            }
            None => None,
        };
        image_keys.push(key);
    }
    let mut tx = db.begin().await?;
    sqlx::query!("DELETE FROM pages WHERE document_id = $1", document.id).execute(&mut *tx).await?;
    sqlx::query!("DELETE FROM passages WHERE document_id = $1", document.id).execute(&mut *tx).await?;
    sqlx::query!("DELETE FROM figures WHERE document_id = $1", document.id).execute(&mut *tx).await?;
    for page in &converted.pages {
        sqlx::query!("INSERT INTO pages (document_id, number, width, height) VALUES ($1, $2, $3, $4)", document.id, page.number, page.width, page.height)
            .execute(&mut *tx)
            .await?;
    }
    let ids: Vec<Uuid> = passages.iter().map(|_| Uuid::new_v4()).collect();
    for (ordinal, (passage, id)) in passages.iter().zip(&ids).enumerate() {
        sqlx::query!(
            "INSERT INTO passages (id, document_id, workspace_id, ordinal, text, headings, regions) VALUES ($1, $2, $3, $4, $5, $6, $7)",
            id,
            document.id,
            document.workspace_id,
            ordinal as i32,
            passage.text,
            &passage.headings,
            Json(&passage.regions) as _
        )
        .execute(&mut *tx)
        .await?;
    }
    for (ordinal, (figure, key)) in converted.figures.iter().zip(&image_keys).enumerate() {
        sqlx::query!(
            "INSERT INTO figures (document_id, workspace_id, ordinal, region, printed_caption, image_key) VALUES ($1, $2, $3, $4, $5, $6)",
            document.id,
            document.workspace_id,
            ordinal as i32,
            Json(&figure.region) as _,
            figure.caption,
            key.as_deref()
        )
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query!(
        "UPDATE documents SET page_count = $2, passage_count = $3 WHERE id = $1",
        document.id,
        converted.pages.len() as i32,
        passages.len() as i32
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ids)
}
