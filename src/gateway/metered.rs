//! The transport every gateway model call goes through.
//!
//! It wraps rig's HTTP transport for OpenRouter's chat wire. On the way out
//! it asks OpenRouter for usage accounting; on the way back it watches the
//! reply's frames for the `usage` object (tokens and `cost`) and writes the
//! call's ledger entry from it.

use std::{
    str::FromStr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use futures::StreamExt;
use rig_core::{
    driver::{Exchange, Opening, Transport},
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
};

/// Sends a routed agent's calls and records each one in the ledger.
#[derive(Clone)]
pub struct Metered {
    db: PgPool,
    http: DynHttpClient,
    call: Arc<Call>,
    decision: Decision,
    /// Whether the next entry is the run's first, which takes the decision's id.
    first: Arc<AtomicBool>,
}

/// What OpenRouter reported about one reply.
#[derive(Debug)]
struct Usage {
    model: Option<String>,
    prompt_tokens: i32,
    completion_tokens: i32,
    cost: Decimal,
}

impl Metered {
    pub(super) fn new(db: PgPool, http: DynHttpClient, call: Arc<Call>, decision: Decision) -> Self {
        Self { db, http, call, decision, first: Arc::new(AtomicBool::new(true)) }
    }

    fn entry(&self, usage: Usage) -> Entry {
        Entry {
            id: if self.first.swap(false, Ordering::SeqCst) { self.decision.id } else { Uuid::new_v4() },
            workspace_id: self.call.workspace_id,
            model: usage.model.unwrap_or_else(|| self.decision.model.clone()),
            prompt_tokens: usage.prompt_tokens,
            completion_tokens: usage.completion_tokens,
            cost: usage.cost,
            origin: self.call.origin,
            task_type: Some(self.decision.task_type.as_str().into()),
            agent_role: self.call.role.as_str().into(),
            tier: Some(self.decision.tier.as_str().into()),
            reason: self.decision.reason.clone(),
        }
    }
}

impl Transport<Chat> for Metered {
    fn send(&self, mut payload: Encoded, exchange: Exchange) -> Opening<WireFrame> {
        if let Body::Bytes(bytes) = payload.request.body_mut()
            && let Ok(mut body) = serde_json::from_slice::<Value>(bytes)
        {
            body["usage"] = serde_json::json!({ "include": true });
            *bytes = serde_json::to_vec(&body).expect("a JSON value serializes");
        }
        let this = self.clone();
        let http = self.http.clone();
        Opening::new(async move {
            // Every call in a run is checked against the monthly cap, not just the first.
            match super::check_cap(&this.db, &this.call).await {
                Ok(true) => {}
                Ok(false) => return Err(ProviderError::Provider(monthly_cap::REACHED.into())),
                Err(error) => return Err(ProviderError::Provider(format!("{error:#}"))),
            }
            let opened = Transport::<Chat>::send(&http, payload, exchange).await?;
            // rig stops reading once it has the whole reply, so the entry is written
            // as the frame carrying usage passes through, before rig sees it.
            Ok(opened.map_frames(move |frames| {
                frames.then(move |frame| {
                    let this = this.clone();
                    async move {
                        if let Ok(frame) = &frame
                            && let Some(usage) = usage_of(&frame.as_str())
                            && let Err(error) = ledger::record(&this.db, &this.entry(usage)).await
                        {
                            tracing::error!(error = format!("{error:#}"), "could not write a ledger entry");
                        }
                        frame
                    }
                })
            }))
        })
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
