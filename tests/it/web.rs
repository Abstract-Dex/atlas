//! Ticket 17: the web research agent, with OpenRouter and Brave Search stubbed.

use serde_json::{Value, json};

use crate::{
    stub::Reply,
    support::{TestApp, VALID_KEY, ask, signed_in},
};

const BRAVE_KEY: &str = "BSA-test-key-123456";

/// The newest chat request from `agent`, as JSON.
fn last_request(t: &TestApp, agent: &str) -> Value {
    let marker = format!("You are the {agent}");
    t.openrouter.requests().into_iter().rev().find(|r| r.to_string().contains(&marker)).unwrap_or_else(|| panic!("no request from the {agent}"))
}

/// The names of the tools a request offered.
fn tools(request: &Value) -> Vec<String> {
    request["tools"].as_array().into_iter().flatten().filter_map(|t| t["function"]["name"].as_str().map(str::to_owned)).collect()
}

async fn turn_on_web_access(t: &TestApp, client: &reqwest::Client) {
    let form = [("web_access", "on"), ("brave_key", BRAVE_KEY)];
    let response = client.post(format!("{}/settings/web-access", t.url)).form(&form).send().await.unwrap();
    assert!(response.status().is_redirection(), "web access is turned on: {}", response.status());
}

#[tokio::test]
async fn with_web_access_off_the_orchestrator_is_not_offered_the_web_research_agent() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    let settings = client.get(format!("{}/settings", t.url)).send().await.unwrap().text().await.unwrap();
    assert!(settings.contains("name=\"web_access\"") && !settings.contains("name=\"web_access\" checked"), "it is off by default");

    t.openrouter.reply([Reply::Text("No retrieval.".into()), Reply::Text("Hello!".into())]);
    ask(&t, &client, "What time does the harbour open today?").await;
    let offered = tools(&last_request(&t, "orchestrator"));
    assert!(offered.contains(&"ask_knowledge_agent".to_string()) && !offered.contains(&"ask_web_research_agent".to_string()), "{offered:?}");
    t.cleanup().await;
}

#[tokio::test]
async fn with_web_access_on_a_question_needing_current_information_is_answered_citing_web_sources() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    turn_on_web_access(&t, &client).await;
    let stored: Vec<u8> = sqlx::query_scalar("SELECT brave_key FROM workspaces").fetch_one(&t.app.db).await.unwrap();
    assert!(!stored.windows(BRAVE_KEY.len()).any(|w| w == BRAVE_KEY.as_bytes()), "the Brave key is not stored in plaintext");

    let harbour = t.openrouter.page_url("harbour");
    t.openrouter.reply([
        Reply::ToolCall("ask_web_research_agent", json!({ "request": "harbour opening hours" })),
        Reply::ToolCall("web_search", json!({ "query": "harbour opening hours" })),
        Reply::ToolCall("fetch_url", json!({ "url": harbour })),
        Reply::Text("Found.".into()),
        Reply::Text("Evidence gathered.".into()),
        Reply::Text("The harbour opens at 05:30 [1].".into()),
    ]);
    let events = ask(&t, &client, "What time does the harbour open now?").await;
    assert_eq!(t.openrouter.brave_keys(), [BRAVE_KEY], "search used the workspace's Brave key");
    let writer = last_request(&t, "writer").to_string();
    assert!(writer.contains("opens at 05:30") && !writer.contains("var secret"), "the writer reads the page's text: {writer}");
    let done = events.split("event: done").nth(1).expect("a done event");
    assert!(done.contains(&format!("href=\"{harbour}\"")), "the citation links to the web source: {done}");
    t.cleanup().await;
}

#[tokio::test]
async fn fetch_url_opens_only_urls_that_search_returned_or_the_user_typed() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    turn_on_web_access(&t, &client).await;

    let typed = t.openrouter.page_url("ferry");
    t.openrouter.reply([
        Reply::ToolCall("ask_web_research_agent", json!({ "request": "harbour and ferry times" })),
        Reply::ToolCall("web_search", json!({ "query": "harbour" })),
        Reply::ToolCall("fetch_url", json!({ "url": format!("{}?q=admin", t.openrouter.page_url("harbour")) })),
        Reply::ToolCall("fetch_url", json!({ "url": t.openrouter.page_url("elsewhere") })),
        Reply::ToolCall("fetch_url", json!({ "url": typed })),
        Reply::Text("Found.".into()),
        Reply::Text("Evidence gathered.".into()),
        Reply::Text("The ferry opens at 05:30 [3].".into()),
    ]);
    ask(&t, &client, &format!("When does the ferry at {typed} open?")).await;
    let web = last_request(&t, "web research agent").to_string();
    assert_eq!(web.matches("fetch_url only opens").count(), 2, "both unlisted URLs are refused: {web}");
    assert!(web.contains("The ferry"), "the URL the user typed is opened");
    t.cleanup().await;
}
