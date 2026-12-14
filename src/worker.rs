//! `atlas worker`: claims ingestion jobs and runs each document through the pipeline.
//!
//! One loop runs per CPU core. Each claims a job, converts the PDF, cuts it
//! into passages and stores them, captions its figures, embeds both and
//! indexes them in Qdrant and in Meilisearch, moving the document's stage as
//! it goes so the Pipeline tab can show it live. Ingesting and re-ingesting
//! are the same job: it builds the document's next generation of passages
//! beside the live one, swaps it in, then removes the old one from the
//! indexes. A re-caption job runs only the captioning stage again and
//! replaces the figure passages in place. A delete job removes a deleted
//! document from Qdrant, Meilisearch, SeaweedFS and Postgres. When any other
//! job ends, the document's browse record in Meilisearch is updated.
//! Conversion and embedding run on blocking threads.

use std::{sync::Arc, time::Duration};

use anyhow::Result;
use tokio::task::JoinHandle;

use crate::{
    app::App,
    captioning,
    converter::{Converter, PassageDraft},
    documents::{self, Document, Stage},
    embedder,
    jobs::{self, Failure, Job, Kind},
    knowledge,
    qdrant::IndexedPassage,
};

/// How long an idle loop waits before looking for work again.
const IDLE: Duration = Duration::from_millis(500);

/// Starts `loops` worker loops; they run until the process exits.
pub fn spawn(app: App, converter: Arc<Converter>, loops: usize) -> Vec<JoinHandle<()>> {
    (0..loops)
        .map(|_| {
            let (app, converter) = (app.clone(), converter.clone());
            tokio::spawn(async move {
                loop {
                    match jobs::claim(&app.db).await {
                        Ok(Some(job)) => run(&app, &converter, job).await,
                        Ok(None) => tokio::time::sleep(IDLE).await,
                        Err(error) => {
                            tracing::error!(error = format!("{error:#}"), "could not claim a job");
                            tokio::time::sleep(IDLE).await;
                        }
                    }
                }
            })
        })
        .collect()
}

/// Runs one attempt of a job and records how it ended.
async fn run(app: &App, converter: &Arc<Converter>, job: Job) {
    let outcome = match job.kind {
        Kind::Ingest | Kind::Reingest => ingest(app, converter, &job).await,
        Kind::Recaption => recaption(app, &job).await,
        Kind::Delete => remove(app, &job).await,
    };
    let recorded = match outcome {
        Ok(()) => jobs::succeed(&app.db, &job).await,
        Err(error) => {
            let message = format!("{error:#}");
            tracing::warn!(document = %job.document_id, kind = ?job.kind, attempt = job.attempt, error = message, "job failed");
            match (jobs::fail(&app.db, &job, &message, app.config.job_backoff).await, job.kind) {
                (Ok(Failure::GaveUp), Kind::Ingest) => documents::set_stage(&app.db, job.document_id, Stage::Failed, Some(&message)).await,
                (Ok(Failure::Retrying), Kind::Ingest) => {
                    let note = format!("Attempt {} of {} failed, retrying: {message}", job.attempt, jobs::MAX_ATTEMPTS);
                    documents::set_stage(&app.db, job.document_id, Stage::Uploaded, Some(&note)).await
                }
                // A failed re-caption or re-ingest leaves the document indexed as it was.
                (Ok(Failure::GaveUp), Kind::Recaption) => {
                    documents::set_stage(&app.db, job.document_id, Stage::Indexed, Some(&format!("Re-caption failed: {message}"))).await
                }
                (Ok(Failure::GaveUp), Kind::Reingest) => {
                    documents::set_stage(&app.db, job.document_id, Stage::Indexed, Some(&format!("Re-ingest failed: {message}"))).await
                }
                // A deleted document stays hidden whatever happens to its job.
                (Ok(_), _) => Ok(()),
                (Err(error), _) => Err(error),
            }
        }
    };
    let synced = match recorded {
        Ok(()) if job.kind == Kind::Delete => Ok(()),
        Ok(()) => knowledge::sync_document(app, job.document_id).await,
        Err(error) => Err(error),
    };
    if let Err(error) = synced {
        tracing::error!(error = format!("{error:#}"), "could not record a job's outcome");
    }
}

