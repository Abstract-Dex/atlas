//! Usage and routing, read back from the ledger for the Usage and Routing tabs.
//!
//! Every figure is a sum or a count over one workspace's ledger entries since
//! a given time, or over its refusals, which the Decision Gateway records
//! beside the ledger because a refused call has no entry. So the tabs always
//! agree with the ledger. Jev's own calls count as usage (their purpose is
//! routing) but not as routing decisions or pool model requests. Runs pinned
//! by the model override are not routed, so they are not routing decisions
//! either, though their calls count as pool model requests.

use std::collections::BTreeMap;

use anyhow::Result;
use chrono::{DateTime, Utc};
use rust_decimal::{Decimal, prelude::ToPrimitive};
use serde::Serialize;
use sqlx::PgPool;
use uuid::Uuid;

/// Calls, tokens and cost for one model, agent role or origin.
#[derive(Clone, Debug, Default)]
pub struct Total {
    pub name: String,
    pub calls: i64,
    pub tokens: i64,
    pub cost: Decimal,
}

/// One day's tokens and cost for a model, agent role and origin, for the chart over time.
#[derive(Clone, Debug, Serialize)]
pub struct Day {
    pub day: String,
    pub model: String,
    pub role: String,
    pub origin: String,
    pub tokens: i64,
    pub cost: f64,
}

/// What a workspace spent since a time.
#[derive(Debug)]
pub struct Usage {
    pub total: Total,
    /// chat, ingestion and routing.
    pub by_origin: Vec<Total>,
    pub by_model: Vec<Total>,
    pub by_role: Vec<Total>,
    pub days: Vec<Day>,
}

