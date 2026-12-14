//! The transport every gateway model call goes through.
//!
//! It wraps rig's HTTP transport for OpenRouter's chat wire and sends each
//! call to the run's current pool model. A retryable provider error records
//! the failed attempt and moves to the next model in the same tier, then up;
//! repeated invalid output, reported through [`Control`], moves up a tier.
//! Every attempt gets its own ledger entry and reason, written from the
//! reply's `usage` object (tokens and `cost`) as it passes through.

// rig's `Transport` contract returns its own (large) `ProviderError`.
#![allow(clippy::result_large_err)]

use std::{
    str::FromStr,
    sync::{Arc, Mutex},
};

use futures::{StreamExt, stream};
use rig_core::{
    driver::{Exchange, Opened, Opening, Transport},
    error::ProviderError,
    http_client::DynHttpClient,
    providers::openai::wire::Chat,
    wire::{Body, Encoded, WireFrame},
};
use rust_decimal::Decimal;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use super::{Call, Decision};
use crate::{
    ledger::{self, Entry},
    monthly_cap,
    pool::{Needs, Pool, Tier},
};

/// How the run reached its current model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Routed,
    Fallback,
    Escalation,
}

impl Step {
    fn as_str(self) -> &'static str {
        match self {
            Step::Routed => "routed",
            Step::Fallback => "fallback",
            Step::Escalation => "escalation",
        }
    }
}

/// The state of one routed agent run, shared by its transport and its [`Control`].
#[derive(Debug)]
struct Run {
    pool: Pool,
    needs: Needs,
    model: String,
    tier: Tier,
    step: Step,
    reason: String,
    tried: Vec<String>,
    invalid_outputs: u32,
    /// The decision's id, taken by the run's first entry so Jev's entry can point at it.
    first_entry: Option<Uuid>,
}

/// Lets the Harness report invalid output from a routed run.
#[derive(Clone, Debug)]
pub struct Control(Arc<Mutex<Run>>);

impl Control {
    /// Reports invalid output (a bad tool call, an unusable answer). The second report
    /// moves the run up a tier within the pool; returns whether it did.
    pub fn invalid_output(&self, detail: &str) -> bool {
        let mut run = self.0.lock().unwrap();
        run.invalid_outputs += 1;
        if run.invalid_outputs < 2 {
            return false;
        }
        let Some(next) = run.pool.escalation(run.tier, run.needs, &run.tried).map(|m| (m.model.id.clone(), m.tier)) else {
            return false;
        };
        let (model, tier) = (next.0, next.1.unwrap_or(run.tier));
        run.reason = format!("escalation: {detail}, twice on {} → {tier} → {model}", run.model);
        run.step = Step::Escalation;
        run.tried.push(model.clone());
        run.model = model;
        run.tier = tier;
        run.invalid_outputs = 0;
        true
    }

    /// The model the run's next call goes to.
    pub fn model(&self) -> String {
        self.0.lock().unwrap().model.clone()
    }
}


/// Sends a routed agent's calls and records each attempt in the ledger.
#[derive(Clone)]
pub struct Metered {
    db: PgPool,
    http: DynHttpClient,
    call: Arc<Call>,
    decision: Decision,
    run: Arc<Mutex<Run>>,
}

/// What OpenRouter reported about one reply.
#[derive(Debug, Default)]
struct Usage {
    model: Option<String>,
    prompt_tokens: i32,
    completion_tokens: i32,
    cost: Decimal,
}

impl Metered {
    pub(super) fn new(db: PgPool, http: DynHttpClient, call: Arc<Call>, decision: Decision, pool: Pool) -> (Self, Control) {
        let run = Arc::new(Mutex::new(Run {
            pool,
            needs: call.needs,
            model: decision.model.clone(),
            tier: decision.tier,
            step: Step::Routed,
            reason: decision.reason.clone(),
            tried: vec![decision.model.clone()],
            invalid_outputs: 0,
            first_entry: Some(decision.id),
        }));
        (Self { db, http, call, decision, run: run.clone() }, Control(run))
    }

    /// The ledger entry for an attempt on the run's current model.
    fn entry(&self, usage: Usage, error: Option<String>) -> Entry {
        let mut run = self.run.lock().unwrap();
        // A pinned call was never classified, so it records no task type or difficulty.
        let classified = self.call.pinned.is_none();
        Entry {
            id: run.first_entry.take().unwrap_or_else(Uuid::new_v4),
            workspace_id: self.call.workspace_id,
            model: usage.model.unwrap_or_else(|| run.model.clone()),
            prompt_tokens: usage.prompt_tokens,
            completion_tokens: usage.completion_tokens,
            cost: usage.cost,
            origin: self.call.origin,
            task_type: classified.then(|| self.decision.task_type.as_str().into()),
            agent_role: self.call.role.as_str().into(),
            tier: Some(run.tier.as_str().into()),
            reason: run.reason.clone(),
            step: run.step.as_str().into(),
            error,
            run_id: Some(self.decision.id),
            difficulty: classified.then_some(self.decision.difficulty),
        }
    }

    async fn record(&self, usage: Usage, error: Option<String>) {
        if let Err(failure) = ledger::record(&self.db, &self.entry(usage, error)).await {
            tracing::error!(error = format!("{failure:#}"), "could not write a ledger entry");
        }
    }

