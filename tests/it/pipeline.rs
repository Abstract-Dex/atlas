//! Ticket 09: uploading PDFs and the Pipeline tab, through the HTTP API.

use std::time::Duration;

use reqwest::multipart::{Form, Part};

use crate::support::{TestApp, VALID_KEY, location, signed_in};

async fn upload(t: &TestApp, client: &reqwest::Client, name: &str, bytes: Vec<u8>) -> reqwest::Response {
    let form = Form::new().part("file", Part::bytes(bytes).file_name(name.to_string()));
    client.post(format!("{}/documents", t.url)).multipart(form).send().await.unwrap()
}

/// Polls the Pipeline rows until the document shows `stage`, collecting every stage seen.
async fn wait_for(t: &TestApp, client: &reqwest::Client, stage: &str) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut rows = String::new();
    for _ in 0..1200 {
        rows = client.get(format!("{}/pipeline/rows", t.url)).send().await.unwrap().text().await.unwrap();
        if let Some(current) = rows.split("data-stage=\"").nth(1).and_then(|rest| rest.split('"').next()) {
            if seen.last().map(String::as_str) != Some(current) {
                seen.push(current.to_string());
            }
            if current == stage {
                return seen;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never reached {stage}; saw {seen:?}; last rows: {rows}");
}

#[tokio::test]
async fn an_uploaded_pdf_moves_through_the_pipeline_live() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    let pdf = std::fs::read("tests/fixtures/sample.pdf").unwrap();

    let response = upload(&t, &client, "field-report.pdf", pdf.clone()).await;
    let first = location(&response).to_string();
    assert!(first.starts_with("/pipeline#document-"));
    let page = client.get(format!("{}/pipeline", t.url)).send().await.unwrap().text().await.unwrap();
    assert!(page.contains("field-report.pdf"));

    t.start_worker(1);
    let seen = wait_for(&t, &client, "indexed").await;
    assert!(seen.contains(&"converting".to_string()) || seen.contains(&"chunking".to_string()), "stages show live: {seen:?}");
    let rows = client.get(format!("{}/pipeline/rows", t.url)).send().await.unwrap().text().await.unwrap();
    assert!(rows.contains("converting") && rows.contains(" ms"), "durations are shown: {rows}");

    let again = upload(&t, &client, "copy.pdf", pdf).await;
    assert_eq!(location(&again), first, "the same content is the same document");
    let documents: i64 = sqlx::query_scalar("SELECT count(*) FROM documents").fetch_one(&t.app.db).await.unwrap();
    assert_eq!(documents, 1);
    let regions: Vec<serde_json::Value> = sqlx::query_scalar("SELECT regions FROM passages").fetch_all(&t.app.db).await.unwrap();
    assert!(!regions.is_empty() && regions.iter().all(|r| r[0]["page"].is_number()), "passages are stored with regions");
    t.cleanup().await;
}

#[tokio::test]
async fn non_pdfs_and_files_over_100_mb_are_refused() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;

    let text = upload(&t, &client, "notes.txt", b"just some notes".to_vec()).await;
    assert_eq!(text.status(), 415);
    assert!(text.text().await.unwrap().contains("Only PDF files can be uploaded."));

    let mut huge = b"%PDF-1.4\n".to_vec();
    huge.resize(100 * 1024 * 1024 + 1, b' ');
    let large = upload(&t, &client, "huge.pdf", huge).await;
    assert_eq!(large.status(), 413);
    assert!(large.text().await.unwrap().contains("Files can be at most 100 MB."));
    let documents: i64 = sqlx::query_scalar("SELECT count(*) FROM documents").fetch_one(&t.app.db).await.unwrap();
    assert_eq!(documents, 0);
    t.cleanup().await;
}

#[tokio::test]
async fn a_failing_conversion_is_retried_three_times_then_offers_retry() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    upload(&t, &client, "broken.pdf", b"%PDF-1.4\nthis is not really a PDF".to_vec()).await;

    t.start_worker(1);
    wait_for(&t, &client, "failed").await;
    let attempts: i32 = sqlx::query_scalar("SELECT attempts FROM jobs").fetch_one(&t.app.db).await.unwrap();
    assert_eq!(attempts, 3);
    let rows = client.get(format!("{}/pipeline/rows", t.url)).send().await.unwrap().text().await.unwrap();
    assert!(rows.contains("Retry"), "a failed document offers Retry");
    let error: Option<String> = sqlx::query_scalar("SELECT error FROM documents").fetch_one(&t.app.db).await.unwrap();
    assert!(error.is_some_and(|e| !e.is_empty()), "the error is shown");

    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM documents").fetch_one(&t.app.db).await.unwrap();
    let response = client.post(format!("{}/documents/{id}/retry", t.url)).send().await.unwrap();
    assert_eq!(location(&response), "/pipeline");
    wait_for(&t, &client, "failed").await;
    let attempts: i32 = sqlx::query_scalar("SELECT attempts FROM jobs").fetch_one(&t.app.db).await.unwrap();
    assert_eq!(attempts, 3, "Retry gave it three fresh attempts");
    t.cleanup().await;
}
