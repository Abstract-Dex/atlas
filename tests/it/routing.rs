//! Ticket 06: Jev routing, the routing policy, and the rules fallback.

use atlas::{
    gateway::{Call, Role},
    ledger::Origin,
    pool::Needs,
};
use rig_core::completion::CompletionRequest;
use uuid::Uuid;

use crate::{
    stub::JevReply,
    support::{TestApp, VALID_KEY, ledger, signed_in},
};

fn call(workspace_id: Uuid, message: &str) -> Call {
    Call {
        workspace_id,
        role: Role::Writer,
        origin: Origin::Turn(Uuid::new_v4()),
        instruction: "Write the answer.".into(),
        message: message.into(),
        needs: Needs::default(),
        pinned: None,
    }
}

async fn workspace(t: &TestApp) -> (reqwest::Client, Uuid) {
    let client = signed_in(t).await;
    let id = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    (client, id)
}

#[tokio::test]
async fn jev_routes_the_call_and_its_own_call_is_metered_as_routing() {
    let t = TestApp::spawn().await;
    let (_, workspace) = workspace(&t).await;
    t.openrouter.jev([JevReply::Answer("code", 4.0)]);
    let passage = "PASSAGE TEXT THAT JEV MUST NOT SEE";
    let long_message = format!("Refactor this function. {}", "x".repeat(5000));

    let routed = t.app.gateway.model(call(workspace, &long_message)).await.unwrap();
    assert_eq!(routed.decision.model, "acme/large-tools", "very hard work goes to large under balanced");
    assert_eq!(routed.decision.reason, "Jev: code (p=0.91), difficulty 1.00 → balanced → large → acme/large-tools");
    routed.model.call(CompletionRequest::new(format!("{passage}\n\n{long_message}"))).await.unwrap();

    let jev = t.openrouter.jev_requests();
    assert_eq!(jev.len(), 1, "one Jev call per agent run");
    let state = jev[0]["state"]["text"].as_str().unwrap();
    assert!(state.contains("Write the answer.") && state.contains("Refactor this function."));
    assert!(!state.contains(passage), "Jev never sees passage text");
    assert!(state.len() < 4200, "the message is cut to a fixed length");

    let entries = ledger(&t, workspace).await;
    let routing: Vec<_> = entries.iter().filter(|e| e.purpose == "routing").collect();
    let routed_call: Vec<_> = entries.iter().filter(|e| e.purpose == "chat").collect();
    assert_eq!((routing.len(), routed_call.len()), (1, 1));
    assert_eq!(routing[0].origin_id, routed_call[0].id, "the routing entry points at the call it routed");
    t.cleanup().await;
}

#[tokio::test]
async fn the_routing_policy_changes_the_tier_for_the_same_difficulty() {
    let t = TestApp::spawn().await;
    let (client, workspace) = workspace(&t).await;
    t.openrouter.jev([JevReply::Answer("chat", 2.4), JevReply::Answer("chat", 2.4)]);
    let balanced = t.app.gateway.model(call(workspace, "Explain this.")).await.unwrap();
    assert_eq!(balanced.decision.tier.as_str(), "medium");

    let response = client.post(format!("{}/settings/routing-policy", t.url)).form(&[("policy", "cheapest")]).send().await.unwrap();
    assert_eq!(response.status(), 303);
    let cheapest = t.app.gateway.model(call(workspace, "Explain this.")).await.unwrap();
    assert_eq!(cheapest.decision.tier.as_str(), "small");
    assert_eq!(cheapest.decision.model, "acme/small-tools");
    t.cleanup().await;
}

#[tokio::test]
async fn when_jev_fails_routing_falls_back_to_rules() {
    let t = TestApp::spawn().await;
    let (_, workspace) = workspace(&t).await;
    t.openrouter.jev([JevReply::Error]);
    let routed = t.app.gateway.model(call(workspace, "Hello")).await.unwrap();
    assert!(routed.decision.reason.starts_with("rules: Jev unavailable; writer → chat"), "{}", routed.decision.reason);
    routed.model.call(CompletionRequest::new("Hello")).await.unwrap();
    let entries = ledger(&t, workspace).await;
    assert_eq!(entries.len(), 1, "a failed Jev call costs nothing and the call still succeeds");
    t.cleanup().await;
}
