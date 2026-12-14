//! Ticket 18: the OpenAI-compatible API and the model override, with OpenRouter stubbed.

use serde_json::{Value, json};

use crate::{
    stub::Reply,
    support::{POOL, TestApp, VALID_KEY, ledger, signed_in, upload_indexed},
};

/// Creates an API key in Settings and returns it, as the page shows it once.
async fn create_key(t: &TestApp, client: &reqwest::Client) -> String {
    let page = client.post(format!("{}/settings/api-keys", t.url)).form(&[("name", "scripts")]).send().await.unwrap().text().await.unwrap();
    page.split("id=\"new-api-key\">").nth(1).expect("the new key is shown").split('<').next().unwrap().to_string()
}

/// The orchestrator delegates, the knowledge agent searches once, and the writer cites [1].
fn cited_turn(t: &TestApp) {
    t.openrouter.reply([
        Reply::ToolCall("ask_knowledge_agent", json!({ "request": "soil moisture" })),
        Reply::ToolCall("search_knowledge", json!({ "query": "soil moisture" })),
        Reply::Text("Searched.".into()),
        Reply::Text("Evidence gathered.".into()),
        Reply::Text("The plots were wet [1].".into()),
    ]);
}

async fn complete(t: &TestApp, key: &str, body: Value) -> reqwest::Response {
    reqwest::Client::new().post(format!("{}/v1/chat/completions", t.url)).bearer_auth(key).json(&body).send().await.unwrap()
}

/// The JSON chunks of an OpenAI-format stream, up to `[DONE]`.
fn chunks(stream: &str) -> Vec<Value> {
    let data: Vec<&str> = stream.lines().filter_map(|l| l.strip_prefix("data: ").or(l.strip_prefix("data:"))).collect();
    assert_eq!(data.last().map(|d| d.trim()), Some("[DONE]"), "the stream ends with [DONE]: {stream}");
    data[..data.len() - 1].iter().map(|d| serde_json::from_str(d).unwrap()).collect()
}

#[tokio::test]
async fn an_openai_client_with_an_api_key_gets_a_streamed_cited_answer_from_the_keys_workspace() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    let document = upload_indexed(&t, &client).await;
    let key = create_key(&t, &client).await;
    cited_turn(&t);

    let body = json!({ "model": "auto", "stream": true, "messages": [{ "role": "user", "content": "How wet were the plots?" }] });
    let response = complete(&t, &key, body).await;
    assert_eq!(response.status(), 200);
    assert!(response.headers()["content-type"].to_str().unwrap().starts_with("text/event-stream"));
    let chunks = chunks(&response.text().await.unwrap());
    assert!(chunks.iter().all(|c| c["object"] == "chat.completion.chunk"), "{chunks:?}");
    let content: String = chunks.iter().filter_map(|c| c["choices"][0]["delta"]["content"].as_str()).collect();
    assert_eq!(content, "The plots were wet [1].", "only the writer's tokens are streamed");
    let last = chunks.last().unwrap();
    assert_eq!(last["choices"][0]["finish_reason"], "stop");
    let citation = &last["citations"][0];
    assert_eq!(citation["index"], 1);
    assert_eq!(citation["document_id"], document.to_string());
    assert!(citation["passage_id"].is_string() && citation["page"].is_i64(), "{citation}");
    assert!(!citation["regions"].as_array().unwrap().is_empty(), "the citation carries its regions: {citation}");
    let steps: i64 = sqlx::query_scalar("SELECT count(*) FROM trace_steps").fetch_one(&t.app.db).await.unwrap();
    assert!(steps >= 4, "the full trace is stored");
    t.cleanup().await;
}

