//! Ticket 16: conversation memory and Scope, through the HTTP API with OpenRouter stubbed.

use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    stub::Reply,
    support::{TestApp, VALID_KEY, ask, location, signed_in, upload_indexed},
};

/// The newest chat request from `agent` (orchestrator, writer, …), as JSON text.
fn last_request(t: &TestApp, agent: &str) -> String {
    let marker = format!("You are the {agent}");
    let requests: Vec<String> = t.openrouter.requests().iter().map(Value::to_string).collect();
    requests.into_iter().rev().find(|r| r.contains(&marker)).unwrap_or_else(|| panic!("no request from the {agent}"))
}

/// Asks a follow-up in the newest conversation and returns the turn's SSE stream as text.
async fn follow_up(t: &TestApp, client: &reqwest::Client, question: &str) -> String {
    let conversation: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM conversations ORDER BY created_at DESC LIMIT 1").fetch_one(&t.app.db).await.unwrap();
    let response =
        client.post(format!("{}/chat/{conversation}/messages", t.url)).form(&[("question", question)]).send().await.unwrap();
    let page = client.get(format!("{}{}", t.url, location(&response))).send().await.unwrap().text().await.unwrap();
    let stream = page.split("data-stream=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    client.get(format!("{}{stream}", t.url)).send().await.unwrap().text().await.unwrap()
}

#[tokio::test]
async fn a_follow_up_question_sees_the_earlier_turn() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    t.openrouter.reply([Reply::Text("No retrieval.".into()), Reply::Text("The field season runs from April to June.".into())]);
    ask(&t, &client, "When does the field season run?").await;

    t.openrouter.reply([Reply::Text("No retrieval.".into()), Reply::Text("It ends in June.".into())]);
    let events = follow_up(&t, &client, "And when does it end?").await;
    assert!(events.contains("event: done"), "{events}");
    for agent in ["orchestrator", "writer"] {
        let request = last_request(&t, agent);
        assert!(
            request.contains("When does the field season run?") && request.contains("The field season runs from April to June."),
            "the {agent} sees the earlier turn: {request}"
        );
    }
    t.cleanup().await;
}

#[tokio::test]
async fn a_long_conversation_summarizes_older_turns_once_through_the_gateway() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    let long = |word: &str| format!("{word} ").repeat(800);
    t.openrouter.reply([Reply::Text("No retrieval.".into()), Reply::Text(long("alpha"))]);
    ask(&t, &client, "Tell me about alpha.").await;
    t.openrouter.reply([Reply::Text("No retrieval.".into()), Reply::Text(long("beta"))]);
    follow_up(&t, &client, "Tell me about beta.").await;

    // The first answer no longer fits beside the second, so it is folded into a summary first.
    t.openrouter.reply([
        Reply::Text("The user asked about alpha.".into()),
        Reply::Text("No retrieval.".into()),
        Reply::Text("Gamma.".into()),
    ]);
    follow_up(&t, &client, "And gamma?").await;
    let orchestrator = last_request(&t, "orchestrator");
    assert!(orchestrator.contains("The user asked about alpha.") && !orchestrator.contains("alpha alpha"), "older turns arrive summarized");
    assert!(orchestrator.contains("beta beta"), "the newest turns arrive word for word");
    let summarizer: Vec<_> =
        crate::support::ledger(&t, workspace).await.into_iter().filter(|e| e.agent_role == "summarizer").collect();
    assert!(summarizer.iter().any(|e| e.purpose == "chat") && summarizer.iter().any(|e| e.purpose == "routing"), "{summarizer:?}");

    t.openrouter.reply([Reply::Text("No retrieval.".into()), Reply::Text("Delta.".into())]);
    follow_up(&t, &client, "And delta?").await;
    let chat = |entries: Vec<crate::support::LedgerRow>| entries.iter().filter(|e| e.agent_role == "summarizer" && e.purpose == "chat").count();
    assert_eq!(chat(crate::support::ledger(&t, workspace).await), 1, "a summarized turn is not summarized again");
    assert!(last_request(&t, "orchestrator").contains("The user asked about alpha."), "the stored summary is reused");
    t.cleanup().await;
}

