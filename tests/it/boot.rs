//! Ticket 01: a fresh install boots and creates everything it needs.

use qdrant_client::qdrant::{Modifier, vectors_config::Config as VectorsConfig};

use crate::support::TestApp;

#[tokio::test]
async fn serve_answers_health_and_console() {
    let t = TestApp::spawn().await;
    let health = reqwest::get(format!("{}/healthz", t.url)).await.unwrap();
    assert_eq!(health.status(), 200);
    let console = reqwest::get(&t.url).await.unwrap();
    assert_eq!(console.status(), 200);
    assert!(console.text().await.unwrap().contains("Atlas"));
    t.cleanup().await;
}

#[tokio::test]
async fn boot_creates_collection_with_dense_bm25_and_tenant_index() {
    let t = TestApp::spawn().await;
    let passages = &t.app.passages;
    assert!(passages.collection().starts_with("atlas"));
    let info = passages.client().collection_info(passages.collection()).await.unwrap().result.unwrap();
    let params = info.config.unwrap().params.unwrap();
    let Some(VectorsConfig::ParamsMap(dense)) = params.vectors_config.unwrap().config else {
        panic!("expected named vectors");
    };
    assert_eq!(dense.map["dense"].size, 384);
    let bm25 = &params.sparse_vectors_config.unwrap().map["bm25"];
    assert_eq!(bm25.modifier, Some(Modifier::Idf as i32));
    let index = &info.payload_schema["workspace_id"];
    let Some(qdrant_client::qdrant::payload_index_params::IndexParams::KeywordIndexParams(keyword)) =
        index.params.as_ref().and_then(|p| p.index_params.clone())
    else {
        panic!("expected a keyword index on workspace_id");
    };
    assert_eq!(keyword.is_tenant, Some(true));
    for uid in t.app.search.index_names() {
        assert!(uid.starts_with("atlas"));
        t.app.search.client().get_index(uid).await.expect("index exists");
    }
    t.cleanup().await;
}

#[tokio::test]
async fn second_boot_reuses_existing_resources() {
    let t = TestApp::spawn().await;
    atlas::app::App::start(t.app.config.clone()).await.expect("second boot");
    t.cleanup().await;
}

#[tokio::test]
async fn object_store_rejects_unauthenticated_requests() {
    let t = TestApp::spawn().await;
    let s3 = &t.app.config.s3;
    let response = reqwest::get(format!("{}/{}", s3.endpoint, s3.bucket)).await.unwrap();
    assert_eq!(response.status(), 403);
    t.cleanup().await;
}

#[test]
fn init_keeps_existing_secrets() {
    let dir = std::env::temp_dir().join(format!("atlas-init-{}", uuid::Uuid::new_v4()));
    atlas::init::run(&dir).unwrap();
    let first = std::fs::read_to_string(dir.join("app_key")).unwrap();
    atlas::init::run(&dir).unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("app_key")).unwrap(), first);
    atlas::config::decode_app_key(&first).unwrap();
    let identities = std::fs::read_to_string(dir.join("s3.json")).unwrap();
    assert!(identities.contains(&std::fs::read_to_string(dir.join("s3_secret_key")).unwrap()));
    for name in ["postgres_password", "meili_master_key", "s3_access_key"] {
        assert!(!std::fs::read_to_string(dir.join(name)).unwrap().is_empty());
    }
    std::fs::remove_dir_all(dir).unwrap();
}
