//! The Harness: the one engine that turns a question into an answer.
//!
//! Both the console chat and the API run it (ADR 0003). For now a turn is a
//! single writer run with no retrieval; the writer's model comes from the
//! Decision Gateway, like every model the Harness uses.

use futures::{StreamExt, channel::mpsc};
use rig_agent::{AgentBuilder, agent::MultiTurnStreamItem};
use rig_core::streaming::{Item, StreamEvent};

use crate::{
    app::App,
    conversations::{self, Turn},
    gateway::{Call, Role},
    ledger::Origin,
    monthly_cap,
    pool::Needs,
};

const WRITER: &str = "You are the writer for Atlas, a document assistant. Answer the user's question \
clearly and concisely. If you are not sure, say so plainly.";

/// What a turn emits while it runs.
#[derive(Debug, Clone)]
pub enum Event {
    /// A fragment of the writer's answer.
    Token(String),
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
            Ok(answer) => match conversations::finish(&app.db, turn.id, &answer).await {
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

async fn run(app: &App, turn: &Turn, tx: &mpsc::UnboundedSender<Event>) -> anyhow::Result<String> {
    let call = Call {
        workspace_id: turn.workspace_id,
        role: Role::Writer,
        origin: Origin::Turn(turn.id),
        instruction: WRITER.into(),
        message: turn.question.clone(),
        needs: Needs::default(),
    };
    let routed = app.gateway.model(call).await?;
    let writer = AgentBuilder::new(routed.model).preamble(WRITER).build();
    let mut stream = writer.prompt(turn.question.as_str()).stream();
    let mut answer = String::new();
    while let Some(item) = stream.next().await {
        match item? {
            MultiTurnStreamItem::StreamAssistantItem(Item::Event(StreamEvent::Text { text, .. })) => {
                answer.push_str(&text);
                let _ = tx.unbounded_send(Event::Token(text));
            }
            MultiTurnStreamItem::FinalResponse(_) => break,
            _ => {}
        }
    }
    Ok(answer)
}
