//! The trace recorder: stores each step of a turn as it begins and ends, and emits it live.
//!
//! Agents open a step when their run is routed; `Traced` wraps every tool
//! an agent can call, so each call is a step nested under its agent. A
//! failure to store a step is logged, never fatal: the trace observes the
//! turn, it does not decide it.

use std::sync::{
    Arc,
    atomic::{AtomicI32, Ordering},
};

use futures::channel::mpsc;
use rig_agent::tool::{Tool, ToolContext};
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use super::{Event, ToolFailed};
use crate::{app::App, conversations::Turn, gateway::{Role, Routed}, trace::{self, Step}};

/// Records one turn's trace.
#[derive(Clone)]
pub(super) struct Trace {
    db: PgPool,
    workspace_id: Uuid,
    turn_id: Uuid,
    tx: mpsc::UnboundedSender<Event>,
    next: Arc<AtomicI32>,
}

/// A step that has begun, for nesting others under it and ending it.
#[derive(Clone, Copy)]
pub(super) struct Open {
    id: Uuid,
    depth: i32,
}

impl Trace {
    /// Starts recording `turn`'s trace, emitting its steps on `tx`.
    pub fn new(app: &App, turn: &Turn, tx: &mpsc::UnboundedSender<Event>) -> Self {
        Self { db: app.db.clone(), workspace_id: turn.workspace_id, turn_id: turn.id, tx: tx.clone(), next: Arc::default() }
    }

    /// Begins an agent's step, showing its routing decision.
    pub async fn agent(&self, parent: Option<Open>, role: Role, routed: &Routed) -> Open {
        let decision = &routed.decision;
        self.begin(parent, decision.id, "agent", role.as_str(), decision.reason.clone(), Some(decision.model.clone())).await
    }

    /// Wraps a tool so its every call is traced under `agent`'s step.
    pub fn wrap<T>(&self, tool: T, agent: Open) -> Traced<T> {
        Traced { tool, trace: self.clone(), agent }
    }

    /// Begins a tool call's step under the agent that made it.
    pub async fn tool(&self, parent: Open, name: &str, args: String) -> Open {
        self.begin(Some(parent), Uuid::new_v4(), "tool", name, args, None).await
    }

    async fn begin(&self, parent: Option<Open>, id: Uuid, kind: &str, name: &str, detail: String, model: Option<String>) -> Open {
        let depth = parent.map_or(0, |p| p.depth + 1);
        let step = Step {
            id,
            depth,
            kind: kind.into(),
            name: name.into(),
            detail,
            model,
            outcome: None,
            status: "running".into(),
            tokens: 0,
            cost: Decimal::ZERO,
            millis: None,
        };
        let position = self.next.fetch_add(1, Ordering::Relaxed);
        match trace::begin(&self.db, self.workspace_id, self.turn_id, parent.map(|p| p.id), position, &step).await {
            Ok(()) => {
                let _ = self.tx.unbounded_send(Event::Step(step));
            }
            Err(error) => tracing::warn!(error = format!("{error:#}"), "could not store a trace step"),
        }
        Open { id, depth }
    }

    /// Ends a step: done with an optional note, or failed with the reason.
    pub async fn end(&self, step: Open, outcome: Result<Option<String>, String>) {
        let (failed, text) = match outcome {
            Ok(note) => (false, note),
            Err(reason) => (true, Some(reason)),
        };
        match trace::end(&self.db, self.workspace_id, self.turn_id, step.id, failed, text.as_deref()).await {
            Ok(Some(step)) => {
                let _ = self.tx.unbounded_send(Event::Step(step));
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(error = format!("{error:#}"), "could not end a trace step"),
        }
    }
}

/// A tool whose every call is a step in the trace, nested under the agent that has it.
pub(super) struct Traced<T> {
    tool: T,
    trace: Trace,
    agent: Open,
}

impl<T> Tool for Traced<T>
where
    T: Tool<Output = String, Error = ToolFailed>,
    T::Args: Serialize,
{
    const NAME: &'static str = T::NAME;
    type Args = T::Args;
    type Output = String;
    type Error = ToolFailed;

    fn description(&self) -> String {
        self.tool.description()
    }

    fn parameters(&self) -> Value {
        self.tool.parameters()
    }

    async fn call(&self, context: &mut ToolContext, args: T::Args) -> Result<String, ToolFailed> {
        let shown = serde_json::to_string(&args).unwrap_or_default();
        let step = self.trace.tool(self.agent, T::NAME, shown).await;
        let result = self.tool.call(context, args).await;
        let outcome = match &result {
            Ok(output) => Ok(Some(summary(output))),
            Err(error) => Err(error.to_string()),
        };
        self.trace.end(step, outcome).await;
        result
    }
}

/// A tool's output as the trace shows it: the evidence it numbered, or its first 200 characters.
fn summary(output: &str) -> String {
    let numbered: Vec<&str> = output
        .lines()
        .filter(|line| line.starts_with('['))
        .map(|line| line.split(" (document ").next().unwrap_or(line).trim_end_matches(':'))
        .collect();
    if numbered.is_empty() {
        return output.chars().take(200).collect();
    }
    numbered.join("; ")
}