/// Starts "Ask about this document" for `document` and returns the new conversation's path.
async fn ask_about(t: &TestApp, client: &reqwest::Client, document: Uuid) -> String {
    let response = client.post(format!("{}/documents/{document}/ask", t.url)).send().await.unwrap();
    location(&response).to_string()
}

#[tokio::test]
async fn ask_about_this_document_opens_a_new_conversation_showing_its_scope() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    let document = upload_indexed(&t, &client).await;
    let button = format!("action=\"/documents/{document}/ask\"");
    let knowledge = client.get(format!("{}/knowledge", t.url)).send().await.unwrap().text().await.unwrap();
    let viewer = client.get(format!("{}/documents/{document}/view", t.url)).send().await.unwrap().text().await.unwrap();
    assert!(knowledge.contains(&button) && viewer.contains(&button), "the Knowledge tab and the viewer offer it");

    let conversation = ask_about(&t, &client, document).await;
    let page = client.get(format!("{}{conversation}", t.url)).send().await.unwrap().text().await.unwrap();
    let header = page.split("class=\"scope").nth(1).expect("a scope header").split("</p>").next().unwrap();
    assert!(header.contains("field-report.pdf") && header.contains(&format!("/documents/{document}/view")), "{header}");
    t.cleanup().await;
}

#[tokio::test]
async fn a_scoped_conversation_only_gathers_evidence_from_its_scope() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    let inside = upload_indexed(&t, &client).await;
    // The same text again, under another document: an unscoped search would find both.
    let mut copy = std::fs::read("tests/fixtures/sample.pdf").unwrap();
    copy.extend_from_slice(b"\n% another copy\n");
    let form = reqwest::multipart::Form::new().part("file", reqwest::multipart::Part::bytes(copy).file_name("copy.pdf"));
    client.post(format!("{}/documents", t.url)).multipart(form).send().await.unwrap();
    let outside: Uuid = loop {
        let row: Option<Uuid> = sqlx::query_scalar("SELECT id FROM documents WHERE id <> $1 AND stage = 'indexed'")
            .bind(inside)
            .fetch_optional(&t.app.db)
            .await
            .unwrap();
        if let Some(id) = row {
            break id;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    };

    let conversation = ask_about(&t, &client, inside).await;
    t.openrouter.reply([
        Reply::ToolCall("ask_knowledge_agent", json!({ "request": "soil moisture" })),
        Reply::ToolCall("search_knowledge", json!({ "query": "soil moisture" })),
        Reply::ToolCall("search_documents", json!({ "query": "soil moisture" })),
        Reply::ToolCall("get_page", json!({ "document_id": outside, "page": 1 })),
        Reply::ToolCall("list_documents", json!({})),
        Reply::Text("Searched.".into()),
        Reply::Text("Evidence gathered.".into()),
        Reply::Text("The plots were wet [1].".into()),
    ]);
    let id = conversation.trim_start_matches("/chat/");
    let response = client.post(format!("{}/chat/{id}/messages", t.url)).form(&[("question", "How wet were the plots?")]).send().await.unwrap();
    let page = client.get(format!("{}{}", t.url, location(&response))).send().await.unwrap().text().await.unwrap();
    let stream = page.split("data-stream=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    let events = client.get(format!("{}{stream}", t.url)).send().await.unwrap().text().await.unwrap();
    assert!(events.contains("event: done"), "{events}");

    let cited: Vec<Uuid> = sqlx::query_scalar("SELECT document_id FROM evidence").fetch_all(&t.app.db).await.unwrap();
    assert!(!cited.is_empty() && cited.iter().all(|d| *d == inside), "every item of evidence is in scope: {cited:?}");
    let listed = last_request(&t, "knowledge agent");
    assert!(!listed.contains("copy.pdf") && listed.contains("No such document."), "the other document is never shown: {listed}");
    t.cleanup().await;
}
