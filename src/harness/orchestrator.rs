//! The orchestrator: plans each turn and delegates to sub-agents exposed as tools.
//!
//! It never writes the answer; the writer always does. Its sub-agents are the
//! knowledge agent, through `ask_knowledge_agent`, and, only when the
//! workspace has web access on, the web research agent, through
//! `ask_web_research_agent`; it may call each more than once with different
//! requests. For small talk it calls nothing, and the writer gets an empty
//! evidence set. Its run is limited to five model calls. A sub-agent that
//! fails fails the turn: the orchestrator sees the failure as tool text, but
//! it is kept and returned once the orchestrator stops.

use std::sync::{Arc, Mutex};

use rig_agent::{AgentBuilder, tool::{Tool, ToolContext}};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{MAX_TURNS, Open, ToolFailed, Trace, knowledge, route_tools, settle, web};
use crate::{app::App, conversations::Turn, evidence::EvidenceSet, gateway::Role, workspaces};

const INSTRUCTION: &str = "You are the orchestrator for Atlas, a document assistant. You plan how to answer the \
user's message; you never write the answer yourself. For a question the user's documents may answer, call \
ask_knowledge_agent with what to find; call it again with a different request if the first one found too little. \
Earlier messages are context: write each request so it stands on its own, naming what the user's message refers \
to. For greetings, thanks and other small talk, call no tool. When the evidence is gathered, or none is needed, reply \
with one short line.";

/// Added to the instruction when the web research agent is offered.
const WEB: &str = " For current information, or anything the user's documents are unlikely to hold, call \
ask_web_research_agent; pass on any URL the user typed.";

/// Plans the turn, with its `memory` of the conversation, and runs the sub-agents it delegates to, which add to `evidence`.
pub async fn orchestrate(app: &App, turn: &Turn, memory: &str, evidence: &EvidenceSet, trace: &Trace) -> anyhow::Result<()> {
    let brave_key = workspaces::brave_key(&app.db, &app.config.app_key, turn.workspace_id).await?;
    let instruction = if brave_key.is_some() { format!("{INSTRUCTION}{WEB}") } else { INSTRUCTION.to_string() };
    let routed = route_tools(app, turn, Role::Orchestrator, &instruction).await?;
    let step = trace.agent(None, Role::Orchestrator, &routed).await;
    let delegate = Delegate {
        app: app.clone(),
        turn: turn.clone(),
        evidence: evidence.clone(),
        trace: trace.clone(),
        orchestrator: step,
        failure: Arc::new(Mutex::new(None)),
    };
    let mut builder = AgentBuilder::new(routed.model).preamble(&instruction).tool(trace.wrap(AskKnowledgeAgent(delegate.clone()), step));
    if let Some(brave_key) = brave_key {
        let access = web::Access { brave_key, allowed: web::AllowList::new(&turn.question) };
        builder = builder.tool(trace.wrap(AskWebResearchAgent(delegate.clone(), access), step));
    }
    let agent = builder.build();
    let prompt = if memory.is_empty() { turn.question.clone() } else { format!("{memory}\nThe user's message: {}", turn.question) };
    let outcome = agent.prompt(prompt).max_turns(MAX_TURNS).await;
    let failed = delegate.failure.lock().unwrap().take();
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

fn delegation_schema() -> Value {
    json!({ "type": "object", "properties": {
        "request": { "type": "string", "description": "What to find, in plain words." }
    }, "required": ["request"] })
}

/// What every delegation shares: the turn, its evidence set and trace, and the first sub-agent failure.
#[derive(Clone)]
struct Delegate {
    app: App,
    turn: Turn,
    evidence: EvidenceSet,
    trace: Trace,
    /// The orchestrator's step, under which sub-agent runs are traced.
    orchestrator: Open,
    /// The first sub-agent failure, which fails the turn.
    failure: Arc<Mutex<Option<anyhow::Error>>>,
}

impl Delegate {
    /// Reports a sub-agent run to the orchestrator: what it added to the evidence set, or that it failed.
    fn report(&self, agent: &str, before: usize, gathered: anyhow::Result<()>) -> Result<String, ToolFailed> {
        if let Err(error) = gathered {
            let shown = ToolFailed(format!("The {agent} failed: {error:#}"));
            self.failure.lock().unwrap().get_or_insert(error);
            return Err(shown);
        }
        let found: Vec<String> = self.evidence.items()[before..]
            .iter()
            .map(|e| match (&e.url, e.page) {
                (Some(url), _) => format!("[{}] {} ({url})", e.number, e.title),
                (None, Some(page)) => format!("[{}] {}, page {page}", e.number, e.title),
                (None, None) => format!("[{}] {}", e.number, e.title),
            })
            .collect();
        Ok(if found.is_empty() { format!("The {agent} found nothing new.") } else { format!("Found:\n{}", found.join("\n")) })
    }
}

/// The knowledge agent, as the orchestrator calls it.
struct AskKnowledgeAgent(Delegate);

impl Tool for AskKnowledgeAgent {
    const NAME: &'static str = "ask_knowledge_agent";
    type Args = Delegation;
    type Output = String;
    type Error = ToolFailed;

    fn description(&self) -> String {
        "Asks the knowledge agent to find evidence in the user's documents. Returns what it found.".into()
    }

    fn parameters(&self) -> Value {
        delegation_schema()
    }

    async fn call(&self, _: &mut ToolContext, args: Delegation) -> Result<String, ToolFailed> {
        let d = &self.0;
        let before = d.evidence.items().len();
        let gathered = knowledge::gather(&d.app, &d.turn, &args.request, &d.evidence, &d.trace, d.orchestrator).await;
        d.report("knowledge agent", before, gathered)
    }
}

/// The web research agent, as the orchestrator calls it.
struct AskWebResearchAgent(Delegate, web::Access);

impl Tool for AskWebResearchAgent {
    const NAME: &'static str = "ask_web_research_agent";
    type Args = Delegation;
    type Output = String;
    type Error = ToolFailed;

    fn description(&self) -> String {
        "Asks the web research agent to find current information on the web. Returns the web sources it found.".into()
    }

    fn parameters(&self) -> Value {
        delegation_schema()
    }

    async fn call(&self, _: &mut ToolContext, args: Delegation) -> Result<String, ToolFailed> {
        let (d, access) = (&self.0, &self.1);
        let before = d.evidence.items().len();
        let gathered = web::research(&d.app, &d.turn, access, &args.request, &d.evidence, &d.trace, d.orchestrator).await;
        d.report("web research agent", before, gathered)
    }
}
