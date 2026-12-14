//! Ticket 21: the Usage and Routing tabs, read back from a seeded ledger.

use atlas::{
    ledger::{self, Entry, Origin},
    monthly_cap,
};
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::support::{TestApp, VALID_KEY, signed_in};

/// A ledger entry for a chat turn; override what a case needs.
fn entry(workspace_id: Uuid, model: &str, cost: &str) -> Entry {
    Entry {
        id: Uuid::new_v4(),
        workspace_id,
        model: model.into(),
        prompt_tokens: 0,
        completion_tokens: 0,
        cost: cost.parse().unwrap(),
        origin: Origin::Turn(Uuid::new_v4()),
        task_type: Some("reason".into()),
        agent_role: "writer".into(),
        tier: Some("medium".into()),
        reason: "Jev: reason (p=0.90), difficulty 0.50 → balanced → medium → acme/medium-vision".into(),
        step: "routed".into(),
        error: None,
        run_id: Some(Uuid::new_v4()),
        difficulty: Some(0.5),
    }
}

async fn page(t: &TestApp, client: &reqwest::Client, path: &str) -> String {
    let response = client.get(format!("{}{path}", t.url)).send().await.unwrap();
    assert_eq!(response.status(), 200);
    response.text().await.unwrap()
}

/// The text of the element that carries `attribute`, up to its closing tag.
fn shown<'a>(page: &'a str, attribute: &str) -> &'a str {
    let start = page.find(attribute).unwrap_or_else(|| panic!("no {attribute} in the page"));
    let rest = &page[start..];
    let end = ["</tr>", "</dd>", "</p>"].iter().filter_map(|close| rest.find(close)).min().unwrap();
    &rest[..end]
}

#[tokio::test]
async fn usage_totals_match_the_ledger_for_the_period_split_by_origin_in_this_workspace_only() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let other: Uuid = t.create_workspace(&client, "Other", VALID_KEY).await.parse().unwrap();
    let research: Uuid = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    ledger::record(&t.app.db, &Entry { prompt_tokens: 4000, ..entry(other, "acme/large-tools", "5.00") }).await.unwrap();
    let seeded = [
        Entry { prompt_tokens: 1000, completion_tokens: 200, ..entry(research, "acme/large-tools", "0.12") },
        Entry { prompt_tokens: 300, completion_tokens: 100, agent_role: "orchestrator".into(), ..entry(research, "acme/small-tools", "0.03") },
        Entry {
            prompt_tokens: 500,
            completion_tokens: 50,
            agent_role: "captioner".into(),
            origin: Origin::Document(Uuid::new_v4()),
            ..entry(research, "acme/medium-vision", "0.02")
        },
        Entry { prompt_tokens: 100, completion_tokens: 10, origin: Origin::Routing(Uuid::new_v4()), ..entry(research, "jev", "0.001") },
    ];
    for seeded in &seeded {
        ledger::record(&t.app.db, seeded).await.unwrap();
    }
    let old = entry(research, "acme/large-tools", "9.99");
    ledger::record(&t.app.db, &old).await.unwrap();
    sqlx::query("UPDATE ledger_entries SET created_at = now() - interval '40 days' WHERE id = $1").bind(old.id).execute(&t.app.db).await.unwrap();
    monthly_cap::set(&t.app.db, research, Some(Decimal::from(10))).await.unwrap();

    let usage = page(&t, &client, "/usage?days=30").await;
    assert!(shown(&usage, "data-total=\"calls\"").contains(">4"), "four calls in 30 days");
    assert!(shown(&usage, "data-total=\"tokens\"").contains(">2260"), "1200 + 400 + 550 + 110 tokens");
    assert!(shown(&usage, "data-total=\"cost\"").contains("$0.1710"), "0.12 + 0.03 + 0.02 + 0.001");
    assert!(shown(&usage, "data-origin=\"chat\"").contains("$0.1500"));
    assert!(shown(&usage, "data-origin=\"ingestion\"").contains("$0.0200"));
    assert!(shown(&usage, "data-origin=\"routing\"").contains("$0.0010"));
    assert!(shown(&usage, "data-role=\"captioner\"").contains("$0.0200"));
    assert!(shown(&usage, "data-model=\"acme/large-tools\"").contains("$0.1200"));
    assert!(shown(&usage, "data-month").contains("$0.1710") && shown(&usage, "data-month").contains("$10"), "month to date against the cap");
    assert!(usage.contains("/assets/vendor/chartjs/chart.umd.min.js"), "drawn with Chart.js");

    let wider = page(&t, &client, "/usage?days=90").await;
    assert!(shown(&wider, "data-total=\"cost\"").contains("$10.1610"), "the older call counts in 90 days");
    t.cleanup().await;
}

