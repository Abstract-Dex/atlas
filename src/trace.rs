//! The trace of a turn: every agent run and tool call, nested, as stored in Postgres.
//!
//! The Harness records each step as it begins and ends, and the Chat tab
//! shows the steps live and under each past reply. An agent step's id is the
//! id of its run's routing decision, which the ledger stores as `run_id`, so
//! its model, tokens and cost are read from the ledger, never copied.

use anyhow::Result;
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

/// One agent run or tool call in a trace.
#[derive(Clone, Debug)]
pub struct Step {
    /// For an agent, its run's id.
    pub id: Uuid,
    /// How deeply it is nested: 0 for an agent the Harness ran itself.
    pub depth: i32,
    /// agent or tool.
    pub kind: String,
    /// The agent's role, or the tool's name.
    pub name: String,
    /// An agent's routing reason (the latest, after a fallback), or a tool's arguments.
    pub detail: String,
    /// The model an agent ran on.
    pub model: Option<String>,
    /// What a tool returned or an agent noted, or why the step failed.
    pub outcome: Option<String>,
    /// running, done or failed.
    pub status: String,
    /// Tokens an agent's model calls used, routing included.
    pub tokens: i64,
    /// What an agent's model calls cost, in USD.
    pub cost: Decimal,
    /// How long it took, once it ended.
    pub millis: Option<i64>,
}

/// Stores a step that has begun, under `parent_id`, at `position` in the turn's trace.
pub async fn begin(db: &PgPool, workspace_id: Uuid, turn_id: Uuid, parent_id: Option<Uuid>, position: i32, step: &Step) -> Result<()> {
    sqlx::query!(
        "INSERT INTO trace_steps (id, turn_id, workspace_id, parent_id, position, depth, kind, name, detail, model, status)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        step.id,
        turn_id,
        workspace_id,
        parent_id,
        position,
        step.depth,
        step.kind,
        step.name,
        step.detail,
        step.model,
        step.status,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Marks a step done or failed with its outcome, and returns it as it now reads.
pub async fn end(db: &PgPool, workspace_id: Uuid, turn_id: Uuid, id: Uuid, failed: bool, outcome: Option<&str>) -> Result<Option<Step>> {
    let status = if failed { "failed" } else { "done" };
    sqlx::query!(
        "UPDATE trace_steps SET status = $3, outcome = $4, finished_at = now() WHERE id = $1 AND workspace_id = $2",
        id,
        workspace_id,
        status,
        outcome
    )
    .execute(db)
    .await?;
    Ok(steps(db, workspace_id, turn_id, Some(id)).await?.pop())
}

/// A turn's trace, in the order its steps began.
pub async fn load(db: &PgPool, workspace_id: Uuid, turn_id: Uuid) -> Result<Vec<Step>> {
    steps(db, workspace_id, turn_id, None).await
}

async fn steps(db: &PgPool, workspace_id: Uuid, turn_id: Uuid, only: Option<Uuid>) -> Result<Vec<Step>> {
    let steps = sqlx::query_as!(
        Step,
        r#"SELECT s.id, s.depth, s.kind, s.name, s.outcome, s.status,
                  -- After a fallback, the run's latest reason explains its latest model.
                  COALESCE((SELECT l.reason FROM ledger_entries l
                            WHERE l.run_id = s.id AND l.workspace_id = s.workspace_id AND l.purpose <> 'routing'
                            ORDER BY l.created_at DESC LIMIT 1), s.detail) AS "detail!",
                  COALESCE((SELECT l.model FROM ledger_entries l
                            WHERE l.run_id = s.id AND l.workspace_id = s.workspace_id AND l.purpose <> 'routing'
                            ORDER BY l.created_at DESC LIMIT 1), s.model) AS model,
                  (SELECT COALESCE(SUM(l.prompt_tokens + l.completion_tokens), 0) FROM ledger_entries l
                   WHERE l.run_id = s.id AND l.workspace_id = s.workspace_id)::bigint AS "tokens!",
                  (SELECT COALESCE(SUM(l.cost), 0) FROM ledger_entries l
                   WHERE l.run_id = s.id AND l.workspace_id = s.workspace_id) AS "cost!",
                  (EXTRACT(EPOCH FROM s.finished_at - s.started_at) * 1000)::bigint AS millis
           FROM trace_steps s
           WHERE s.workspace_id = $1 AND s.turn_id = $2 AND ($3::uuid IS NULL OR s.id = $3)
           ORDER BY s.position"#,
        workspace_id,
        turn_id,
        only
    )
    .fetch_all(db)
    .await?;
    Ok(steps)
}
