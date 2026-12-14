//! The orchestrator: plans each turn and delegates to sub-agents exposed as tools.
//!
//! It never writes the answer; the writer always does. Its one sub-agent for
//! now is the knowledge agent, reached through the `ask_knowledge_agent`
//! tool, which it may call more than once with different requests. For small
//! talk it calls nothing, and the writer gets an empty evidence set. Its run
//! is limited to five model calls. A sub-agent that fails fails the turn:
//! the orchestrator sees the failure as tool text, but it is kept and
//! returned once the orchestrator stops.

use std::sync::{Arc, Mutex};

use rig_agent::{AgentBuilder, tool::{Tool, ToolContext}};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{MAX_TURNS, Open, ToolFailed, Trace, knowledge, route_tools, settle};
use crate::{app::App, conversations::Turn, evidence::EvidenceSet, gateway::Role};

const INSTRUCTION: &str = "You are the orchestrator for Atlas, a document assistant. You plan how to answer the \
user's message; you never write the answer yourself. For a question the user's documents may answer, call \
ask_knowledge_agent with what to find; call it again with a different request if the first one found too little. \
Earlier messages are context: write each request so it stands on its own, naming what the user's message refers \
to. For greetings, thanks and other small talk, call no tool. When the evidence is gathered, or none is needed, reply \
with one short line.";

/// Plans the turn, with its `memory` of the conversation, and runs the sub-agents it delegates to, which add to `evidence`.
pub async fn orchestrate(app: &App, turn: &Turn, memory: &str, evidence: &EvidenceSet, trace: &Trace) -> anyhow::Result<()> {
    let routed = route_tools(app, turn, Role::Orchestrator, INSTRUCTION).await?;
    let step = trace.agent(None, Role::Orchestrator, &routed).await;
    let failure = Arc::new(Mutex::new(None));
    let delegate = AskKnowledgeAgent {
        app: app.clone(),
        turn: turn.clone(),
        evidence: evidence.clone(),
        trace: trace.clone(),
        orchestrator: step,
        failure: failure.clone(),
    };
    let agent = AgentBuilder::new(routed.model)
        .preamble(INSTRUCTION)
        .tool(trace.wrap(delegate, step))
        .build();
    let prompt = if memory.is_empty() { turn.question.clone() } else { format!("{memory}\nThe user's message: {}", turn.question) };
    let outcome = agent.prompt(prompt).max_turns(MAX_TURNS).await;
    let failed = failure.lock().unwrap().take();
    if let Some(error) = failed {
        trace.end(step, Err(format!("{error:#}"))).await;
        return Err(error);
    }
    settle(trace, step, outcome).await
}

#[derive(Deserialize, Serialize)]
struct Delegation {
    request: String,
}

/// The knowledge agent, as the orchestrator calls it.
struct AskKnowledgeAgent {
    app: App,
    turn: Turn,
    evidence: EvidenceSet,
    trace: Trace,
    /// The orchestrator's step, under which the knowledge agent's run is traced.
    orchestrator: Open,
    /// The first sub-agent failure, which fails the turn.
    failure: Arc<Mutex<Option<anyhow::Error>>>,
}

impl Tool for AskKnowledgeAgent {
    const NAME: &'static str = "ask_knowledge_agent";
    type Args = Delegation;
    type Output = String;
    type Error = ToolFailed;

    fn description(&self) -> String {
        "Asks the knowledge agent to find evidence in the user's documents. Returns what it found.".into()
    }

    fn parameters(&self) -> Value {
        json!({ "type": "object", "properties": {
            "request": { "type": "string", "description": "What to find, in plain words." }
        }, "required": ["request"] })
    }

    async fn call(&self, _: &mut ToolContext, args: Delegation) -> Result<String, ToolFailed> {
        let before = self.evidence.items().len();
        let gathered = knowledge::gather(&self.app, &self.turn, &args.request, &self.evidence, &self.trace, self.orchestrator).await;
        if let Err(error) = gathered {
            let shown = ToolFailed(format!("The knowledge agent failed: {error:#}"));
            self.failure.lock().unwrap().get_or_insert(error);
            return Err(shown);
        }
        let found: Vec<String> = self.evidence.items()[before..]
            .iter()
            .map(|e| format!("[{}] {}{}", e.number, e.title, e.page.map(|p| format!(", page {p}")).unwrap_or_default()))
            .collect();
        Ok(if found.is_empty() { "The knowledge agent found nothing new.".into() } else { format!("Found:\n{}", found.join("\n")) })
    }
}
