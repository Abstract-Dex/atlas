//! Starts an isolated Atlas for each test.
//!
//! Each test gets its own Postgres schema and its own `atlas_t…` prefix for
//! Qdrant and Meilisearch, so tests can run in parallel on shared services.

use std::sync::{Arc, Mutex, OnceLock};

use serde_json::Value;

use atlas::{
    app::App,
    config::{Config, S3Config},
};
// Schema names are generated here from a UUID, never from input.
use sqlx::{AssertSqlSafe, Connection};
use testcontainers::{
    GenericImage, ImageExt,
    core::{IntoContainerPort, WaitFor},
    runners::SyncRunner,
};

/// A running Atlas on a random local port, with its own schema and prefix.
pub struct TestApp {
    pub app: App,
    pub url: String,
    pub openrouter: OpenRouterStub,
    services: &'static Services,
    schema: String,
}

/// Where the data services are, from `ATLAS_*` or from containers started here.
struct Services {
    database_url: String,
    s3: S3Config,
    qdrant_url: String,
    qdrant_api_key: Option<String>,
    meili_url: String,
    meili_key: Option<String>,
}

impl TestApp {
    /// Boots Atlas against fresh, isolated names on the shared services.
    pub async fn spawn() -> Self {
        let services = services();
        let id = format!("t{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
        let schema = format!("atlas_{id}");
        let mut conn = sqlx::PgConnection::connect(&services.database_url).await.expect("postgres");
        sqlx::query(AssertSqlSafe(format!("CREATE SCHEMA {schema}"))).execute(&mut conn).await.expect("create schema");
        let sep = if services.database_url.contains('?') { '&' } else { '?' };
        let openrouter = OpenRouterStub::spawn().await;
        let config = Config {
            bind: "127.0.0.1:0".parse().unwrap(),
            database_url: format!("{}{sep}options=-c%20search_path%3D{schema}", services.database_url),
            s3: services.s3.clone(),
            qdrant_url: services.qdrant_url.clone(),
            qdrant_api_key: services.qdrant_api_key.clone(),
            meili_url: services.meili_url.clone(),
            meili_key: services.meili_key.clone(),
            prefix: schema.clone(),
            app_key: rand::random(),
            assets_dir: "assets".into(),
            openrouter_url: openrouter.url.clone(),
        };
        let app = App::start(config).await.expect("atlas boots");
        // `atlas serve` fetches the catalog on startup.
        atlas::catalog::refresh(&app).await.expect("catalog");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let router = atlas::web::router(app.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { app, url, openrouter, services, schema }
    }

    /// Creates a workspace through the console and returns its id.
    pub async fn create_workspace(&self, client: &reqwest::Client, name: &str, key: &str) -> String {
        let mut form = vec![("name", name), ("openrouter_key", key)];
        form.extend(POOL.iter().map(|id| ("models", *id)));
        let response = client.post(format!("{}/workspaces", self.url)).form(&form).send().await.unwrap();
        assert_eq!(location(&response), "/", "workspace {name} was not created");
        let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM workspaces WHERE name = $1")
            .bind(name)
            .fetch_one(&self.app.db)
            .await
            .unwrap();
        id.to_string()
    }

    /// Removes this test's schema, collection and indexes.
    pub async fn cleanup(self) {
        let mut conn = sqlx::PgConnection::connect(&self.services.database_url).await.unwrap();
        sqlx::query(AssertSqlSafe(format!("DROP SCHEMA {} CASCADE", self.schema))).execute(&mut conn).await.unwrap();
        self.app.passages.client().delete_collection(self.app.passages.collection()).await.unwrap();
        for uid in self.app.search.index_names() {
            self.app.search.client().delete_index(uid).await.unwrap();
        }
    }
}

fn services() -> &'static Services {
    static SERVICES: OnceLock<Services> = OnceLock::new();
    SERVICES.get_or_init(|| {
        dotenvy::from_filename(".env.dev").ok();
        match std::env::var("ATLAS_DATABASE_URL") {
            Ok(database_url) => Services {
                database_url,
                s3: S3Config {
                    endpoint: env("ATLAS_S3_ENDPOINT"),
                    region: std::env::var("ATLAS_S3_REGION").unwrap_or("us-east-1".into()),
                    bucket: std::env::var("ATLAS_S3_BUCKET").unwrap_or("atlas".into()),
                    access_key: env("ATLAS_S3_ACCESS_KEY"),
                    secret_key: env("ATLAS_S3_SECRET_KEY"),
                },
                qdrant_url: env("ATLAS_QDRANT_URL"),
                qdrant_api_key: std::env::var("ATLAS_QDRANT_API_KEY").ok(),
                meili_url: env("ATLAS_MEILI_URL"),
                meili_key: std::env::var("ATLAS_MEILI_KEY").ok(),
            },
            // The blocking runner owns its own runtime, so it starts on a plain thread.
            Err(_) => std::thread::spawn(start_containers).join().unwrap(),
        }
    })
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} must be set alongside ATLAS_DATABASE_URL"))
}