#[tokio::test]
async fn the_model_field_routes_with_auto_pins_a_pool_model_and_refuses_others() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    let mut pool: Vec<(&str, &str)> = POOL.iter().map(|id| ("models", *id)).collect();
    pool.push(("models", "acme/cheap-chat"));
    client.post(format!("{}/settings/pool", t.url)).form(&pool).send().await.unwrap();
    let key = create_key(&t, &client).await;
    let ask = |model: &str| json!({ "model": model, "messages": [{ "role": "user", "content": "Hello there" }] });

    t.openrouter.reply([Reply::Text("No retrieval.".into()), Reply::Text("Hi!".into())]);
    let pinned: Value = complete(&t, &key, ask("acme/large-tools")).await.json().await.unwrap();
    assert_eq!(pinned["choices"][0]["message"]["content"], "Hi!", "{pinned}");
    let entries = ledger(&t, workspace).await;
    assert!(entries.iter().all(|e| e.purpose == "chat" && e.model == "acme/large-tools"), "every call is pinned, and Jev is not asked: {entries:?}");
    assert!(entries.iter().all(|e| e.reason.contains("override")), "the reason says so");
    let classified: i64 = sqlx::query_scalar("SELECT count(*) FROM ledger_entries WHERE task_type IS NOT NULL OR difficulty IS NOT NULL")
        .fetch_one(&t.app.db)
        .await
        .unwrap();
    assert_eq!(classified, 0, "a pinned call was never classified, so it records no task type or difficulty");

    t.openrouter.reply([Reply::Text("No retrieval.".into()), Reply::Text("Hi!".into())]);
    assert_eq!(complete(&t, &key, ask("auto")).await.status(), 200);
    assert!(ledger(&t, workspace).await.iter().any(|e| e.reason.starts_with("Jev: ")), "auto routes as usual");

    let outside = complete(&t, &key, ask("acme/medium-tools")).await;
    assert_eq!(outside.status(), 400, "a model outside the pool is refused");
    let no_tools = complete(&t, &key, ask("acme/cheap-chat")).await;
    assert_eq!(no_tools.status(), 400);
    let error: Value = no_tools.json().await.unwrap();
    assert!(error["error"]["message"].as_str().unwrap().contains("tool"), "a model without tools fails fast and says why: {error}");
    t.cleanup().await;
}

#[tokio::test]
async fn api_keys_are_stored_hashed_and_a_revoked_key_is_refused() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    let key = create_key(&t, &client).await;
    let secret = key.splitn(3, '-').nth(2).unwrap();
    let stored: String = sqlx::query_scalar("SELECT secret_hash FROM api_keys").fetch_one(&t.app.db).await.unwrap();
    assert!(!stored.contains(secret) && stored.starts_with("$argon2"), "only a hash is stored");
    let settings = client.get(format!("{}/settings", t.url)).send().await.unwrap().text().await.unwrap();
    assert!(!settings.contains(&key), "the key is shown only once");

    let url = format!("{}/v1/search?q=moisture", t.url);
    let search = |key: String| {
        let url = url.clone();
        async move { reqwest::Client::new().get(url).bearer_auth(key).send().await.unwrap().status() }
    };
    assert_eq!(search(key.clone()).await, 200, "/v1/search accepts the key");
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM api_keys").fetch_one(&t.app.db).await.unwrap();
    client.post(format!("{}/settings/api-keys/{id}/revoke", t.url)).send().await.unwrap();
    assert_eq!(search(key.clone()).await, 401, "a revoked key is refused by /v1/search");
    let body = json!({ "model": "auto", "messages": [{ "role": "user", "content": "Hello" }] });
    assert_eq!(complete(&t, &key, body.clone()).await.status(), 401, "and by /v1/chat/completions");
    assert_eq!(complete(&t, &format!("{key}x"), body).await.status(), 401, "as is a wrong key");
    t.cleanup().await;
}

#[tokio::test]
async fn the_console_override_lists_only_pool_models_and_pins_the_turn() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    let page = client.get(format!("{}/chat", t.url)).send().await.unwrap().text().await.unwrap();
    let select = page.split("name=\"model\"").nth(1).expect("an override dropdown").split("</select>").next().unwrap();
    assert!(POOL.iter().all(|id| select.contains(&format!("value=\"{id}\""))) && !select.contains("acme/medium-tools"), "{select}");

    t.openrouter.reply([Reply::Text("No retrieval.".into()), Reply::Text("Hi!".into())]);
    let response =
        client.post(format!("{}/chat", t.url)).form(&[("question", "Hello"), ("model", "acme/large-tools")]).send().await.unwrap();
    let conversation = crate::support::location(&response).to_string();
    let page = client.get(format!("{}{conversation}", t.url)).send().await.unwrap().text().await.unwrap();
    let stream = page.split("data-stream=\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    let events = client.get(format!("{}{stream}", t.url)).send().await.unwrap().text().await.unwrap();
    let label = events.split("class=\"reply-label").nth(1).expect("a label").split("</p>").next().unwrap();
    assert!(label.contains("acme/large-tools") && label.contains("override"), "the label says the turn was pinned: {label}");
    t.cleanup().await;
}
