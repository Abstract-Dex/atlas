//! Conversation memory: what a turn knows of the conversation before it.
//!
//! Each turn gets the earlier answered messages as text. The newest messages
//! that fit in a fixed budget are kept word for word; older ones are folded
//! into the conversation's summary by the summarizer, an agent run routed
//! through the Decision Gateway like any other, so its calls are in the
//! ledger and the trace. The summary is stored, so each message is folded
//! once. Earlier answers are given without their citation markers: their
//! evidence belonged to their own turn, and retrieval runs again every turn.

use rig_agent::AgentBuilder;

use super::{Trace, citations};
use crate::{
    app::App,
    conversations::{self, Said, Summary, Turn},
    gateway::{Call, Role},
    ledger::Origin,
    pool::Needs,
};

/// The most characters of earlier messages a turn reads word for word, about 2,000 tokens.
const BUDGET: usize = 8_000;
/// The most characters of summary a turn reads.
const SUMMARY_LIMIT: usize = 2_000;

const INSTRUCTION: &str = "You are the summarizer for Atlas, a document assistant. Summarize the conversation \
you are given in at most 150 words of plain prose. Keep what the user asked and what the answers said, with \
every name, number and document mentioned. Start from the earlier summary, if there is one.";

/// The turn's memory of its conversation as text for the agents; empty for a first question.
/// Folds messages that no longer fit the budget into the conversation's summary first.
pub async fn recall(app: &App, turn: &Turn, trace: &Trace) -> anyhow::Result<String> {
    let said = conversations::history(&app.db, turn).await?;
    let mut summary = conversations::summary(&app.db, turn.conversation_id).await?;
    let kept = keep_from(&said, BUDGET).max(summary.covers);
    if kept > summary.covers {
        summary = Summary { text: fold(app, turn, &summary.text, &said[summary.covers..kept], trace).await?, covers: kept };
        conversations::summarize(&app.db, turn.conversation_id, &summary).await?;
    }
    Ok(render(&summary.text, &said[kept..]))
}

/// Where the messages kept word for word begin: the newest that fit in `budget` characters together.
fn keep_from(said: &[Said], budget: usize) -> usize {
    let mut used = 0;
    let mut start = said.len();
    while start > 0 && used + said[start - 1].content.len() <= budget {
        used += said[start - 1].content.len();
        start -= 1;
    }
    start
}

/// Asks the summarizer for a new summary covering the old one and `older`.
async fn fold(app: &App, turn: &Turn, previous: &str, older: &[Said], trace: &Trace) -> anyhow::Result<String> {
    let call = Call {
        workspace_id: turn.workspace_id,
        role: Role::Summarizer,
        origin: Origin::Turn(turn.id),
        instruction: INSTRUCTION.into(),
        message: turn.question.clone(),
        needs: Needs::default(),
        pinned: turn.pinned.clone(),
    };
    let routed = app.gateway.model(call).await?;
    let step = trace.agent(None, Role::Summarizer, &routed).await;
    let mut prompt = String::new();
    if !previous.is_empty() {
        prompt.push_str(&format!("Earlier summary: {previous}\n\n"));
    }
    prompt.push_str(&transcript(older));
    let agent = AgentBuilder::new(routed.model).preamble(INSTRUCTION).build();
    let outcome = agent.prompt(prompt).await;
    let shown = outcome.as_ref().map(|_| None).map_err(|error| format!("{error:#}"));
    trace.end(step, shown).await;
    Ok(outcome?.output().chars().take(SUMMARY_LIMIT).collect())
}

/// The memory as the orchestrator and writer read it.
fn render(summary: &str, recent: &[Said]) -> String {
    if summary.is_empty() && recent.is_empty() {
        return String::new();
    }
    let mut text = String::from("Earlier in this conversation (context, not evidence):\n");
    if !summary.is_empty() {
        text.push_str(&format!("Summary of older messages: {summary}\n"));
    }
    text.push_str(&transcript(recent));
    text
}

fn transcript(said: &[Said]) -> String {
    said.iter()
        .map(|s| match s.role.as_str() {
            "user" => format!("User: {}\n", s.content),
            _ => format!("Assistant: {}\n", citations::strip(&s.content)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(lengths: &[usize]) -> Vec<Said> {
        lengths.iter().map(|&n| Said { role: "user".into(), content: "x".repeat(n) }).collect()
    }

    #[test]
    fn keeps_the_newest_messages_that_fit_and_folds_the_rest() {
        assert_eq!(keep_from(&said(&[]), 100), 0, "nothing to keep");
        assert_eq!(keep_from(&said(&[30, 30, 30]), 100), 0, "everything fits");
        assert_eq!(keep_from(&said(&[50, 30, 40, 30]), 100), 1, "the oldest no longer fits");
        assert_eq!(keep_from(&said(&[10, 150]), 100), 2, "a message larger than the budget is folded, and all before it");
    }
}
