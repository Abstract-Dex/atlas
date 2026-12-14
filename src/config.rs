//! Where Atlas finds its services and secrets.
//!
//! The shipped setup needs no configuration: every service has a built-in
//! Compose default, and secrets come from the volume `atlas init` fills. Any
//! value can be overridden with an `ATLAS_*` environment variable, which is how
//! development and the integration tests point Atlas at running services.

use std::{net::SocketAddr, path::PathBuf, time::Duration};


use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD as B64};

/// Everything a process needs to reach its services.
#[derive(Clone, Debug)]
pub struct Config {
    pub bind: SocketAddr,
    pub database_url: String,
    pub s3: S3Config,
    pub qdrant_url: String,
    pub qdrant_api_key: Option<String>,
    pub meili_url: String,
    pub meili_key: Option<String>,
    /// Prefix for every collection and index Atlas creates (`atlas` unless overridden).
    pub prefix: String,
    /// Key that encrypts stored secrets such as OpenRouter keys.
    pub app_key: [u8; 32],
    pub assets_dir: PathBuf,
    /// OpenRouter's API base URL; tests point it at a stub.
    pub openrouter_url: String,
    /// Brave Search's API base URL, used only by workspaces with web access on; tests point it at a stub.
    pub brave_url: String,
    /// The Jev version the Decision Gateway asks, pinned so routing stays stable.
    pub jev_model: String,
    /// Where the local models are: docling's and the embedding model's (`.models`).
    pub models_dir: PathBuf,
    /// Wait before a failed job's second attempt; doubled for each later one.
    pub job_backoff: Duration,
}

/// Location and credentials of the S3 object store.
#[derive(Clone, Debug)]
pub struct S3Config {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub access_key: String,
    pub secret_key: String,
}

impl Config {
    /// Reads `ATLAS_*` variables, falling back to the secrets volume and Compose defaults.
    pub fn from_env() -> Result<Self> {
        let secrets = Secrets(PathBuf::from(var("ATLAS_SECRETS_DIR").unwrap_or("/secrets".into())));
        let database_url = match var("ATLAS_DATABASE_URL") {
            Some(url) => url,
            None => format!("postgres://atlas:{}@postgres:5432/atlas", secrets.read("postgres_password")?),
        };
        let app_key = match var("ATLAS_APP_KEY") {
            Some(key) => key,
            None => secrets.read("app_key")?,
        };
        Ok(Self {
            bind: var("ATLAS_BIND").unwrap_or("0.0.0.0:8080".into()).parse().context("ATLAS_BIND")?,
            database_url,
            s3: S3Config {
                endpoint: var("ATLAS_S3_ENDPOINT").unwrap_or("http://seaweedfs:8333".into()),
                region: var("ATLAS_S3_REGION").unwrap_or("us-east-1".into()),
                bucket: var("ATLAS_S3_BUCKET").unwrap_or("atlas".into()),
                access_key: var_or_secret("ATLAS_S3_ACCESS_KEY", &secrets, "s3_access_key")?,
                secret_key: var_or_secret("ATLAS_S3_SECRET_KEY", &secrets, "s3_secret_key")?,
            },
            qdrant_url: var("ATLAS_QDRANT_URL").unwrap_or("http://qdrant:6334".into()),
            qdrant_api_key: var("ATLAS_QDRANT_API_KEY"),
            meili_url: var("ATLAS_MEILI_URL").unwrap_or("http://meilisearch:7700".into()),
            meili_key: match var("ATLAS_MEILI_KEY") {
                Some(key) => Some(key),
                None => Some(secrets.read("meili_master_key")?),
            },
            prefix: var("ATLAS_PREFIX").unwrap_or("atlas".into()),
            app_key: decode_app_key(&app_key)?,
            assets_dir: var("ATLAS_ASSETS_DIR").unwrap_or("assets".into()).into(),
            openrouter_url: var("ATLAS_OPENROUTER_URL").unwrap_or("https://openrouter.ai/api/v1".into()),
            brave_url: var("ATLAS_BRAVE_URL").unwrap_or("https://api.search.brave.com/res/v1".into()),
            jev_model: var("ATLAS_JEV_MODEL").unwrap_or("typesafe/jev-1.14".into()),
            models_dir: var("ATLAS_MODELS_DIR").unwrap_or(".models".into()).into(),
            job_backoff: Duration::from_secs(var("ATLAS_JOB_BACKOFF_SECS").map_or(Ok(10), |s| s.parse()).context("ATLAS_JOB_BACKOFF_SECS")?),
        })
    }
}

/// Decodes the base64 app key and checks it is 32 bytes.
pub fn decode_app_key(encoded: &str) -> Result<[u8; 32]> {
    let bytes = B64.decode(encoded.trim()).context("app key is not base64")?;
    match bytes.try_into() {
        Ok(key) => Ok(key),
        Err(_) => bail!("app key must be 32 bytes"),
    }
}

struct Secrets(PathBuf);

impl Secrets {
    fn read(&self, name: &str) -> Result<String> {
        let path = self.0.join(name);
        let value = std::fs::read_to_string(&path)
            .with_context(|| format!("reading secret {} (did `atlas init` run?)", path.display()))?;
        Ok(value.trim().to_string())
    }
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn var_or_secret(name: &str, secrets: &Secrets, secret: &str) -> Result<String> {
    match var(name) {
        Some(value) => Ok(value),
        None => secrets.read(secret),
    }
}
