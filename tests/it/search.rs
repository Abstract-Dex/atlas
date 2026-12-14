//! Ticket 11: people's search, at the Meilisearch adapter seam and through the Knowledge tab.

use std::time::Duration;

use atlas::{converter::Region, embedder, qdrant::IndexedPassage};
use reqwest::multipart::{Form, Part};
use uuid::Uuid;

use crate::support::{TestApp, VALID_KEY, signed_in};

async fn index(t: &TestApp, workspace_id: Uuid, texts: &[&str]) -> Uuid {
    let owned: Vec<String> = texts.iter().map(|s| s.to_string()).collect();
    let vectors = tokio::task::spawn_blocking(move || embedder::load(".models".as_ref()).unwrap().passages(&owned).unwrap())
        .await
        .unwrap();
    let document_id = Uuid::new_v4();
    let passages: Vec<IndexedPassage> = texts
        .iter()
        .zip(vectors)
        .map(|(text, dense)| IndexedPassage {
            kind: "passage".into(),
            id: Uuid::new_v4(),
            workspace_id,
            document_id,
            text: text.to_string(),
            headings: vec![],
            regions: vec![Region { page: 2, left: 0.1, top: 0.1, right: 0.9, bottom: 0.2 }],
            dense,
        })
        .collect();
    t.app.search.index_passages(document_id, &passages).await.unwrap();
    document_id
}

async fn search(t: &TestApp, workspace_id: Uuid, query: &str) -> Vec<atlas::meili::PassageMatch> {
    let owned = query.to_string();
    let vector = tokio::task::spawn_blocking(move || embedder::load(".models".as_ref()).unwrap().query(&owned).unwrap()).await.unwrap();
    t.app.search.search_passages(workspace_id, query, &vector, None, 10).await.unwrap()
}

#[tokio::test]
async fn hybrid_search_tolerates_typos_finds_meaning_and_stays_in_its_workspace() {
    let t = TestApp::spawn().await;
    let (mine, theirs) = (Uuid::new_v4(), Uuid::new_v4());
    index(&t, mine, &[
        "Electric vehicles need fewer repairs than petrol engines do.",
        "Our cat sleeps most of the afternoon on the warm windowsill.",
        "The bakery on the corner sells sourdough bread every morning.",
    ])
    .await;
    let their_document = index(&t, theirs, &["Cars and vehicles of every kind fill the other workspace's garage."]).await;
    let record = |id, workspace_id| atlas::meili::DocumentRecord {
        id, workspace_id, filename: "garage.pdf".into(), status: "indexed".into(), tags: vec![], created_at: 0, page_count: None, passage_count: None,
    };
    t.app.search.put_document(&record(their_document, theirs)).await.unwrap();

    let typo = search(&t, mine, "vehicels").await;
    assert!(typo[0].highlight.contains("<mark>vehicles</mark>"), "a typo still matches, highlighted: {}", typo[0].highlight);
    assert_eq!(typo[0].passage.page, 2);

    let meaning = search(&t, mine, "cars").await;
    assert!(meaning[0].passage.text.starts_with("Electric vehicles"), "meaning finds it without a shared word: {meaning:?}");

    assert!(meaning.iter().all(|hit| hit.passage.workspace_id == mine), "never another workspace's passages");
    let browse = t.app.search.browse(mine, &Default::default(), 100).await.unwrap();
    assert!(browse.documents.is_empty(), "nor its documents");
    t.cleanup().await;
}

async fn get(client: &reqwest::Client, url: String) -> String {
    client.get(url).send().await.unwrap().text().await.unwrap()
}

#[tokio::test]
async fn the_knowledge_tab_browses_filters_and_searches_documents() {
    let t = TestApp::spawn().await;
    let client = signed_in(&t).await;
    t.create_workspace(&client, "Research", VALID_KEY).await;
    let pdf = std::fs::read("tests/fixtures/sample.pdf").unwrap();
    let form = Form::new().part("file", Part::bytes(pdf).file_name("field-report.pdf"));
    client.post(format!("{}/documents", t.url)).multipart(form).send().await.unwrap();
    let listed = get(&client, format!("{}/knowledge", t.url)).await;
    assert!(listed.contains("field-report.pdf") && listed.contains("processing (1)"), "listed while processing: {listed}");

    t.start_worker(1);
    for _ in 0..1200 {
        if get(&client, format!("{}/knowledge/results", t.url)).await.contains("indexed (1)") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let id: Uuid = sqlx::query_scalar("SELECT id FROM documents").fetch_one(&t.app.db).await.unwrap();
    client.post(format!("{}/documents/{id}/tags", t.url)).form(&[("tags", "survey, soil")]).send().await.unwrap();

    let tagged = get(&client, format!("{}/knowledge/results?tag=soil", t.url)).await;
    assert!(tagged.contains("field-report.pdf") && tagged.contains("soil (1)"), "tag filter and count: {tagged}");
    let untagged = get(&client, format!("{}/knowledge/results?tag=finance", t.url)).await;
    assert!(!untagged.contains("field-report.pdf"), "a filter with no match lists nothing");
    let old = get(&client, format!("{}/knowledge/results?status=failed", t.url)).await;
    assert!(!old.contains("field-report.pdf"), "status filter");

    let results = get(&client, format!("{}/knowledge/results?q=moistrue", t.url)).await;
    assert!(results.contains("field-report.pdf") && results.contains("<mark>moisture</mark>"), "typo search highlights: {results}");

    let api: serde_json::Value = client.get(format!("{}/v1/search?q=wet+ground", t.url)).send().await.unwrap().json().await.unwrap();
    assert_eq!(api["documents"][0]["filename"], "field-report.pdf");
    assert!(api["documents"][0]["passages"][0]["regions"][0]["page"].is_number());
    t.cleanup().await;
}
