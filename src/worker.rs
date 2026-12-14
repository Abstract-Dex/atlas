//! `atlas worker`: claims ingestion jobs and runs each document through the pipeline.
//!
//! One loop runs per CPU core. Each claims a job, converts the PDF, cuts it
//! into passages and stores them, moving the document's stage as it goes so
//! the Pipeline tab can show it live. Conversion runs on a blocking thread.

use std::{sync::Arc, time::Duration};

use anyhow::Result;
use tokio::task::JoinHandle;

use crate::{
    app::App,
    converter::Converter,
    documents::{self, Stage},
    jobs::{self, Failure, Job},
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
    let outcome = ingest(app, converter, &job).await;
    let recorded = match outcome {
        Ok(()) => jobs::succeed(&app.db, &job).await,
        Err(error) => {
            let message = format!("{error:#}");
            tracing::warn!(document = %job.document_id, attempt = job.attempt, error = message, "ingestion failed");
            match jobs::fail(&app.db, &job, &message, app.config.job_backoff).await {
                Ok(Failure::GaveUp) => documents::set_stage(&app.db, job.document_id, Stage::Failed, Some(&message)).await,
                Ok(Failure::Retrying) => {
                    let note = format!("Attempt {} of {} failed, retrying: {message}", job.attempt, jobs::MAX_ATTEMPTS);
                    documents::set_stage(&app.db, job.document_id, Stage::Uploaded, Some(&note)).await
                }
                Err(error) => Err(error),
            }
        }
    };
    if let Err(error) = recorded {
        tracing::error!(error = format!("{error:#}"), "could not record a job's outcome");
    }
}

async fn ingest(app: &App, converter: &Arc<Converter>, job: &Job) -> Result<()> {
    let document = documents::for_job(&app.db, job.document_id).await?;
    documents::set_stage(&app.db, document.id, Stage::Converting, None).await?;
    let pdf = app.storage.get(&document.storage_key).await?;
    let worker = converter.clone();
    let converted = tokio::task::spawn_blocking(move || worker.convert(&pdf)).await??;

    documents::set_stage(&app.db, document.id, Stage::Chunking, None).await?;
    let (worker, converted) = (converter.clone(), Arc::new(converted));
    let source = converted.clone();
    let passages = tokio::task::spawn_blocking(move || worker.passages(&source)).await?;
    documents::store_conversion(&app.db, &app.storage, &document, &converted, &passages).await?;
    documents::set_stage(&app.db, document.id, Stage::Chunked, None).await
}
