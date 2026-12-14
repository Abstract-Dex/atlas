//! The ledger: one permanent entry per model call.
//!
//! Only the Decision Gateway writes it. Each entry records the model, the
//! tokens, the cost OpenRouter reported, what the call served (its purpose
//! and origin) and why it was routed that way. Usage and spend are read back
//! from it.

use anyhow::Result;
use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

/// What a model call served: a conversation turn, a document, or another call it routed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Turn(Uuid),
    Document(Uuid),
    Routing(Uuid),
}

impl Origin {
    /// The purpose stored with the entry: chat, ingestion or routing.
    pub fn purpose(self) -> &'static str {
        match self {
            Origin::Turn(_) => "chat",
            Origin::Document(_) => "ingestion",
            Origin::Routing(_) => "routing",
        }
    }

    /// The id of the turn, document or routed call.
    pub fn id(self) -> Uuid {
        match self {
            Origin::Turn(id) | Origin::Document(id) | Origin::Routing(id) => id,
        }
    }
}

/// One model call, ready to record.
#[derive(Clone, Debug)]
pub struct Entry {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub model: String,
    pub prompt_tokens: i32,
    pub completion_tokens: i32,
    pub cost: Decimal,
    pub origin: Origin,
    pub task_type: Option<String>,
    pub agent_role: String,
    pub tier: Option<String>,
    pub reason: String,
    /// How the attempt was reached: routed, fallback or escalation.
    pub step: String,
    /// Why the attempt failed, if it did.
    pub error: Option<String>,
    /// The agent run it served: the id of the run's routing decision.
    pub run_id: Option<Uuid>,
    /// The difficulty the call was routed at, from 0 to 1.
    pub difficulty: Option<f64>,
}

/// Records one model call.
pub async fn record(db: &PgPool, entry: &Entry) -> Result<()> {
    sqlx::query!(
        "INSERT INTO ledger_entries
             (id, workspace_id, model, prompt_tokens, completion_tokens, cost, purpose, origin_id,
              task_type, agent_role, tier, reason, step, error, run_id, difficulty)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)",
        entry.id,
        entry.workspace_id,
        entry.model,
        entry.prompt_tokens,
        entry.completion_tokens,
        entry.cost,
        entry.origin.purpose(),
        entry.origin.id(),
        entry.task_type,
        entry.agent_role,
        entry.tier,
        entry.reason,
        entry.step,
        entry.error,
        entry.run_id,
        entry.difficulty
    )
    .execute(db)
    .await?;
    Ok(())
}

/// What a turn's reply label shows: the writer's model and reason, and the turn's totals.
#[derive(Clone, Debug)]
pub struct TurnLabel {
    pub model: String,
    pub reason: String,
    pub tokens: i64,
    pub cost: Decimal,
}

/// The label for a turn, from the ledger entries that served it.
pub async fn turn_label(db: &PgPool, workspace_id: Uuid, turn_id: Uuid) -> Result<Option<TurnLabel>> {
    let row = sqlx::query!(
        r#"SELECT
               (SELECT model FROM ledger_entries WHERE origin_id = $2 AND agent_role = 'writer' ORDER BY created_at DESC LIMIT 1) AS model,
               (SELECT reason FROM ledger_entries WHERE origin_id = $2 AND agent_role = 'writer' ORDER BY created_at DESC LIMIT 1) AS reason,
               COALESCE(SUM(prompt_tokens + completion_tokens), 0)::bigint AS "tokens!",
               COALESCE(SUM(cost), 0) AS "cost!"
           FROM ledger_entries WHERE workspace_id = $1 AND origin_id = $2"#,
        workspace_id,
        turn_id
    )
    .fetch_one(db)
    .await?;
    Ok(match (row.model, row.reason) {
        (Some(model), Some(reason)) => Some(TurnLabel { model, reason, tokens: row.tokens, cost: row.cost }),
        _ => None,
    })
}