/// Starts the four data services; they live until the test process exits.
fn start_containers() -> Services {
    let postgres = GenericImage::new("postgres", "17.12")
        .with_wait_for(WaitFor::message_on_stderr("database system is ready to accept connections"))
        .with_exposed_port(5432.tcp())
        .with_env_var("POSTGRES_USER", "atlas")
        .with_env_var("POSTGRES_PASSWORD", "atlas")
        .start()
        .expect("postgres container");
    let identities = r#"{"identities":[{"name":"atlas","credentials":[{"accessKey":"atlas","secretKey":"atlas-secret"}],"actions":["Admin","Read","Write","List","Tagging"]}]}"#;
    let seaweed = GenericImage::new("chrislusf/seaweedfs", "4.57")
        .with_exposed_port(8333.tcp())
        .with_copy_to("/etc/atlas/s3.json", identities.as_bytes().to_vec())
        .with_cmd(["server", "-dir=/data", "-s3", "-s3.config=/etc/atlas/s3.json"])
        .start()
        .expect("seaweedfs container");
    let qdrant = GenericImage::new("qdrant/qdrant", "v1.20.3").with_exposed_port(6334.tcp()).start().expect("qdrant");
    let meili = GenericImage::new("getmeili/meilisearch", "v1.60.1")
        .with_exposed_port(7700.tcp())
        .with_env_var("MEILI_MASTER_KEY", "atlas-test-master-key")
        .start()
        .expect("meilisearch container");
    let url = |c: &testcontainers::Container<GenericImage>, port: u16| {
        format!("http://127.0.0.1:{}", c.get_host_port_ipv4(port).unwrap())
    };
    let services = Services {
        database_url: format!("postgres://atlas:atlas@127.0.0.1:{}/atlas", postgres.get_host_port_ipv4(5432).unwrap()),
        s3: S3Config {
            endpoint: url(&seaweed, 8333),
            region: "us-east-1".into(),
            bucket: "atlas".into(),
            access_key: "atlas".into(),
            secret_key: "atlas-secret".into(),
        },
        qdrant_url: url(&qdrant, 6334),
        qdrant_api_key: None,
        meili_url: url(&meili, 7700),
        meili_key: Some("atlas-test-master-key".into()),
    };
    // Containers stop when dropped; these must outlive every test.
    std::mem::forget((postgres, seaweed, qdrant, meili));
    services
}

/// An HTTP client that keeps cookies and does not follow redirects.
pub fn browser() -> reqwest::Client {
    reqwest::Client::builder().cookie_store(true).redirect(reqwest::redirect::Policy::none()).build().unwrap()
}

/// Where a redirect response points.
pub fn location(response: &reqwest::Response) -> &str {
    assert!(response.status().is_redirection(), "expected a redirect, got {}", response.status());
    response.headers()["location"].to_str().unwrap()
}

/// A key the OpenRouter stub accepts; any key starting with it is valid too.
pub const VALID_KEY: &str = "sk-or-v1-valid";

/// Onboards the user and returns a browser signed in as them.
pub async fn signed_in(t: &TestApp) -> reqwest::Client {
    let client = browser();
    let form = [("name", "ada"), ("password", "correct horse battery")];
    let response = client.post(format!("{}/onboarding", t.url)).form(&form).send().await.unwrap();
    assert_eq!(location(&response), "/");
    client
}

/// The pool `create_workspace` picks: one fixture model per tier.
pub const POOL: &[&str] = &["acme/small-tools", "acme/medium-vision", "acme/large-tools"];

/// OpenRouter stubbed at the HTTP boundary.
pub struct OpenRouterStub {
    pub url: String,
    models: Arc<Mutex<Vec<Value>>>,
}

impl OpenRouterStub {
    /// Adds a model to the catalog the stub serves.
    pub fn add_model(&self, model: Value) {
        self.models.lock().unwrap().push(model);
    }

    /// Removes a model from the catalog the stub serves.
    pub fn remove_model(&self, id: &str) {
        self.models.lock().unwrap().retain(|m| m["id"] != id);
    }

    /// Gives a model an expiry date.
    pub fn expire_model(&self, id: &str, date: &str) {
        for model in self.models.lock().unwrap().iter_mut().filter(|m| m["id"] == id) {
            model["expiration_date"] = date.into();
        }
    }

    async fn spawn() -> Self {
        use axum::{Json, Router, extract::State, http::HeaderMap, http::StatusCode, routing::get};
        async fn key(headers: HeaderMap) -> StatusCode {
            let bearer = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default();
            match bearer.strip_prefix("Bearer ") {
                Some(key) if key.starts_with(VALID_KEY) => StatusCode::OK,
                _ => StatusCode::UNAUTHORIZED,
            }
        }
        async fn list_models(State(models): State<Arc<Mutex<Vec<Value>>>>) -> Json<Value> {
            Json(serde_json::json!({ "data": *models.lock().unwrap() }))
        }
        let fixture: Value = serde_json::from_str(include_str!("../fixtures/openrouter-models.json")).unwrap();
        let models = Arc::new(Mutex::new(fixture["data"].as_array().unwrap().clone()));
        let router = Router::new()
            .route("/api/v1/key", get(key))
            .route("/api/v1/models", get(list_models))
            .with_state(models.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/v1", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { url, models }
    }
}
