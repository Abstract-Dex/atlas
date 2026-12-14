//! Ticket 08: fallback and escalation, always within the pool.

use atlas::{
    gateway::{Call, GatewayError, Role},
    ledger::Origin,
    pool::Needs,
};
use rig_core::completion::CompletionRequest;
use uuid::Uuid;

use crate::{
    stub::Reply,
    support::{POOL, TestApp, VALID_KEY, ledger, signed_in},
};

fn call(workspace_id: Uuid, needs: Needs) -> Call {
    Call {
        workspace_id,
        role: Role::Writer,
        origin: Origin::Turn(Uuid::new_v4()),
        instruction: "Write the answer.".into(),
        message: "Hello".into(),
        needs,
        pinned: None,
    }
}

/// A workspace whose medium tier holds two models: medium-vision, then medium-tools.
async fn two_medium_models(t: &TestApp) -> Uuid {
    let client = signed_in(t).await;
    let workspace = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    let mut pool: Vec<_> = POOL.iter().map(|id| ("models", *id)).collect();
    pool.push(("models", "acme/medium-tools"));
    client.post(format!("{}/settings/pool", t.url)).form(&pool).send().await.unwrap();
    let pin = [("model", "acme/medium-tools"), ("tier", "medium")];
    client.post(format!("{}/settings/pool/pin", t.url)).form(&pin).send().await.unwrap();
    workspace
}

fn requested_models(t: &TestApp) -> Vec<String> {
    t.openrouter.requests().iter().map(|r| r["model"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn a_provider_error_falls_back_to_the_next_model_in_the_tier() {
    let t = TestApp::spawn().await;
    let workspace = two_medium_models(&t).await;
    t.openrouter.reply([Reply::Error(503), Reply::Text("Recovered.".into())]);

    let routed = t.app.gateway.model(call(workspace, Needs::default())).await.unwrap();
    let response = routed.model.call(CompletionRequest::new("Hello")).await.unwrap();
    assert!(format!("{:?}", response.choice).contains("Recovered."), "the answer still arrives");
    assert_eq!(requested_models(&t), ["acme/medium-vision", "acme/medium-tools"]);

    let chat: Vec<_> = ledger(&t, workspace).await.into_iter().filter(|e| e.purpose == "chat").collect();
    assert_eq!(chat.len(), 2, "each attempt has its own entry");
    assert_eq!((chat[0].step.as_str(), chat[0].model.as_str()), ("routed", "acme/medium-vision"));
    assert!(chat[0].error.is_some() && chat[0].cost.is_zero());
    assert_eq!(chat[1].step, "fallback");
    assert_eq!(chat[1].reason, "fallback: provider error (503) on acme/medium-vision → acme/medium-tools");
    t.cleanup().await;
}

#[tokio::test]
async fn when_every_pool_model_fails_the_error_comes_back_after_trying_only_pool_models() {
    let t = TestApp::spawn().await;
    let workspace = two_medium_models(&t).await;
    t.openrouter.reply([Reply::Error(502), Reply::Error(502), Reply::Error(502), Reply::Error(502)]);

    let routed = t.app.gateway.model(call(workspace, Needs::default())).await.unwrap();
    assert!(routed.model.call(CompletionRequest::new("Hello")).await.is_err());
    assert_eq!(requested_models(&t), ["acme/medium-vision", "acme/medium-tools", "acme/large-tools"], "up, never down or out");
    t.cleanup().await;
}

#[tokio::test]
async fn repeated_invalid_output_moves_up_a_tier() {
    let t = TestApp::spawn().await;
    let workspace = two_medium_models(&t).await;
    let routed = t.app.gateway.model(call(workspace, Needs::default())).await.unwrap();
    assert!(!routed.control.invalid_output("invalid citations"), "once is not repeated");
    assert!(routed.control.invalid_output("invalid citations"));
    routed.model.call(CompletionRequest::new("Hello")).await.unwrap();

    assert_eq!(requested_models(&t), ["acme/large-tools"]);
    let chat: Vec<_> = ledger(&t, workspace).await.into_iter().filter(|e| e.purpose == "chat").collect();
    assert_eq!(chat[0].step, "escalation");
    assert_eq!(chat[0].reason, "escalation: invalid citations, twice on acme/medium-vision → large → acme/large-tools");
    t.cleanup().await;
}

#[tokio::test]
async fn a_request_no_pool_model_can_serve_is_refused_and_recorded() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let form = [("name", "Text only"), ("openrouter_key", VALID_KEY), ("models", "acme/small-tools")];
    client.post(format!("{}/workspaces", t.url)).form(&form).send().await.unwrap();
    let workspace: Uuid = sqlx::query_scalar("SELECT id FROM workspaces").fetch_one(&t.app.db).await.unwrap();

    let error = t.app.gateway.model(call(workspace, Needs { vision: true, ..Needs::default() })).await.err().unwrap();
    assert!(matches!(error, GatewayError::Unservable(_)));
    assert_eq!(error.to_string(), "No model in the pool can serve this request: it needs image input.");
    let unservable: i64 = sqlx::query_scalar("SELECT count(*) FROM refusals WHERE kind = 'unservable'")
        .fetch_one(&t.app.db)
        .await
        .unwrap();
    assert_eq!(unservable, 1);
    assert!(t.openrouter.requests().is_empty());
    t.cleanup().await;
}