/// A workspace's usage since `since`.
pub async fn usage(db: &PgPool, workspace_id: Uuid, since: DateTime<Utc>) -> Result<Usage> {
    let rows = sqlx::query!(
        r#"SELECT to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD') AS "day!", model, agent_role, purpose,
                  count(*) AS "calls!", sum(prompt_tokens + completion_tokens)::bigint AS "tokens!", sum(cost) AS "cost!"
           FROM ledger_entries WHERE workspace_id = $1 AND created_at >= $2
           GROUP BY 1, 2, 3, 4 ORDER BY 1"#,
        workspace_id,
        since
    )
    .fetch_all(db)
    .await?;
    let (mut total, mut by_origin, mut by_model, mut by_role) = (Total::default(), BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    let mut days = Vec::new();
    for row in rows {
        for (totals, name) in [(&mut by_origin, &row.purpose), (&mut by_model, &row.model), (&mut by_role, &row.agent_role)] {
            add(totals.entry(name.clone()).or_insert_with(|| Total { name: name.clone(), ..Total::default() }), row.calls, row.tokens, row.cost);
        }
        add(&mut total, row.calls, row.tokens, row.cost);
        days.push(Day {
            day: row.day,
            model: row.model,
            role: row.agent_role,
            origin: row.purpose,
            tokens: row.tokens,
            cost: row.cost.to_f64().unwrap_or_default(),
        });
    }
    Ok(Usage { total, by_origin: by_cost(by_origin), by_model: by_cost(by_model), by_role: by_cost(by_role), days })
}

fn add(total: &mut Total, calls: i64, tokens: i64, cost: Decimal) {
    total.calls += calls;
    total.tokens += tokens;
    total.cost += cost;
}

fn by_cost(totals: BTreeMap<String, Total>) -> Vec<Total> {
    let mut totals: Vec<Total> = totals.into_values().collect();
    totals.sort_by(|a, b| b.cost.cmp(&a.cost).then(b.tokens.cmp(&a.tokens)));
    totals
}

/// A call escalated to a stronger pool model, and why.
#[derive(Debug)]
pub struct Escalation {
    pub at: DateTime<Utc>,
    pub model: String,
    pub reason: String,
}

/// A request no pool model could serve, and what it needed.
#[derive(Debug)]
pub struct Unservable {
    pub at: DateTime<Utc>,
    pub agent_role: String,
    pub needs: String,
}

/// How a workspace's calls were routed since a time.
#[derive(Debug)]
pub struct Routing {
    /// Agent runs and captions routed, not counting those pinned by the model override.
    pub decisions: i64,
    /// Of those, the ones routed by rules because Jev was unavailable.
    pub rules: i64,
    /// Attempts that fell back to another pool model after a provider error.
    pub fallbacks: i64,
    pub escalation_count: i64,
    /// The latest escalations.
    pub escalations: Vec<Escalation>,
    /// Calls refused because the monthly cap was reached.
    pub cap_refusals: i64,
    pub unservable_count: i64,
    /// The latest requests the pool could not serve.
    pub unservable: Vec<Unservable>,
    /// The pool models with the most requests, with their cost.
    pub models: Vec<Total>,
    /// Routed decisions per task type, most first.
    pub task_types: Vec<(String, i64)>,
    /// Routed decisions per difficulty, easiest first.
    pub difficulties: Vec<(String, i64)>,
}

impl Routing {
    /// The share of decisions routed by rules, in percent.
    pub fn rules_percent(&self) -> i64 {
        if self.decisions == 0 { 0 } else { self.rules * 100 / self.decisions }
    }
}

/// The most rows a Routing list shows.
const LATEST: i64 = 20;

/// A workspace's routing since `since`.
pub async fn routing(db: &PgPool, workspace_id: Uuid, since: DateTime<Utc>) -> Result<Routing> {
    let counts = sqlx::query!(
        r#"SELECT count(DISTINCT run_id) FILTER (WHERE step = 'routed' AND reason NOT LIKE 'override:%') AS "decisions!",
                  count(DISTINCT run_id) FILTER (WHERE step = 'routed' AND reason LIKE 'rules:%') AS "rules!",
                  count(*) FILTER (WHERE step = 'fallback') AS "fallbacks!",
                  count(*) FILTER (WHERE step = 'escalation') AS "escalations!"
           FROM ledger_entries WHERE workspace_id = $1 AND created_at >= $2 AND purpose <> 'routing'"#,
        workspace_id,
        since
    )
    .fetch_one(db)
    .await?;
    let escalations = sqlx::query_as!(
        Escalation,
        "SELECT created_at AS at, model, reason FROM ledger_entries
         WHERE workspace_id = $1 AND created_at >= $2 AND step = 'escalation' ORDER BY created_at DESC LIMIT $3",
        workspace_id,
        since,
        LATEST
    )
    .fetch_all(db)
    .await?;
    let refusals = sqlx::query!(
        r#"SELECT count(*) FILTER (WHERE kind = 'cap') AS "cap!", count(*) FILTER (WHERE kind = 'unservable') AS "unservable!"
           FROM refusals WHERE workspace_id = $1 AND created_at >= $2"#,
        workspace_id,
        since
    )
    .fetch_one(db)
    .await?;
    let unservable = sqlx::query_as!(
        Unservable,
        "SELECT created_at AS at, agent_role, detail AS needs FROM refusals
         WHERE workspace_id = $1 AND created_at >= $2 AND kind = 'unservable' ORDER BY created_at DESC LIMIT $3",
        workspace_id,
        since,
        LATEST
    )
    .fetch_all(db)
    .await?;
    let models = sqlx::query!(
        r#"SELECT model, count(*) AS "calls!", sum(prompt_tokens + completion_tokens)::bigint AS "tokens!", sum(cost) AS "cost!"
           FROM ledger_entries WHERE workspace_id = $1 AND created_at >= $2 AND purpose <> 'routing'
           GROUP BY model ORDER BY 2 DESC, 4 DESC LIMIT 10"#,
        workspace_id,
        since
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| Total { name: r.model, calls: r.calls, tokens: r.tokens, cost: r.cost })
    .collect();
    let task_types = sqlx::query!(
        r#"SELECT task_type AS "task_type!", count(DISTINCT run_id) AS "decisions!" FROM ledger_entries
           WHERE workspace_id = $1 AND created_at >= $2 AND purpose <> 'routing' AND step = 'routed' AND task_type IS NOT NULL
           GROUP BY 1 ORDER BY 2 DESC, 1"#,
        workspace_id,
        since
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| (r.task_type, r.decisions))
    .collect();
    let difficulties = sqlx::query!(
        r#"SELECT to_char(difficulty, 'FM0.00') AS "level!", count(DISTINCT run_id) AS "decisions!" FROM ledger_entries
           WHERE workspace_id = $1 AND created_at >= $2 AND purpose <> 'routing' AND step = 'routed' AND difficulty IS NOT NULL
           GROUP BY 1 ORDER BY 1"#,
        workspace_id,
        since
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|r| (r.level, r.decisions))
    .collect();
    Ok(Routing {
        decisions: counts.decisions,
        rules: counts.rules,
        fallbacks: counts.fallbacks,
        escalation_count: counts.escalations,
        escalations,
        cap_refusals: refusals.cap,
        unservable_count: refusals.unservable,
        unservable,
        models,
        task_types,
        difficulties,
    })
}