/// Builds the document's next generation of passages beside the live one, then swaps it in.
/// A failed attempt leaves the live generation as it was; the next attempt discards what it built.
async fn ingest(app: &App, converter: &Arc<Converter>, job: &Job) -> Result<()> {
    let live = documents::for_job(&app.db, job.document_id).await?;
    forget(app, documents::discard_unfinished(&app.db, live.id).await?).await?;
    let document = Document { generation: live.generation + 1, ..live };
    documents::set_stage(&app.db, document.id, Stage::Converting, None).await?;
    let pdf = app.storage.get(&document.storage_key).await?;
    let worker = converter.clone();
    let converted = tokio::task::spawn_blocking(move || worker.convert(&pdf)).await??;

    documents::set_stage(&app.db, document.id, Stage::Chunking, None).await?;
    let (worker, converted) = (converter.clone(), Arc::new(converted));
    let source = converted.clone();
    let passages = tokio::task::spawn_blocking(move || worker.passages(&source)).await?;
    let ids = documents::store_conversion(&app.db, &app.storage, &document, &converted, &passages).await?;
    let (page_count, passage_count) = (converted.pages.len() as i32, passages.len() as i32);

    documents::set_stage(&app.db, document.id, Stage::Captioning, None).await?;
    let figures = captioning::caption(app, &document).await?;

    documents::set_stage(&app.db, document.id, Stage::Embedding, None).await?;
    let mut drafts: Vec<(uuid::Uuid, PassageDraft, String)> = passages.into_iter().zip(ids).map(|(p, id)| (id, p, "passage".into())).collect();
    drafts.extend(figures.into_iter().map(figure_draft));
    let indexed = embed(app, &document, drafts).await?;

    // Searches keep only live passages, so the new ones stay hidden until the swap.
    documents::set_stage(&app.db, document.id, Stage::Indexing, None).await?;
    app.search.upsert_passages(&indexed).await?;
    app.passages.upsert(indexed).await?;
    let old = documents::swap(&app.db, &document, page_count, passage_count).await?;
    forget(app, old).await?;
    documents::set_stage(&app.db, document.id, Stage::Indexed, None).await
}

/// Removes passages from both indexes.
async fn forget(app: &App, ids: Vec<uuid::Uuid>) -> Result<()> {
    app.search.delete_passage_ids(&ids).await?;
    app.passages.delete_ids(&ids).await
}

/// Removes a deleted document from Qdrant, Meilisearch, SeaweedFS and, last, Postgres.
async fn remove(app: &App, job: &Job) -> Result<()> {
    let document = documents::for_job(&app.db, job.document_id).await?;
    app.passages.delete_document(document.id).await?;
    app.search.delete_passages(document.id).await?;
    app.search.delete_document(document.id).await?;
    // The original and the figure crops.
    app.storage.delete_prefix(&format!("{}/documents/{}", document.workspace_id, document.id)).await?;
    documents::purge(&app.db, document.id).await
}

/// Captions an indexed document's figures again. Each figure keeps its passage id,
/// so the new captions replace the old ones in both indexes, with no gap and no duplicate.
async fn recaption(app: &App, job: &Job) -> Result<()> {
    let document = documents::for_job(&app.db, job.document_id).await?;
    documents::set_stage(&app.db, document.id, Stage::Captioning, None).await?;
    let figures = captioning::caption(app, &document).await?;
    documents::set_stage(&app.db, document.id, Stage::Embedding, None).await?;
    let indexed = embed(app, &document, figures.into_iter().map(figure_draft).collect()).await?;
    documents::set_stage(&app.db, document.id, Stage::Indexing, None).await?;
    app.search.upsert_passages(&indexed).await?;
    app.passages.upsert(indexed).await?;
    documents::set_stage(&app.db, document.id, Stage::Indexed, None).await
}

/// A figure's caption as a passage to embed: its id, its text and region, and its kind.
fn figure_draft(figure: captioning::Captioned) -> (uuid::Uuid, PassageDraft, String) {
    let draft = PassageDraft { text: figure.text, headings: Vec::new(), regions: vec![figure.region] };
    (figure.passage_id, draft, "figure".into())
}

/// Embeds passages locally and returns them ready to index.
async fn embed(app: &App, document: &Document, drafts: Vec<(uuid::Uuid, PassageDraft, String)>) -> Result<Vec<IndexedPassage>> {
    let texts: Vec<String> = drafts.iter().map(|(_, p, _)| contextualize(p)).collect();
    let models = app.config.models_dir.clone();
    let vectors = tokio::task::spawn_blocking(move || embedder::load(&models)?.passages(&texts)).await??;
    Ok(drafts
        .into_iter()
        .zip(vectors)
        .map(|((id, passage, kind), dense)| IndexedPassage {
            id,
            workspace_id: document.workspace_id,
            document_id: document.id,
            text: passage.text,
            headings: passage.headings,
            regions: passage.regions,
            kind,
            dense,
        })
        .collect())
}

/// What a passage is embedded as: the headings above it, then its text.
fn contextualize(passage: &PassageDraft) -> String {
    let mut parts = passage.headings.clone();
    parts.push(passage.text.clone());
    parts.join("\n")
}
