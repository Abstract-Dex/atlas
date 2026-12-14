//! The Harness: the one engine that turns a question into a cited answer.
//!
//! Both the console chat and the API run it (ADR 0003). A turn runs the
//! knowledge agent, which gathers the turn's evidence set, then the writer,
//! which answers from the question and that evidence only. Each agent gets
//! its own routing decision from the Decision Gateway.

mod citations;
mod knowledge;
mod writer;

pub use citations::{cited, render};

use futures::channel::mpsc;

use crate::{
    app::App,
    conversations::{self, Turn},
    evidence::{self, Evidence, EvidenceSet},
    monthly_cap,
};

/// What a turn emits while it runs.
#[derive(Debug, Clone)]
pub enum Event {
    /// A fragment of the writer's answer.
    Token(String),
    /// The writer starts again: its answer so far is discarded.
    Restart,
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
    knowledge::gather(app, turn, &gathered).await?;
    let items = gathered.items();
    let written = writer::write(app, turn, &items, tx).await?;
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
