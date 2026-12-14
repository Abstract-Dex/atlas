//! The Harness: the one engine that turns a question into a cited answer.
//!
//! Both the console chat and the API run it (ADR 0003). The orchestrator
//! plans the turn and delegates to sub-agents exposed to it as tools, which
//! gather the turn's evidence set; then the writer answers from the question
//! and that evidence only. Each agent run gets its own routing decision from
//! the Decision Gateway; the orchestrator's and the knowledge agent's runs
//! are each limited to five model calls. Before they run, the turn recalls
//! the conversation so far (see `memory`); retrieval runs again every turn,
//! within the conversation's Scope.

mod citations;
mod knowledge;
mod memory;
mod orchestrator;
mod trace;
mod web;
mod writer;

pub use citations::{cited, render};

use futures::channel::mpsc;
use rig_agent::completion::PromptError;

use crate::{
    app::App,
    conversations::{self, Turn},
    evidence::{self, Evidence, EvidenceSet},
    gateway::{Call, Role, Routed},
    ledger::Origin,
    monthly_cap,
    pool::Needs,
};
use trace::{Open, Trace};

/// The most model calls one tool-using agent run may make.
const MAX_TURNS: usize = 5;

/// Routes one tool-using agent run of a turn through the Decision Gateway.
async fn route_tools(app: &App, turn: &Turn, role: Role, instruction: &str) -> anyhow::Result<Routed> {
    let call = Call {
        workspace_id: turn.workspace_id,
        role,
        origin: Origin::Turn(turn.id),
        instruction: instruction.into(),
        message: turn.question.clone(),
        needs: Needs { tools: true, ..Needs::default() },
        pinned: turn.pinned.clone(),
    };
    Ok(app.gateway.model(call).await?)
}

/// Ends an agent's trace step from its run's outcome. Reaching the turn limit
/// ends the run normally, keeping what it gathered.
async fn settle<T>(trace: &Trace, step: Open, outcome: Result<T, PromptError>) -> anyhow::Result<()> {
    let settled = match outcome {
        Ok(_) => Ok(None),
        Err(PromptError::MaxTurns { .. }) => Ok(Some(format!("stopped at the limit of {MAX_TURNS} model calls"))),
        Err(error) => Err(anyhow::Error::from(error)),
    };
    let shown = settled.as_ref().map(Clone::clone).map_err(|error| format!("{error:#}"));
    trace.end(step, shown).await;
    settled.map(|_| ())
}

/// A tool failure the model sees as text.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
struct ToolFailed(String);

impl From<anyhow::Error> for ToolFailed {
    fn from(error: anyhow::Error) -> Self {
        tracing::warn!(error = format!("{error:#}"), "a tool failed");
        Self("The tool failed; try another.".into())
    }
}

/// What a turn emits while it runs.
#[derive(Debug, Clone)]
pub enum Event {
    /// A fragment of the writer's answer.
    Token(String),
    /// The writer starts again: its answer so far is discarded.
    Restart,
    /// A trace step began or ended.
    Step(crate::trace::Step),
    /// The answer is complete and stored.
    Done,
    /// The turn stopped; no partial answer is kept.
    Failed(String),
}

/// Answers a claimed turn in the background and streams its events.
pub fn answer(app: App, turn: Turn) -> mpsc::UnboundedReceiver<Event> {
    let (tx, rx) = mpsc::unbounded();
    tokio::spawn(async move {
        let event = match run(&app, &turn, &tx).await {
            Ok((written, items)) => match finish(&app, &turn, &written, &items).await {
                Ok(()) => Event::Done,
                Err(error) => Event::Failed(format!("{error:#}")),
            },
            Err(error) => {
                let mut message = format!("{error:#}");
                if message.contains(monthly_cap::REACHED) {
                    message = monthly_cap::REACHED.into();
                }
                tracing::warn!(turn = %turn.id, error = message, "turn failed");
                if let Err(error) = conversations::fail(&app.db, turn.id, &message).await {
                    tracing::error!(error = format!("{error:#}"), "could not mark the turn failed");
                }
                Event::Failed(message)
            }
        };
        let _ = tx.unbounded_send(event);
    });
    rx
}

async fn run(app: &App, turn: &Turn, tx: &mpsc::UnboundedSender<Event>) -> anyhow::Result<(writer::Written, Vec<Evidence>)> {
    let gathered = EvidenceSet::default();
    let trace = Trace::new(app, turn, tx);
    let memory = memory::recall(app, turn, &trace).await?;
    orchestrator::orchestrate(app, turn, &memory, &gathered, &trace).await?;
    let items = gathered.items();
    let written = writer::write(app, turn, &memory, &items, gathered.searched(), &trace, tx).await?;
    Ok((written, items))
}

/// Stores the answer and its evidence set together.
async fn finish(app: &App, turn: &Turn, written: &writer::Written, items: &[Evidence]) -> anyhow::Result<()> {
    let mut tx = app.db.begin().await?;
    evidence::store(&mut tx, turn.workspace_id, turn.id, items).await?;
    conversations::finish(&mut tx, turn.id, &written.answer, written.warning.as_deref()).await?;
    tx.commit().await?;
    Ok(())
}
