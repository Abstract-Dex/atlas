//! Ticket 14: the Harness seam, with OpenRouter stubbed: delegation and the loop guard.

use atlas::{
    conversations::{self, Owner},
    harness::{self, Event},
};
use futures::StreamExt;
use serde_json::json;
use uuid::Uuid;

use crate::{
    stub::Reply,
    support::{TestApp, VALID_KEY, ledger, signed_in, upload_indexed},
};

/// Starts a turn on `question` and runs the Harness to the end; returns its events and the stored turn.
async fn run(t: &TestApp, workspace_id: Uuid, question: &str) -> (Vec<Event>, conversations::Message) {
    let user_id: Uuid = sqlx::query_scalar("SELECT id FROM users").fetch_one(&t.app.db).await.unwrap();
    let owner = Owner { workspace_id, user_id };
    let conversation = conversations::create(&t.app.db, owner, question, None).await.unwrap();
    let turn_id = conversations::ask(&t.app.db, workspace_id, conversation, question, None).await.unwrap();
    let turn = conversations::claim(&t.app.db, owner, turn_id).await.unwrap().unwrap();
    let events: Vec<Event> = harness::answer(t.app.clone(), turn).collect().await;
    (events, conversations::turn(&t.app.db, owner, turn_id).await.unwrap().unwrap())
}

/// Runs a turn that must finish; returns the stored answer.
async fn answer(t: &TestApp, workspace_id: Uuid, question: &str) -> String {
    let (events, message) = run(t, workspace_id, question).await;
    assert!(matches!(events.last(), Some(Event::Done)), "the turn finishes: {events:?}");
    message.content
}

/// How many chat calls each agent made, from the ledger.
async fn calls(t: &TestApp, workspace_id: Uuid, role: &str) -> usize {
    ledger(t, workspace_id).await.iter().filter(|e| e.agent_role == role && e.purpose == "chat").count()
}

#[tokio::test]
async fn the_orchestrator_delegates_to_the_knowledge_agent_and_the_writer_cites_its_evidence() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    upload_indexed(&t, &client).await;
    t.openrouter.reply([
        Reply::ToolCall("ask_knowledge_agent", json!({ "request": "what the second survey found" })),
        Reply::ToolCall("search_knowledge", json!({ "query": "second survey" })),
        Reply::Text("Searched.".into()),
        Reply::Text("Evidence gathered.".into()),
        Reply::Text("The eastern plots were wetter than expected [1].".into()),
    ]);

    let answer = answer(&t, workspace, "What did the second survey find?").await;
    assert_eq!(answer, "The eastern plots were wetter than expected [1].");
    let entries = ledger(&t, workspace).await;
    for role in ["orchestrator", "knowledge", "writer"] {
        let routing = entries.iter().filter(|e| e.agent_role == role && e.purpose == "routing").count();
        assert_eq!(routing, 1, "{role} gets its own routing decision");
        assert!(calls(&t, workspace, role).await >= 1, "and its own ledger entries");
    }
    t.cleanup().await;
}

#[tokio::test]
async fn small_talk_gets_a_writer_reply_without_retrieval() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    t.openrouter.reply([Reply::Text("Small talk.".into()), Reply::Text("You're welcome!".into())]);

    assert_eq!(answer(&t, workspace, "thanks!").await, "You're welcome!");
    assert_eq!(calls(&t, workspace, "knowledge").await, 0, "no retrieval call");
    let writer_prompt = t.openrouter.requests().last().unwrap().to_string();
    assert!(writer_prompt.contains("No evidence is needed"), "the writer gets an empty evidence set");
    t.cleanup().await;
}

#[tokio::test]
async fn a_knowledge_agent_stuck_in_a_tool_loop_stops_at_five_turns_and_its_evidence_reaches_the_writer() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    upload_indexed(&t, &client).await;
    t.openrouter.reply([Reply::ToolCall("ask_knowledge_agent", json!({ "request": "the survey" }))]);
    t.openrouter.reply((0..5).map(|_| Reply::ToolCall("search_knowledge", json!({ "query": "survey moisture" }))));
    t.openrouter.reply([Reply::Text("Evidence gathered.".into()), Reply::Text("The plots were wet [1].".into())]);

    assert_eq!(answer(&t, workspace, "What did the survey find?").await, "The plots were wet [1].");
    assert_eq!(calls(&t, workspace, "knowledge").await, 5, "the loop stops at five model calls");
    let writer_prompt = t.openrouter.requests().last().unwrap().to_string();
    assert!(writer_prompt.contains("<document-text>"), "the evidence still reaches the writer");
    t.cleanup().await;
}

#[tokio::test]
async fn a_failed_knowledge_agent_fails_the_turn_instead_of_answering_not_found() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    t.openrouter.reply([Reply::ToolCall("ask_knowledge_agent", json!({ "request": "the survey" }))]);
    t.openrouter.reply((0..4).map(|_| Reply::Error(502)));
    t.openrouter.reply([Reply::Text("Nothing found.".into()), Reply::Text("Not found in your documents.".into())]);

    let (events, message) = run(&t, workspace, "What did the survey find?").await;
    assert!(matches!(events.last(), Some(Event::Failed(_))), "the turn fails: {events:?}");
    assert_eq!(message.status, "failed");
    t.cleanup().await;
}
