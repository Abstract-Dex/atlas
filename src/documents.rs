//! Documents: uploading them, their stage in the ingestion pipeline, and what
//! conversion made of them (pages, passages and figures). A figure's caption
//! is stored as a passage of kind `figure`, anchored to the figure's region,
//! so search and citations treat it like any other passage.
//!
//! A document is identified by its content within a workspace, so uploading
//! the same bytes again returns the existing document. Originals live in
//! SeaweedFS under the workspace id (ADR 0001).
//!
//! Passages and figures are built in generations. Ingestion builds the next
//! generation beside the live one and then swaps it in with one update, and
//! every read keeps only live passages, so re-ingest never shows a gap or a
//! mix of old and new. Deleting a document hides it at once; a job then
//! removes it from every store.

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
    Captioning,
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
            Stage::Captioning => "captioning",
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
    let existing = sqlx::query_scalar!("SELECT id FROM documents WHERE workspace_id = $1 AND sha256 = $2 AND deleted_at IS NULL", workspace_id, sha256)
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
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (workspace_id, sha256) WHERE deleted_at IS NULL DO NOTHING RETURNING id",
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
        let document_id = sqlx::query_scalar!("SELECT id FROM documents WHERE workspace_id = $1 AND sha256 = $2 AND deleted_at IS NULL", workspace_id, sha256)
            .fetch_one(db)
            .await?;
        return Ok(Uploaded { document_id, existing: true });
    }
    jobs::enqueue(&mut tx, document_id, jobs::Kind::Ingest).await?;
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
    /// How captioning went: how many figures were captioned, or why it was skipped.
    pub captioning: Option<String>,
    /// The live generation of its passages and figures.
    pub generation: i32,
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
        let order = ["uploaded", "converting", "chunking", "captioning", "embedding", "indexing"];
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
    Ok(sqlx::query_as!(Document, "SELECT id, workspace_id, filename, size_bytes, storage_key, stage, timings, error, page_count, passage_count, tags, created_at, captioning, generation FROM documents WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL", id, workspace_id)
        .fetch_optional(db)
        .await?)
}

/// A workspace's documents, newest first.
pub async fn list(db: &PgPool, workspace_id: Uuid) -> Result<Vec<Document>> {
    Ok(sqlx::query_as!(Document, "SELECT id, workspace_id, filename, size_bytes, storage_key, stage, timings, error, page_count, passage_count, tags, created_at, captioning, generation FROM documents WHERE workspace_id = $1 AND deleted_at IS NULL ORDER BY created_at DESC", workspace_id)
        .fetch_all(db)
        .await?)
}