#[tokio::test]
async fn routing_counts_fallbacks_escalations_and_refusals_as_the_ledger_records_them_in_this_workspace_only() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let other: Uuid = t.create_workspace(&client, "Other", VALID_KEY).await.parse().unwrap();
    let research: Uuid = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    let escalation = "escalation: invalid citations, twice on acme/small-tools → large → acme/large-tools";
    ledger::record(&t.app.db, &Entry { step: "escalation".into(), reason: escalation.into(), ..entry(other, "acme/large-tools", "1") }).await.unwrap();
    monthly_cap::record_refusal(&t.app.db, other, "cap", "writer", monthly_cap::REACHED).await.unwrap();

    let (jev, rules, escalated) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let seeded = [
        Entry { origin: Origin::Routing(jev), run_id: Some(jev), task_type: None, difficulty: None, ..entry(research, "jev", "0.001") },
        Entry { run_id: Some(jev), difficulty: Some(0.75), ..entry(research, "acme/large-tools", "0.1") },
        Entry {
            run_id: Some(rules),
            reason: "rules: Jev unavailable; writer → reason, difficulty 0.50 → balanced → medium → acme/small-tools".into(),
            error: Some("provider returned 500".into()),
            ..entry(research, "acme/small-tools", "0")
        },
        Entry { run_id: Some(rules), step: "fallback".into(), ..entry(research, "acme/medium-vision", "0.02") },
        Entry { run_id: Some(escalated), task_type: Some("summarize".into()), difficulty: Some(0.25), ..entry(research, "acme/small-tools", "0") },
        Entry { run_id: Some(escalated), step: "escalation".into(), reason: escalation.into(), ..entry(research, "acme/large-tools", "0.05") },
        Entry {
            reason: "override: pinned to acme/small-tools → small".into(),
            task_type: None,
            difficulty: None,
            ..entry(research, "acme/small-tools", "0")
        },
    ];
    for seeded in &seeded {
        ledger::record(&t.app.db, seeded).await.unwrap();
    }
    for _ in 0..2 {
        monthly_cap::record_refusal(&t.app.db, research, "cap", "writer", monthly_cap::REACHED).await.unwrap();
    }
    monthly_cap::record_refusal(&t.app.db, research, "unservable", "captioner", "image input").await.unwrap();

    let routing = page(&t, &client, "/routing").await;
    assert!(shown(&routing, "data-stat=\"decisions\"").contains(">3"), "three routed runs; a pinned run is not routed");
    assert!(shown(&routing, "data-stat=\"rules\"").contains("1 of 3"), "one routed by rules");
    assert!(shown(&routing, "data-stat=\"fallbacks\"").contains(">1"));
    assert!(shown(&routing, "data-stat=\"escalations\"").contains(">1"));
    assert!(shown(&routing, "data-stat=\"cap\"").contains(">2"));
    assert!(shown(&routing, "data-stat=\"unservable\"").contains(">1"));
    assert!(shown(&routing, "data-escalation").contains("invalid citations, twice on acme/small-tools"), "escalations show their reasons");
    assert!(shown(&routing, "data-unservable").contains("image input"), "and refusals what was needed");
    let large = shown(&routing, "data-model=\"acme/large-tools\"");
    assert!(large.contains(">2<") && large.contains("$0.1500"), "requests and cost per pool model: {large}");
    assert!(!routing.contains("data-model=\"jev\""), "Jev is not a pool model");
    assert!(shown(&routing, "data-task-type=\"reason\"").contains(">2<"));
    assert!(shown(&routing, "data-task-type=\"summarize\"").contains(">1<"));
    for difficulty in ["0.25", "0.50", "0.75"] {
        assert!(shown(&routing, &format!("data-difficulty=\"{difficulty}\"")).contains(">1<"), "difficulty {difficulty}");
    }
    t.cleanup().await;
}
