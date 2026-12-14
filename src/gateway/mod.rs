//! The Decision Gateway: the single path through which every model call passes.
//!
//! Nothing else in Atlas calls a model (ADR 0002). For each agent run or
//! caption the gateway routes once: it picks a model from the workspace's
//! pool and returns a rig completion model bound to it. Every call made
//! through that model goes through the [`Metered`] transport, which writes
//! one ledger entry with the tokens and the cost OpenRouter reports.

mod metered;

use std::sync::Arc;

use rig_core::{
    driver::Model,
    http_client::DynHttpClient,
    providers::openai::{OpenAIConfig, wire::{Chat, OPENROUTER}},
};
use sqlx::PgPool;
use uuid::Uuid;

pub use metered::Metered;

use crate::{
    config::Config,
    ledger::Origin,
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
}

/// How a call was routed, and why.
#[derive(Clone, Debug)]
pub struct Decision {
    pub task_type: TaskType,
    pub difficulty: f64,
    pub tier: Tier,
    pub model: String,
    pub reason: String,
}

/// A rig completion model bound to the routed pool model, metered on every call.
pub struct Routed {
    pub model: Model<Chat, Metered>,
    pub decision: Decision,
}

/// Why the gateway would not serve a call.
#[derive(Debug, thiserror::Error)]
pub enum GatewayError {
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
    http: DynHttpClient,
}

impl Gateway {
    /// A gateway that reaches OpenRouter at the configured base URL.
    pub fn new(config: &Config, db: PgPool) -> Self {
        Self { db, app_key: config.app_key, base_url: config.openrouter_url.clone(), http: rig_reqwest::shared() }
    }

    /// Routes one agent run or caption and returns a model handle for it.
    pub async fn model(&self, call: Call) -> Result<Routed, GatewayError> {
        let pool = Pool::load(&self.db, call.workspace_id).await?;
        let task_type = call.role.rules_task_type();
        let difficulty = 0.5;
        let wanted = Tier::Medium;
        let Some(chosen) = pool.pick(wanted, call.needs) else {
            return Err(GatewayError::Unservable(describe(call.needs)));
        };
        let tier = chosen.tier.unwrap_or(wanted);
        let decision = Decision {
            task_type,
            difficulty,
            tier,
            model: chosen.model.id.clone(),
            reason: format!(
                "rules: {} → {}, difficulty {difficulty:.2} → {tier} → {}",
                call.role.as_str(),
                task_type.as_str(),
                chosen.model.id
            ),
        };
        let key = workspaces::openrouter_key(&self.db, &self.app_key, call.workspace_id).await?;
        let wire = OpenAIConfig::with_key(&OPENROUTER, key).with_base_url(&self.base_url).chat(&decision.model);
        let transport = Metered::new(self.db.clone(), self.http.clone(), Arc::new(call), decision.clone());
        Ok(Routed { model: Model::new(wire, transport), decision })
    }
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
