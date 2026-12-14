//! Ticket 10: fused retrieval at the Qdrant adapter seam.

use atlas::{
    converter::Region,
    embedder,
    qdrant::{Hit, IndexedPassage},
};
use uuid::Uuid;

use crate::support::TestApp;

const PASSAGES: &[&str] = &[
    "The committee approved the budget for the new library after a long debate.",
    "Our cat sleeps most of the afternoon on the warm windowsill.",
    "Reactor coolant pump seal ZX-4471 must be replaced every eighteen months.",
    "Heavy rain flooded the valley roads, and several villages were cut off for days.",
    "The bakery on the corner sells sourdough bread every morning.",
];

async fn index(t: &TestApp, workspace_id: Uuid, texts: &[&str]) {
    let owned: Vec<String> = texts.iter().map(|s| s.to_string()).collect();
    let vectors = tokio::task::spawn_blocking(move || embedder::load(".models".as_ref()).unwrap().passages(&owned).unwrap())
        .await
        .unwrap();
    let document_id = Uuid::new_v4();
    let passages = texts
        .iter()
        .zip(vectors)
        .map(|(text, dense)| IndexedPassage {
            kind: "passage".into(),
            id: Uuid::new_v4(),
            workspace_id,
            document_id,
            text: text.to_string(),
            headings: vec![],
            regions: vec![Region { page: 1, left: 0.1, top: 0.1, right: 0.9, bottom: 0.2 }],
            dense,
        })
        .collect();
    t.app.passages.index_document(document_id, passages).await.unwrap();
}

async fn search_knowledge(t: &TestApp, workspace_id: Uuid, query: &str, limit: u64) -> Vec<Hit> {
    let owned = query.to_string();
    let dense = tokio::task::spawn_blocking(move || embedder::load(".models".as_ref()).unwrap().query(&owned).unwrap()).await.unwrap();
    t.app.passages.search(workspace_id, query, dense, None, limit).await.unwrap()
}

#[tokio::test]
async fn fused_retrieval_finds_paraphrases_and_rare_terms_within_one_workspace() {
    let t = TestApp::spawn().await;
    let (mine, theirs) = (Uuid::new_v4(), Uuid::new_v4());
    index(&t, mine, PASSAGES).await;
    index(&t, theirs, &["Reactor coolant pump seal ZX-4471 also appears in the other workspace's manual."]).await;

    let paraphrase = search_knowledge(&t, mine, "storms caused floods that isolated towns", 3).await;
    assert!(paraphrase[0].passage.text.starts_with("Heavy rain"), "dense finds the paraphrase: {:?}", paraphrase[0].passage.text);

    let rare = search_knowledge(&t, mine, "ZX-4471", 3).await;
    assert!(rare[0].passage.text.contains("ZX-4471"), "BM25 finds the exact term");
    assert_eq!(rare[0].passage.regions[0].page, 1, "hits carry their regions");

    let all = search_knowledge(&t, mine, "ZX-4471 reactor manual", 20).await;
    assert!(all.iter().all(|hit| hit.passage.workspace_id == mine), "never another workspace's passages");
    t.cleanup().await;
}