/// A document by id alone, for the worker.
pub async fn for_job(db: &PgPool, id: Uuid) -> Result<Document> {
    Ok(sqlx::query_as!(Document, "SELECT id, workspace_id, filename, size_bytes, storage_key, stage, timings, error, page_count, passage_count, tags, created_at, captioning, generation FROM documents WHERE id = $1", id)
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
        r#"SELECT regions AS "regions: Json<Vec<Region>>" FROM passages WHERE id = $1 AND document_id = $2 AND workspace_id = $3
           AND generation = (SELECT generation FROM documents WHERE id = $2)"#,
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
           AND generation = (SELECT generation FROM documents WHERE id = $1) AND regions @> jsonb_build_array(jsonb_build_object('page', $3::int)) ORDER BY ordinal",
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
        "SELECT headings FROM passages WHERE document_id = $1 AND workspace_id = $2
           AND generation = (SELECT generation FROM documents WHERE id = $1) ORDER BY ordinal",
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

/// Stores a conversion's passages and figures as the document's `generation`, replacing its pages;
/// figure crops go to storage. Returns the new passages' ids, in order.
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
    for page in &converted.pages {
        sqlx::query!("INSERT INTO pages (document_id, number, width, height) VALUES ($1, $2, $3, $4)", document.id, page.number, page.width, page.height)
            .execute(&mut *tx)
            .await?;
    }
    let ids: Vec<Uuid> = passages.iter().map(|_| Uuid::new_v4()).collect();
    for (ordinal, (passage, id)) in passages.iter().zip(&ids).enumerate() {
        sqlx::query!(
            "INSERT INTO passages (id, document_id, workspace_id, ordinal, text, headings, regions, generation) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            id,
            document.id,
            document.workspace_id,
            ordinal as i32,
            passage.text,
            &passage.headings,
            Json(&passage.regions) as _,
            document.generation
        )
        .execute(&mut *tx)
        .await?;
    }
    for (ordinal, (figure, key)) in converted.figures.iter().zip(&image_keys).enumerate() {
        sqlx::query!(
            "INSERT INTO figures (document_id, workspace_id, ordinal, region, printed_caption, image_key, generation) VALUES ($1, $2, $3, $4, $5, $6, $7)",
            document.id,
            document.workspace_id,
            ordinal as i32,
            Json(&figure.region) as _,
            figure.caption,
            key.as_deref(),
            document.generation
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(ids)
}

/// Makes `next` the document's live generation, with its page and passage counts, and removes
/// the passages and figures of every other one; returns the removed passages' ids.
pub async fn swap(db: &PgPool, next: &Document, page_count: i32, passage_count: i32) -> Result<Vec<Uuid>> {
    let mut tx = db.begin().await?;
    sqlx::query!(
        "UPDATE documents SET generation = $2, page_count = $3, passage_count = $4 WHERE id = $1",
        next.id,
        next.generation,
        page_count,
        passage_count
    )
    .execute(&mut *tx)
    .await?;
    let removed = sqlx::query_scalar!("DELETE FROM passages WHERE document_id = $1 AND generation <> $2 RETURNING id", next.id, next.generation)
        .fetch_all(&mut *tx)
        .await?;
    sqlx::query!("DELETE FROM figures WHERE document_id = $1 AND generation <> $2", next.id, next.generation).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(removed)
}

/// Removes what failed attempts built after the live generation; returns the removed passages' ids.
pub async fn discard_unfinished(db: &PgPool, id: Uuid) -> Result<Vec<Uuid>> {
    let removed = sqlx::query_scalar!(
        "DELETE FROM passages WHERE document_id = $1 AND generation > (SELECT generation FROM documents WHERE id = $1) RETURNING id",
        id
    )
    .fetch_all(db)
    .await?;
    sqlx::query!("DELETE FROM figures WHERE document_id = $1 AND generation > (SELECT generation FROM documents WHERE id = $1)", id)
        .execute(db)
        .await?;
    Ok(removed)
}

/// Of the passages `ids` names, those in a live generation of a document that is not deleted.
pub async fn live_passages(db: &PgPool, ids: &[Uuid]) -> Result<std::collections::HashSet<Uuid>> {
    let live = sqlx::query_scalar!(
        "SELECT p.id FROM passages p JOIN documents d ON d.id = p.document_id
         WHERE p.id = ANY($1) AND p.generation = d.generation AND d.deleted_at IS NULL",
        ids
    )
    .fetch_all(db)
    .await?;
    Ok(live.into_iter().collect())
}

/// A stored figure, ready to caption.
#[derive(Clone, Debug)]
pub struct Figure {
    pub id: Uuid,
    pub ordinal: i32,
    pub region: Region,
    /// The caption printed in the document, if docling found one.
    pub printed_caption: Option<String>,
    /// Where its PNG crop is stored, if there is one.
    pub image_key: Option<String>,
}

/// The figures of a document's generation that have a crop, in reading order.
pub async fn figures(db: &PgPool, document: &Document) -> Result<Vec<Figure>> {
    let rows = sqlx::query!(
        r#"SELECT id, ordinal, region AS "region: Json<Region>", printed_caption, image_key FROM figures
           WHERE document_id = $1 AND generation = $2 AND image_key IS NOT NULL ORDER BY ordinal"#,
        document.id,
        document.generation
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Figure { id: r.id, ordinal: r.ordinal, region: r.region.0, printed_caption: r.printed_caption, image_key: r.image_key })
        .collect())
}

/// Stores a figure's caption as its passage, replacing the one it had; returns the passage's id,
/// which stays the same across captions so the search indexes replace it rather than add one.
pub async fn store_caption(db: &PgPool, document: &Document, figure: &Figure, caption: &str, text: &str) -> Result<Uuid> {
    let mut tx = db.begin().await?;
    sqlx::query!("UPDATE figures SET caption = $2 WHERE id = $1", figure.id, caption).execute(&mut *tx).await?;
    // Figure passages come after the text in reading order.
    let ordinal = 1_000_000 + figure.ordinal;
    let id = sqlx::query_scalar!(
        "INSERT INTO passages (document_id, workspace_id, ordinal, text, headings, regions, kind, figure_id, generation)
         VALUES ($1, $2, $3, $4, '{}', $5, 'figure', $6, $7)
         ON CONFLICT (figure_id) WHERE figure_id IS NOT NULL DO UPDATE SET text = EXCLUDED.text
         RETURNING id",
        document.id,
        document.workspace_id,
        ordinal,
        text,
        Json(vec![figure.region.clone()]) as _,
        figure.id,
        document.generation
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// Records how captioning went, for the Pipeline tab.
pub async fn set_captioning(db: &PgPool, id: Uuid, note: &str) -> Result<()> {
    sqlx::query!("UPDATE documents SET captioning = $2 WHERE id = $1", id, note).execute(db).await?;
    Ok(())
}

/// Queues a job of `kind` for one of a workspace's indexed documents; false if it is not indexed.
pub async fn enqueue_for_indexed(db: &PgPool, workspace_id: Uuid, id: Uuid, kind: jobs::Kind) -> Result<bool> {
    let mut tx = db.begin().await?;
    let indexed = sqlx::query_scalar!(
        "SELECT id FROM documents WHERE id = $1 AND workspace_id = $2 AND stage = 'indexed' AND deleted_at IS NULL",
        id,
        workspace_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .is_some();
    if indexed {
        jobs::enqueue(&mut tx, id, kind).await?;
    }
    tx.commit().await?;
    Ok(indexed)
}

/// Hides one of a workspace's documents at once and queues the job that removes it; false if there was none.
pub async fn delete(db: &PgPool, workspace_id: Uuid, id: Uuid) -> Result<bool> {
    let mut tx = db.begin().await?;
    let hidden = sqlx::query!("UPDATE documents SET deleted_at = now() WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL", id, workspace_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
        == 1;
    if hidden {
        jobs::enqueue(&mut tx, id, jobs::Kind::Delete).await?;
    }
    tx.commit().await?;
    Ok(hidden)
}

/// Removes a deleted document's rows; its pages, passages, figures and jobs go with it.
pub async fn purge(db: &PgPool, id: Uuid) -> Result<()> {
    sqlx::query!("DELETE FROM documents WHERE id = $1 AND deleted_at IS NOT NULL", id).execute(db).await?;
    Ok(())
}
