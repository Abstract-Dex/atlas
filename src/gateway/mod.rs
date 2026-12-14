//! The Decision Gateway: the single path through which every model call passes.
//!
//! Nothing else in Atlas calls a model (ADR 0002). For each agent run or
//! caption the gateway routes once: it picks a model from the workspace's
//! pool and returns a rig completion model bound to it. Every call made
//! through that model goes through the [`Metered`] transport, which writes
//! one ledger entry with the tokens and the cost OpenRouter reports. A call
//! pinned by the override goes to its pool model without asking Jev, and
//! never falls back or escalates to another model.

mod jev;
mod metered;

use std::sync::Arc;

use rig_core::{
    driver::Model,
    http_client::DynHttpClient,
    providers::openai::{OpenAIConfig, wire::{Chat, OPENROUTER}},
};
use sqlx::PgPool;
use uuid::Uuid;

pub use metered::{Control, Metered};

use crate::{
    config::Config,
    ledger::{self, Entry, Origin},
    monthly_cap,
    pool::{Needs, Pool, Tier},
    workspaces,
};

/// The kind of work a model call does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskType {
    Summarize,
    Extract,
    Reason,
    Code,
    Chat,
    Caption,
}

impl TaskType {
    /// Every task type.
    pub const ALL: [TaskType; 6] =
        [TaskType::Summarize, TaskType::Extract, TaskType::Reason, TaskType::Code, TaskType::Chat, TaskType::Caption];

    /// Parses a task type's name.
    pub fn parse(name: &str) -> Option<TaskType> {
        TaskType::ALL.into_iter().find(|t| t.as_str() == name)
    }

    /// The name stored in the ledger.
    pub fn as_str(self) -> &'static str {
        match self {
            TaskType::Summarize => "summarize",
            TaskType::Extract => "extract",
            TaskType::Reason => "reason",
            TaskType::Code => "code",
            TaskType::Chat => "chat",
            TaskType::Caption => "caption",
        }
    }
}

/// The agent a call works for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Orchestrator,
    Knowledge,
    Web,
    Writer,
    Captioner,
    Summarizer,
}

impl Role {
    /// The name stored in the ledger.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Orchestrator => "orchestrator",
            Role::Knowledge => "knowledge",
            Role::Web => "web",
            Role::Writer => "writer",
            Role::Captioner => "captioner",
            Role::Summarizer => "summarizer",
        }
    }

    /// The task type routing by rules assumes for this role.
    pub fn rules_task_type(self) -> TaskType {
        match self {
            Role::Orchestrator => TaskType::Reason,
            Role::Knowledge | Role::Web => TaskType::Extract,
            Role::Writer => TaskType::Chat,
            Role::Captioner => TaskType::Caption,
            Role::Summarizer => TaskType::Summarize,
        }
    }
}

/// One agent run or caption to route.
#[derive(Clone, Debug)]
pub struct Call {
    pub workspace_id: Uuid,
    pub role: Role,
    pub origin: Origin,
    /// The agent's instruction.
    pub instruction: String,
    /// The latest user message.
    pub message: String,
    pub needs: Needs,
    /// The pool model the turn is pinned to by the override, if it is.
    pub pinned: Option<String>,
}

/// How a call was routed, and why. Its id is the ledger id of the routed call's first entry.
#[derive(Clone, Debug)]
pub struct Decision {
    pub id: Uuid,
    pub task_type: TaskType,
    pub difficulty: f64,
    pub tier: Tier,
    pub model: String,
    pub reason: String,
}

/// A rig completion model bound to the routed pool model, metered on every call,
/// and the control the Harness uses to report invalid output.
pub struct Routed {
    pub model: Model<Chat, Metered>,
    pub decision: Decision,
    pub control: Control,
}

