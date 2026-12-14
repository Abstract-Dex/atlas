//! Ticket 20: deleting and re-ingesting a document, against every store.

use std::collections::HashSet;

use serde_json::Value;
use uuid::Uuid;

use crate::support::{TestApp, VALID_KEY, signed_in, upload_indexed, wait_for_stage};

/// The passage ids `/v1/search` returns for `query`.
async fn searched(t: &TestApp, client: &reqwest::Client, query: &str) -> HashSet<String> {
    let url = reqwest::Url::parse_with_params(&format!("{}/v1/search", t.url), [("q", query)]).unwrap();
    let found: Value = client.get(url).send().await.unwrap().json().await.unwrap();
    found["documents"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|d| d["passages"].as_array().unwrap().iter().map(|p| p["id"].as_str().unwrap().to_string()))
        .collect()
}

/// The passage ids Harness retrieval returns for `query`.
async fn retrieved(t: &TestApp, workspace: Uuid, query: &str) -> HashSet<String> {
    let hits = atlas::knowledge::search_knowledge(&t.app, workspace, query, None, 20).await.unwrap();
    hits.into_iter().map(|h| h.passage.id.to_string()).collect()
}

async fn passage_ids(t: &TestApp) -> HashSet<String> {
    let ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM passages").fetch_all(&t.app.db).await.unwrap();
    ids.into_iter().map(|id| id.to_string()).collect()
}

const QUERY: &str = "eastern plots moisture survey";

#[tokio::test]
async fn a_deleted_document_disappears_at_once_and_is_then_removed_from_every_store() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace: Uuid = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    let document = upload_indexed(&t, &client).await;
    let storage_key: String = sqlx::query_scalar("SELECT storage_key FROM documents").fetch_one(&t.app.db).await.unwrap();
    let figure_key: String = sqlx::query_scalar("SELECT image_key FROM figures").fetch_one(&t.app.db).await.unwrap();
    assert!(!searched(&t, &client, QUERY).await.is_empty() && !retrieved(&t, workspace, QUERY).await.is_empty());

    let response = client.post(format!("{}/documents/{document}/delete", t.url)).send().await.unwrap();
    assert!(response.status().is_redirection());
    let knowledge = client.get(format!("{}/knowledge", t.url)).send().await.unwrap().text().await.unwrap();
    assert!(!knowledge.contains("field-report.pdf"), "gone from browse at once");
    assert!(searched(&t, &client, QUERY).await.is_empty(), "and from search");
    assert!(retrieved(&t, workspace, QUERY).await.is_empty(), "and from Harness retrieval");
    let viewer = client.get(format!("{}/documents/{document}/view", t.url)).send().await.unwrap();
    assert_eq!(viewer.status(), 404);

    let mut left = 1;
    for _ in 0..300 {
        left = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM documents").fetch_one(&t.app.db).await.unwrap();
        if left == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(left, 0, "the job removes it from Postgres");
    assert!(t.app.storage.get(&storage_key).await.is_err() && t.app.storage.get(&figure_key).await.is_err(), "and from SeaweedFS");
    let remaining: i64 = sqlx::query_scalar("SELECT (SELECT count(*) FROM passages) + (SELECT count(*) FROM figures) + (SELECT count(*) FROM pages)")
        .fetch_one(&t.app.db)
        .await
        .unwrap();
    assert_eq!(remaining, 0, "with its passages, figures and pages");
    let dense = atlas::embedder::load(&t.app.config.models_dir).unwrap().query(QUERY).unwrap();
    let qdrant = t.app.passages.search(workspace, QUERY, dense.clone(), Some(&[document]), 50).await.unwrap();
    assert!(qdrant.is_empty(), "and from Qdrant");
    let meili = t.app.search.search_passages(workspace, QUERY, &dense, Some(&[document]), 50).await.unwrap();
    assert!(meili.is_empty(), "and its passages from Meilisearch");
    let browse = t.app.search.browse(workspace, &atlas::meili::DocumentFilter::default(), 50).await.unwrap();
    assert!(browse.documents.is_empty(), "and its browse record");
    t.cleanup().await;
}

#[tokio::test]
async fn search_shows_the_old_passages_until_the_re_ingested_ones_are_indexed_then_only_the_new() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace: Uuid = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    let document = upload_indexed(&t, &client).await;
    let old = passage_ids(&t).await;

    let response = client.post(format!("{}/documents/{document}/reingest", t.url)).send().await.unwrap();
    assert!(response.status().is_redirection());
    let mut seen = Vec::new();
    loop {
        let stage: String = sqlx::query_scalar("SELECT stage FROM documents").fetch_one(&t.app.db).await.unwrap();
        seen.push((searched(&t, &client, QUERY).await, retrieved(&t, workspace, QUERY).await));
        let jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM jobs WHERE state IN ('queued', 'running')").fetch_one(&t.app.db).await.unwrap();
        if stage == "indexed" && jobs == 0 {
            break;
        }
    }
    let new: HashSet<String> = passage_ids(&t).await;
    assert!(new.is_disjoint(&old), "re-ingest built new passages");
    for (people, harness) in &seen {
        for found in [people, harness] {
            assert!(!found.is_empty(), "search never shows a gap");
            assert!(found.is_subset(&old) || found.is_subset(&new), "nor a mix of old and new: {found:?}");
        }
    }
    let (people, harness) = (searched(&t, &client, QUERY).await, retrieved(&t, workspace, QUERY).await);
    assert!(people.is_subset(&new) && harness.is_subset(&new), "then only the new ones");
    t.cleanup().await;
}

#[tokio::test]
async fn a_failed_re_ingest_leaves_the_old_passages_in_place() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    let workspace: Uuid = t.create_workspace(&client, "Research", VALID_KEY).await.parse().unwrap();
    let document = upload_indexed(&t, &client).await;
    let old = passage_ids(&t).await;
    // Without its original, conversion fails on every attempt.
    let storage_key: String = sqlx::query_scalar("SELECT storage_key FROM documents").fetch_one(&t.app.db).await.unwrap();
    t.app.storage.delete_prefix(&storage_key).await.unwrap();

    client.post(format!("{}/documents/{document}/reingest", t.url)).send().await.unwrap();
    let mut state = String::new();
    for _ in 0..300 {
        state = sqlx::query_scalar("SELECT state FROM jobs ORDER BY created_at DESC LIMIT 1").fetch_one(&t.app.db).await.unwrap();
        if state == "failed" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(state, "failed");
    assert_eq!(wait_for_stage(&t, "indexed").await, "indexed", "the document stays indexed");
    let rows = client.get(format!("{}/pipeline/rows", t.url)).send().await.unwrap().text().await.unwrap();
    assert!(rows.contains("Re-ingest failed"), "and says the re-ingest failed");
    assert_eq!(passage_ids(&t).await, old, "the old passages are in place");
    let (people, harness) = (searched(&t, &client, QUERY).await, retrieved(&t, workspace, QUERY).await);
    assert!(!people.is_empty() && people.is_subset(&old) && !harness.is_empty() && harness.is_subset(&old));
    t.cleanup().await;
}
