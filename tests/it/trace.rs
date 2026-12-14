//! Ticket 15: the live trace over SSE, and the same trace under the reply after a reload.

use serde_json::{Value, json};

use crate::{
    stub::Reply,
    support::{TestApp, VALID_KEY, ask, signed_in, upload_indexed},
};

/// A turn that delegates once, searches once, and answers citing [1].
fn cited_turn(t: &TestApp) {
    t.openrouter.reply([
        Reply::ToolCall("ask_knowledge_agent", json!({ "request": "what the survey found" })),
        Reply::ToolCall("search_knowledge", json!({ "query": "survey moisture" })),
        Reply::Text("Searched.".into()),
        Reply::Text("Evidence gathered.".into()),
        Reply::Text("The plots were wet [1].".into()),
    ]);
}

/// The stream's events, as (name, data) in the order they arrived.
fn events(stream: &str) -> Vec<(String, String)> {
    stream
        .split("\n\n")
        .filter_map(|block| {
            let name = block.lines().find_map(|l| l.strip_prefix("event: "))?;
            let data: Vec<&str> = block.lines().filter_map(|l| l.strip_prefix("data: ").or(l.strip_prefix("data:"))).collect();
            Some((name.to_string(), data.join("\n")))
        })
        .collect()
}

/// The step ids in the order they first appeared, with the first HTML seen for each.
fn steps(events: &[(String, String)]) -> Vec<(String, String)> {
    let mut seen: Vec<(String, String)> = Vec::new();
    for (_, data) in events.iter().filter(|(name, _)| name == "step") {
        let step: Value = serde_json::from_str(data).unwrap();
        let id = step["id"].as_str().unwrap().to_string();
        if !seen.iter().any(|(s, _)| *s == id) {
            seen.push((id, step["html"].as_str().unwrap().to_string()));
        }
    }
    seen
}

#[tokio::test]
async fn trace_steps_stream_in_order_before_and_while_the_answer_streams() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    upload_indexed(&t, &client).await;
    cited_turn(&t);

    let events = events(&ask(&t, &client, "What did the survey find?").await);
    let names: Vec<String> =
        steps(&events).iter().map(|(_, html)| html.split("data-name=\"").nth(1).unwrap().split('"').next().unwrap().to_string()).collect();
    assert_eq!(names, ["orchestrator", "ask_knowledge_agent", "knowledge", "search_knowledge", "writer"]);
    let writer_began = events.iter().position(|(name, data)| name == "step" && data.contains("writer agent")).unwrap();
    let first_token = events.iter().position(|(name, _)| name == "token").unwrap();
    assert!(writer_began < first_token, "the writer's step comes before its tokens");
    let routed = steps(&events).into_iter().find(|(_, html)| html.contains("knowledge agent")).unwrap().1;
    assert!(routed.contains("Jev: ") && routed.contains("acme/"), "an agent's step shows its routing decision: {routed}");
    t.cleanup().await;
}

#[tokio::test]
async fn a_reload_shows_the_same_trace_with_each_steps_routing_model_tokens_and_cost() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    upload_indexed(&t, &client).await;
    cited_turn(&t);

    let live = steps(&events(&ask(&t, &client, "What did the survey find?").await));
    let conversation: String = sqlx::query_scalar("SELECT conversation_id::text FROM messages LIMIT 1").fetch_one(&t.app.db).await.unwrap();
    let page = client.get(format!("{}/chat/{conversation}", t.url)).send().await.unwrap().text().await.unwrap();
    let stored: Vec<&str> = page.split("id=\"step-").skip(1).map(|s| s.split('"').next().unwrap()).collect();
    let live_ids: Vec<&str> = live.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(stored, live_ids, "the same steps, in the same order");
    assert!(page.contains("<details class=\"trace"), "the trace is expandable");
    for agent in ["orchestrator agent", "knowledge agent", "writer agent"] {
        let item = page.split(&format!("{agent}</span>")).nth(1).unwrap().split("</li>").next().unwrap();
        assert!(item.contains("acme/") && item.contains("Jev: "), "{agent} shows its model and routing reason: {item}");
        assert!(item.contains(" tokens · $0.000"), "{agent} shows its tokens and cost: {item}");
    }
    t.cleanup().await;
}
