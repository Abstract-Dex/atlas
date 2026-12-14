//! Ticket 13: cited answers from documents, through the HTTP API with OpenRouter stubbed.

use serde_json::json;

use crate::{
    stub::Reply,
    support::{TestApp, VALID_KEY, ask, ledger, signed_in, upload_indexed},
};

fn search(query: &str) -> Reply {
    Reply::ToolCall("search_knowledge", json!({ "query": query }))
}

/// The orchestrator delegates to the knowledge agent, which searches once and stops.
fn delegated(query: &str) -> [Reply; 4] {
    [
        Reply::ToolCall("ask_knowledge_agent", json!({ "request": query })),
        search(query),
        Reply::Text("Searched.".into()),
        Reply::Text("Evidence gathered.".into()),
    ]
}

/// The `done` event's data: the finished reply's HTML.
fn done(events: &str) -> String {
    let after = events.split("event: done").nth(1).expect("a done event");
    after.lines().filter_map(|l| l.strip_prefix("data: ").or(l.strip_prefix("data:"))).collect::<Vec<_>>().join("\n")
}

#[tokio::test]
async fn a_question_about_a_document_gets_an_answer_whose_citations_open_the_viewer() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    upload_indexed(&t, &client).await;
    t.openrouter.reply(delegated("moisture in the eastern plots"));
    t.openrouter.reply([Reply::Text("The eastern plots held more moisture than expected [1].".into())]);

    let reply = done(&ask(&t, &client, "What did the second survey find?").await);
    let link = reply.split("href=\"").nth(1).unwrap().split('"').next().unwrap().replace("&amp;", "&");
    assert!(reply.contains("class=\"citation\">[1]</a>") && link.contains("/view?passage="), "the citation links to the viewer: {reply}");
    let viewer = client.get(format!("{}{link}", t.url)).send().await.unwrap().text().await.unwrap();
    assert!(viewer.contains("class=\"highlight"), "and opens at the cited regions");

    let writer_prompt = t.openrouter.requests().last().unwrap().to_string();
    assert!(writer_prompt.contains("eastern plots held more moisture"), "the writer sees the evidence");
    let entries = ledger(&t, workspace).await;
    for role in ["knowledge", "writer"] {
        let routed = entries.iter().filter(|e| e.agent_role == role && e.purpose == "chat").count();
        let routing = entries.iter().filter(|e| e.agent_role == role && e.purpose == "routing").count();
        assert!(routed >= 1 && routing == 1, "{role} has its own routing decision and entries");
    }
    t.cleanup().await;
}

#[tokio::test]
async fn an_invalid_citation_gets_one_retry_then_is_removed_with_a_warning() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    upload_indexed(&t, &client).await;
    t.openrouter.reply(delegated("moisture"));
    t.openrouter.reply([
        Reply::Text("Wet plots [1] and frost [9].".into()),
        Reply::Text("Wet plots [1] and frost [8].".into()),
    ]);

    let events = ask(&t, &client, "What did the survey find?").await;
    assert!(events.contains("event: restart"), "the writer retried");
    let retry = t.openrouter.requests().last().unwrap().to_string();
    assert!(retry.contains("It cited [9]"), "the retry names the invalid citation");
    let reply = done(&events);
    assert!(reply.contains("Wet plots") && !reply.contains("[8]"), "the invalid citation is removed: {reply}");
    assert!(reply.contains("did not match the evidence"), "with a warning");
    t.cleanup().await;
}

#[tokio::test]
async fn a_question_the_documents_cannot_answer_is_answered_plainly() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    t.openrouter.reply(delegated("quarterly revenue"));
    t.openrouter.reply([Reply::Text("This was not found in your documents.".into())]);

    let reply = done(&ask(&t, &client, "What was last quarter's revenue?").await);
    let writer_prompt = t.openrouter.requests().last().unwrap().to_string();
    assert!(writer_prompt.contains("none was found in the user's documents"), "the writer is told there is no evidence");
    assert!(reply.contains("not found in your documents") && !reply.contains("class=\"citation\""), "{reply}");
    t.cleanup().await;
}
