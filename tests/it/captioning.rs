//! Ticket 19: figure captioning, through ingestion with OpenRouter stubbed.

use serde_json::Value;
use uuid::Uuid;

use crate::{
    stub::Reply,
    support::{TestApp, VALID_KEY, ledger, signed_in, upload_indexed, wait_for_stage},
};

/// `/v1/search` for `query`, as JSON.
async fn search(t: &TestApp, client: &reqwest::Client, query: &str) -> Value {
    let url = reqwest::Url::parse_with_params(&format!("{}/v1/search", t.url), [("q", query)]).unwrap();
    client.get(url).send().await.unwrap().json().await.unwrap()
}

/// The figure passages a search returned.
fn figures(found: &Value) -> Vec<Value> {
    found["documents"].as_array().unwrap().iter().flat_map(|d| d["passages"].as_array().unwrap().clone()).filter(|p| p["kind"] == "figure").collect()
}

#[tokio::test]
async fn a_charts_caption_is_found_by_search_opens_the_viewer_at_the_figure_and_is_metered_to_the_document() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    t.openrouter.reply([Reply::Text("A bar chart comparing soil samples collected at four sites.".into())]);
    let document = upload_indexed(&t, &client).await;

    let caption_request = t.openrouter.requests().into_iter().find(|r| r.to_string().contains("You are the captioner")).expect("a caption call");
    assert!(caption_request.to_string().contains("data:image/png;base64,"), "the model sees the figure's crop");
    let found = figures(&search(&t, &client, "bar chart of soil samples").await);
    assert_eq!(found.len(), 1, "search finds the caption: {found:?}");
    let region = &found[0]["regions"][0];
    let passage = found[0]["id"].as_str().unwrap();
    let viewer = client
        .get(format!("{}/documents/{document}/view?passage={passage}", t.url))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let left = format!("left: {}%", region["left"].as_f64().unwrap() * 100.0);
    assert!(viewer.contains("class=\"highlight") && viewer.contains(&left), "the viewer highlights the figure's region: {left}");

    let captions: Vec<_> = ledger(&t, workspace).await.into_iter().filter(|e| e.agent_role == "captioner" && e.purpose == "ingestion").collect();
    assert_eq!(captions.len(), 1);
    assert_eq!(captions[0].origin_id, document, "the caption call's origin is the document");
    assert_eq!(captions[0].model, "acme/medium-vision", "a vision model captions");
    t.cleanup().await;
}

#[tokio::test]
async fn without_a_vision_model_the_document_is_indexed_with_captioning_skipped() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    let pool = [("models", "acme/small-tools"), ("models", "acme/large-tools")];
    client.post(format!("{}/settings/pool", t.url)).form(&pool).send().await.unwrap();

    upload_indexed(&t, &client).await;
    let rows = client.get(format!("{}/pipeline/rows", t.url)).send().await.unwrap().text().await.unwrap();
    assert!(rows.contains("Captioning skipped: no vision model in the pool"), "{rows}");
    assert!(ledger(&t, workspace).await.iter().all(|e| e.agent_role != "captioner"), "no caption calls");
    t.cleanup().await;
}

#[tokio::test]
async fn re_caption_replaces_the_captions_without_duplicating_figure_passages() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    t.openrouter.reply([Reply::Text("An old caption about moss.".into())]);
    let document: Uuid = upload_indexed(&t, &client).await;

    t.openrouter.reply([Reply::Text("A bar chart comparing soil samples collected at four sites.".into())]);
    let response = client.post(format!("{}/documents/{document}/recaption", t.url)).send().await.unwrap();
    assert!(response.status().is_redirection());
    let mut text = String::new();
    for _ in 0..300 {
        text = sqlx::query_scalar("SELECT text FROM passages WHERE kind = 'figure'").fetch_one(&t.app.db).await.unwrap();
        if text.contains("bar chart") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(text.contains("bar chart"), "a fresh caption: {text}");
    assert_eq!(wait_for_stage(&t, "indexed").await, "indexed");
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM passages WHERE kind = 'figure'").fetch_one(&t.app.db).await.unwrap();
    assert_eq!(count, 1, "one figure passage in Postgres");
    assert_eq!(figures(&search(&t, &client, "bar chart soil samples").await).len(), 1, "and in Meilisearch");
    let old = figures(&search(&t, &client, "old caption about moss").await);
    assert!(old.iter().all(|p| !p["text"].as_str().unwrap().contains("moss")), "the old caption is gone: {old:?}");
    let workspace: Uuid = sqlx::query_scalar("SELECT id FROM workspaces").fetch_one(&t.app.db).await.unwrap();
    let hits = atlas::knowledge::search_knowledge(&t.app, workspace, "bar chart soil samples moss caption", None, 50).await.unwrap();
    let figure_hits: Vec<_> = hits.iter().filter(|h| h.passage.kind == "figure").collect();
    assert_eq!(figure_hits.len(), 1, "and in Qdrant");
    assert!(figure_hits[0].passage.text.contains("bar chart"));
    t.cleanup().await;
}