/// Why the gateway would not serve a call.
#[derive(Debug, thiserror::Error)]
pub enum GatewayError {
    #[error("Monthly cap reached: raise it in Settings")]
    CapReached,
    #[error("No model in the pool can serve this request: it needs {0}.")]
    Unservable(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// The Decision Gateway, shared by `atlas serve` and `atlas worker`.
#[derive(Clone)]
pub struct Gateway {
    db: PgPool,
    app_key: [u8; 32],
    base_url: String,
    jev_model: String,
    http: DynHttpClient,
    jev_http: reqwest::Client,
}

impl Gateway {
    /// A gateway that reaches OpenRouter at the configured base URL.
    pub fn new(config: &Config, db: PgPool) -> Self {
        Self {
            db,
            app_key: config.app_key,
            base_url: config.openrouter_url.clone(),
            jev_model: config.jev_model.clone(),
            http: rig_reqwest::shared(),
            jev_http: reqwest::Client::new(),
        }
    }

    /// Routes one agent run or caption and returns a model handle for it.
    pub async fn model(&self, call: Call) -> Result<Routed, GatewayError> {
        if !check_cap(&self.db, &call).await? {
            return Err(GatewayError::CapReached);
        }
        let pool = Pool::load(&self.db, call.workspace_id).await?;
        let policy = workspaces::routing_policy(&self.db, call.workspace_id).await?;
        let key = workspaces::openrouter_key(&self.db, &self.app_key, call.workspace_id).await?;
        let id = Uuid::new_v4();
        if let Some(pinned) = &call.pinned {
            return self.pinned(call.clone(), pool, &key, id, pinned).await;
        }
        let (task_type, difficulty, why) = match self.ask_jev(&call, &key, id).await {
            Ok(answer) => {
                let why = format!("Jev: {} (p={:.2}), difficulty {:.2}", answer.task_type.as_str(), answer.probability, answer.difficulty);
                (answer.task_type, answer.difficulty, why)
            }
            Err(error) => {
                tracing::warn!(error = format!("{error:#}"), "Jev unavailable; routing by rules");
                let task_type = call.role.rules_task_type();
                (task_type, 0.5, format!("rules: Jev unavailable; {} → {}, difficulty 0.50", call.role.as_str(), task_type.as_str()))
            }
        };
        let wanted = policy.tier(task_type, difficulty);
        let Some(chosen) = pool.pick(wanted, call.needs) else {
            let needs = describe(call.needs);
            monthly_cap::record_refusal(&self.db, call.workspace_id, "unservable", call.role.as_str(), &needs).await?;
            return Err(GatewayError::Unservable(needs));
        };
        let tier = chosen.tier.unwrap_or(wanted);
        let decision = Decision {
            id,
            task_type,
            difficulty,
            tier,
            model: chosen.model.id.clone(),
            reason: format!("{why} → {} → {tier} → {}", policy.as_str(), chosen.model.id),
        };
        let wire = OpenAIConfig::with_key(&OPENROUTER, key).with_base_url(&self.base_url).chat(&decision.model);
        let (transport, control) = Metered::new(self.db.clone(), self.http.clone(), Arc::new(call), decision.clone(), pool);
        Ok(Routed { model: Model::new(wire, transport), decision, control })
    }

    /// Hands back the pinned pool model, alone: Jev is not asked, and there is nothing to fall back to.
    async fn pinned(&self, call: Call, pool: Pool, key: &str, id: Uuid, pinned: &str) -> Result<Routed, GatewayError> {
        let chosen = pool.pinnable(pinned).map_err(|refused| GatewayError::Other(refused.into()))?.clone();
        if !call.needs.met_by(&chosen.model) {
            let needs = describe(call.needs);
            monthly_cap::record_refusal(&self.db, call.workspace_id, "unservable", call.role.as_str(), &needs).await?;
            return Err(GatewayError::Unservable(needs));
        }
        let task_type = call.role.rules_task_type();
        let tier = chosen.tier.unwrap_or(Tier::Medium);
        let decision = Decision {
            id,
            task_type,
            difficulty: 0.5,
            tier,
            model: chosen.model.id.clone(),
            reason: format!("override: pinned to {} → {tier}", chosen.model.id),
        };
        let wire = OpenAIConfig::with_key(&OPENROUTER, key).with_base_url(&self.base_url).chat(&decision.model);
        let alone = Pool { models: vec![chosen] };
        let (transport, control) = Metered::new(self.db.clone(), self.http.clone(), Arc::new(call), decision.clone(), alone);
        Ok(Routed { model: Model::new(wire, transport), decision, control })
    }

    /// Asks Jev for task type and difficulty, recording the call as routing for `routed`.
    async fn ask_jev(&self, call: &Call, key: &str, routed: Uuid) -> anyhow::Result<jev::Answer> {
        let decisions_url = format!("{}/alpha/decisions", self.base_url.trim_end_matches('/').trim_end_matches("/v1"));
        let body = jev::request_body(&self.jev_model, &call.instruction, &call.message);
        let answer = jev::ask(&self.jev_http, &decisions_url, key, &body).await?;
        let entry = Entry {
            id: Uuid::new_v4(),
            workspace_id: call.workspace_id,
            model: answer.model.clone(),
            prompt_tokens: answer.input_tokens,
            completion_tokens: answer.output_tokens,
            cost: answer.cost,
            origin: Origin::Routing(routed),
            task_type: None,
            agent_role: call.role.as_str().into(),
            tier: None,
            reason: format!("routing for {}", call.role.as_str()),
            step: "routed".into(),
            error: None,
            run_id: Some(routed),
            difficulty: None,
        };
        ledger::record(&self.db, &entry).await?;
        Ok(answer)
    }
}

/// Whether the workspace is under its monthly cap; records the refusal when it is not.
async fn check_cap(db: &PgPool, call: &Call) -> anyhow::Result<bool> {
    if !monthly_cap::spend(db, call.workspace_id).await?.reached() {
        return Ok(true);
    }
    monthly_cap::record_refusal(db, call.workspace_id, "cap", call.role.as_str(), monthly_cap::REACHED).await?;
    Ok(false)
}

fn describe(needs: Needs) -> String {
    let mut parts = Vec::new();
    if needs.tools {
        parts.push("tool calls".to_string());
    }
    if needs.vision {
        parts.push("image input".to_string());
    }
    if needs.context > 0 {
        parts.push(format!("a {}-token context", needs.context));
    }
    if parts.is_empty() { "an available model".into() } else { parts.join(" and ") }
}