    /// Moves the run to the next pool model after a provider error; `false` when none is left.
    fn fall_back(&self, error: &ProviderError) -> bool {
        let mut run = self.run.lock().unwrap();
        let Some(next) = run.pool.fallback(run.tier, run.needs, &run.tried).map(|m| (m.model.id.clone(), m.tier))
        else {
            return false;
        };
        let (model, tier) = (next.0, next.1.unwrap_or(run.tier));
        let status = error.provider_response_status().map(|s| s.as_u16().to_string()).unwrap_or("no reply".into());
        run.reason = format!("fallback: provider error ({status}) on {} → {model}", run.model);
        run.step = Step::Fallback;
        run.tried.push(model.clone());
        run.model = model;
        run.tier = tier;
        true
    }

    /// Opens a reply on the current model, reading its first frame to see whether it failed.
    async fn attempt(&self, payload: Encoded, exchange: Exchange) -> Result<Opened<WireFrame>, ProviderError> {
        let opened = Transport::<Chat>::send(&self.http, payload, exchange).await?;
        let mut frames = None;
        let opened = opened.map_frames(|inner| {
            frames = Some(inner);
            stream::empty()
        });
        let mut frames = frames.expect("map_frames hands over the frames");
        let first = frames.next().await;
        if let Some(Err(error)) = first {
            return Err(error);
        }
        Ok(opened.map_frames(move |_| stream::iter(first).chain(frames)))
    }

    async fn send_with_fallback(self, payload: Encoded, exchange: Exchange) -> Result<Opened<WireFrame>, ProviderError> {
        let template = Template::of(payload)?;
        loop {
            // Every call in a run is checked against the monthly cap, not just the first.
            match super::check_cap(&self.db, &self.call).await {
                Ok(true) => {}
                Ok(false) => return Err(ProviderError::Provider(monthly_cap::REACHED.into())),
                Err(error) => return Err(ProviderError::Provider(format!("{error:#}"))),
            }
            let model = self.run.lock().unwrap().model.clone();
            match self.attempt(template.for_model(&model)?, exchange.clone()).await {
                Ok(opened) => return Ok(self.meter(opened)),
                Err(error) if retryable(&error) => {
                    self.record(Usage::default(), Some(error.to_string())).await;
                    if !self.fall_back(&error) {
                        return Err(error);
                    }
                }
                Err(error) => {
                    self.record(Usage::default(), Some(error.to_string())).await;
                    return Err(error);
                }
            }
        }
    }

    /// rig stops reading once it has the whole reply, so the entry is written as
    /// the frame carrying usage passes through, before rig sees it.
    fn meter(&self, opened: Opened<WireFrame>) -> Opened<WireFrame> {
        let this = self.clone();
        opened.map_frames(move |frames| {
            frames.then(move |frame| {
                let this = this.clone();
                async move {
                    if let Ok(frame) = &frame
                        && let Some(usage) = usage_of(&frame.as_str())
                    {
                        this.record(usage, None).await;
                    }
                    frame
                }
            })
        })
    }
}

impl Transport<Chat> for Metered {
    fn send(&self, payload: Encoded, exchange: Exchange) -> Opening<WireFrame> {
        Opening::new(self.clone().send_with_fallback(payload, exchange))
    }
}

/// An encoded request that can be re-sent to another model.
struct Template {
    parts: http::request::Parts,
    body: Value,
    payload: Encoded,
}

impl Template {
    fn of(payload: Encoded) -> Result<Self, ProviderError> {
        let Body::Bytes(bytes) = payload.request.body() else {
            return Err(ProviderError::Provider("chat requests have JSON bodies".into()));
        };
        let mut body: Value = serde_json::from_slice(bytes).map_err(|e| ProviderError::Provider(e.to_string()))?;
        // OpenRouter reports cost only when usage accounting is asked for.
        body["usage"] = serde_json::json!({ "include": true });
        let (parts, _) = http::Request::new(()).into_parts();
        let mut template = Self { parts, body, payload };
        template.parts.method = template.payload.request.method().clone();
        template.parts.uri = template.payload.request.uri().clone();
        template.parts.headers = template.payload.request.headers().clone();
        Ok(template)
    }

    fn for_model(&self, model: &str) -> Result<Encoded, ProviderError> {
        let mut body = self.body.clone();
        body["model"] = model.into();
        let bytes = serde_json::to_vec(&body).map_err(|e| ProviderError::Provider(e.to_string()))?;
        let mut request = http::Request::from_parts(self.parts.clone(), Body::Bytes(bytes));
        *request.extensions_mut() = self.payload.request.extensions().clone();
        Ok(Encoded {
            request,
            framing: self.payload.framing,
            request_id_header: self.payload.request_id_header,
            relaxed_content_type: self.payload.relaxed_content_type,
        })
    }
}

/// Provider errors another model may not have: no reply, a timeout, rate limiting or a server error.
fn retryable(error: &ProviderError) -> bool {
    match error.provider_response_status() {
        None => !error.to_string().contains(monthly_cap::REACHED),
        Some(status) => status.as_u16() == 408 || status.as_u16() == 429 || status.is_server_error(),
    }
}

/// Reads the `usage` object from a reply body or a streamed chunk, if it has one.
fn usage_of(frame: &str) -> Option<Usage> {
    let value: Value = serde_json::from_str(frame).ok()?;
    let usage = value.get("usage")?;
    let tokens = |field: &str| usage.get(field).and_then(Value::as_i64).unwrap_or(0) as i32;
    let cost = usage.get("cost").map(|c| Decimal::from_str(&c.to_string()).unwrap_or_default()).unwrap_or_default();
    Some(Usage {
        model: value.get("model").and_then(Value::as_str).map(str::to_owned),
        prompt_tokens: tokens("prompt_tokens"),
        completion_tokens: tokens("completion_tokens"),
        cost,
    })
}
