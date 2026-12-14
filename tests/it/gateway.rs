//! Ticket 05: the Decision Gateway routes within the pool and meters every call.

use atlas::{
    gateway::{Call, Role},
    ledger::Origin,
    pool::Needs,
};
use rig_core::completion::CompletionRequest;
use rust_decimal::Decimal;

use crate::{
    stub::{COMPLETION_TOKENS, COST, PROMPT_TOKENS},
    support::{TestApp, VALID_KEY, ledger, signed_in},
};

#[tokio::test]
async fn a_routed_call_uses_a_pool_model_and_writes_one_ledger_entry() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace: uuid::Uuid = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    let turn = uuid::Uuid::new_v4();
    let call = Call {
        workspace_id: workspace,
        role: Role::Writer,
        origin: Origin::Turn(turn),
        instruction: "Write the answer.".into(),
        message: "What is Atlas?".into(),
        needs: Needs::default(),
        pinned: None,
    };

    let routed = t.app.gateway.model(call).await.unwrap();
    assert_eq!(routed.decision.model, "acme/medium-vision", "medium difficulty lands in the medium tier");
    let response = routed.model.call(CompletionRequest::new("What is Atlas?")).await.unwrap();
    assert!(format!("{:?}", response.choice).contains("The answer."));

    let requests = t.openrouter.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["model"], "acme/medium-vision");

    let entries: Vec<_> = ledger(&t, workspace).await.into_iter().filter(|e| e.purpose == "chat").collect();
    assert_eq!(entries.len(), 1, "exactly one ledger entry per model call");
    let entry = &entries[0];
    assert_eq!(entry.model, "acme/medium-vision");
    assert_eq!((entry.prompt_tokens as i64, entry.completion_tokens as i64), (PROMPT_TOKENS, COMPLETION_TOKENS));
    assert_eq!(entry.cost, Decimal::try_from(COST).unwrap(), "the cost OpenRouter reported");
    assert_eq!(
        (entry.task_type.as_deref(), entry.agent_role.as_str(), entry.tier.as_deref()),
        (Some("chat"), "writer", Some("medium"))
    );
    assert_eq!(entry.origin_id, turn);
    t.cleanup().await;
}
