//! The ingestion queue: jobs in Postgres, claimed with `FOR UPDATE SKIP LOCKED`.
//!
//! Any number of `atlas worker` processes may claim at once and never get the
//! same job. A job ingests a document, ingests it again, captions its
//! figures again, or removes a deleted document from every store. A job gets three attempts with exponential backoff, then fails.
//! A job left running by a worker that died is claimed again after an hour.

use std::time::Duration;

use anyhow::Result;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// Attempts before a job is marked failed.
pub const MAX_ATTEMPTS: i32 = 3;

/// What a job does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Convert, chunk, caption, embed and index a document.
    Ingest,
    /// Caption a document's figures again, replacing their passages.
    Recaption,
    /// Ingest an indexed document again, swapping in its new passages once they are indexed.
    Reingest,
    /// Remove a deleted document from every store.
    Delete,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Ingest => "ingest",
            Kind::Recaption => "recaption",
            Kind::Reingest => "reingest",
            Kind::Delete => "delete",
        }
    }

    fn parse(name: &str) -> Kind {
        match name {
            "recaption" => Kind::Recaption,
            "reingest" => Kind::Reingest,
            "delete" => Kind::Delete,
            _ => Kind::Ingest,
        }
    }
}

/// A claimed job.
#[derive(Debug, Clone)]
pub struct Job {
    pub id: Uuid,
    pub document_id: Uuid,
    pub kind: Kind,
    /// This attempt's number, from 1.
    pub attempt: i32,
}

/// What became of a failed attempt.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// Queued again after the backoff.
    Retrying,
    /// Out of attempts: the job is failed until someone retries it.
    GaveUp,
}

/// Queues a job of `kind` for a document.
pub async fn enqueue(conn: &mut PgConnection, document_id: Uuid, kind: Kind) -> Result<()> {
    sqlx::query!("INSERT INTO jobs (document_id, kind) VALUES ($1, $2)", document_id, kind.as_str()).execute(conn).await?;
    Ok(())
}

/// Claims the oldest ready job, if any.
pub async fn claim(db: &PgPool) -> Result<Option<Job>> {
    let row = sqlx::query!(
        "UPDATE jobs SET state = 'running', attempts = attempts + 1, started_at = now()
         WHERE id = (
             SELECT id FROM jobs
             WHERE (state = 'queued' AND run_after <= now())
                OR (state = 'running' AND started_at < now() - interval '1 hour')
             ORDER BY run_after
             FOR UPDATE SKIP LOCKED
             LIMIT 1)
         RETURNING id, document_id, kind, attempts"
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| Job { id: r.id, document_id: r.document_id, kind: Kind::parse(&r.kind), attempt: r.attempts }))
}

/// Marks a job done.
pub async fn succeed(db: &PgPool, job: &Job) -> Result<()> {
    sqlx::query!("UPDATE jobs SET state = 'done', last_error = NULL WHERE id = $1", job.id).execute(db).await?;
    Ok(())
}

/// Records a failed attempt: queued again after `backoff` doubled per attempt, or failed for good.
pub async fn fail(db: &PgPool, job: &Job, error: &str, backoff: Duration) -> Result<Failure> {
    if job.attempt >= MAX_ATTEMPTS {
        sqlx::query!("UPDATE jobs SET state = 'failed', last_error = $2 WHERE id = $1", job.id, error).execute(db).await?;
        return Ok(Failure::GaveUp);
    }
    let delay = backoff * 2u32.pow(job.attempt as u32 - 1);
    sqlx::query!(
        "UPDATE jobs SET state = 'queued', last_error = $2, run_after = now() + make_interval(secs => $3) WHERE id = $1",
        job.id,
        error,
        delay.as_secs_f64()
    )
    .execute(db)
    .await?;
    Ok(Failure::Retrying)
}

/// Gives a failed job a fresh set of attempts.
pub async fn retry(db: &PgPool, document_id: Uuid) -> Result<()> {
    sqlx::query!(
        "UPDATE jobs SET state = 'queued', attempts = 0, run_after = now() WHERE document_id = $1 AND state = 'failed'",
        document_id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Jobs waiting to run, for the Pipeline tab.
pub async fn queue_depth(db: &PgPool, workspace_id: Uuid) -> Result<i64> {
    let depth = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM jobs j JOIN documents d ON d.id = j.document_id
           WHERE d.workspace_id = $1 AND j.state = 'queued'"#,
        workspace_id
    )
    .fetch_one(db)
    .await?;
    Ok(depth)
}
