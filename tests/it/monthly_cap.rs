//! Ticket 07: the monthly cap refuses calls once spend reaches it.

use atlas::{
    gateway::{Call, GatewayError, Role},
    ledger::Origin,
    pool::Needs,
};
use rig_core::completion::CompletionRequest;
use uuid::Uuid;

use crate::support::{TestApp, VALID_KEY, signed_in};

fn call(workspace_id: Uuid) -> Call {
    Call {
        workspace_id,
        role: Role::Writer,
        origin: Origin::Turn(Uuid::new_v4()),
        instruction: "Write the answer.".into(),
        message: "Hello".into(),
        needs: Needs::default(),
        pinned: None,
    }
}

async fn ask(t: &TestApp, workspace: Uuid) -> Result<(), String> {
    let routed = t.app.gateway.model(call(workspace)).await.map_err(|e| e.to_string())?;
    routed.model.call(CompletionRequest::new("Hello")).await.map(|_| ()).map_err(|e| e.to_string())
}

/// Records past spend directly, as if earlier calls had cost `cost` at `at`.
async fn spent(t: &TestApp, workspace: Uuid, cost: &str, at: &str) {
    sqlx::query(
        "INSERT INTO ledger_entries (id, workspace_id, created_at, model, prompt_tokens, completion_tokens, cost,
                                     purpose, origin_id, agent_role, reason)
         VALUES (gen_random_uuid(), $1, $2::timestamptz, 'acme/large-tools', 0, 0, $3::numeric, 'chat', gen_random_uuid(), 'writer', 'test')",
    )
    .bind(workspace)
    .bind(at)
    .bind(cost)
    .execute(&t.app.db)
    .await
    .unwrap();
}

async fn set_cap(client: &reqwest::Client, t: &TestApp, cap: &str) {
    let response = client.post(format!("{}/settings/monthly-cap", t.url)).form(&[("cap", cap)]).send().await.unwrap();
    assert_eq!(response.status(), 303);
}

#[tokio::test]
async fn without_a_cap_calls_are_never_refused_for_spend() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    spent(&t, workspace, "1000000", "now").await;
    ask(&t, workspace).await.unwrap();
    t.cleanup().await;
}

#[tokio::test]
async fn reaching_the_cap_refuses_calls_until_it_is_raised() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace: Uuid = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    set_cap(&client, &t, "0.0005").await;

    ask(&t, workspace).await.expect("spend 0 is under the cap");
    ask(&t, workspace).await.expect("spend 0.000422 is still under the cap; this call goes over it");
    let refused = ask(&t, workspace).await.unwrap_err();
    assert_eq!(refused, "Monthly cap reached: raise it in Settings");
    let error = t.app.gateway.model(call(workspace)).await.err().unwrap();
    assert!(matches!(error, GatewayError::CapReached));
    let refusals: i64 = sqlx::query_scalar("SELECT count(*) FROM refusals WHERE workspace_id = $1 AND kind = 'cap'")
        .bind(workspace)
        .fetch_one(&t.app.db)
        .await
        .unwrap();
    assert_eq!(refusals, 2, "each refused call is recorded");

    set_cap(&client, &t, "1").await;
    ask(&t, workspace).await.expect("raising the cap lets the next call through");
    t.cleanup().await;
}

#[tokio::test]
async fn the_banner_shows_from_eighty_percent_and_last_month_does_not_count() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    spent(&t, workspace, "50", "2020-01-31T23:59:59Z").await;
    spent(&t, workspace, "8.5", "now").await;
    let settings = format!("{}/settings", t.url);
    let page = |client: reqwest::Client| {
        let settings = settings.clone();
        async move { client.get(settings).send().await.unwrap().text().await.unwrap() }
    };

    set_cap(&client, &t, "10").await;
    assert!(page(client.clone()).await.contains("85% of this month's cap"), "only this month's spend counts");
    set_cap(&client, &t, "20").await;
    assert!(!page(client.clone()).await.contains("of this month's cap"));
    set_cap(&client, &t, "").await;
    assert!(!page(client.clone()).await.contains("of this month's cap"), "no cap, no banner");
    t.cleanup().await;
}
