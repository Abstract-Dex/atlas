//! The OpenRouter HTTP client for everything that is not a model call.
//!
//! Model calls go only through the Decision Gateway (ADR 0002). This client
//! validates keys and, later, fetches the catalog.

use anyhow::Result;
use reqwest::StatusCode;

/// A client for OpenRouter's REST API.
#[derive(Clone)]
pub struct OpenRouter {
    http: reqwest::Client,
    base_url: String,
}

impl OpenRouter {
    /// `base_url` is `https://openrouter.ai/api/v1` unless tests stub it.
    pub fn new(base_url: &str) -> Self {
        Self { http: reqwest::Client::new(), base_url: base_url.trim_end_matches('/').to_string() }
    }

    /// Whether OpenRouter accepts `key`.
    pub async fn key_is_valid(&self, key: &str) -> Result<bool> {
        let response = self.http.get(format!("{}/key", self.base_url)).bearer_auth(key).send().await?;
        match response.status() {
            status if status.is_success() => Ok(true),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Ok(false),
            status => Err(anyhow::anyhow!("OpenRouter answered {status} when checking a key")),
        }
    }
}

/// One model as OpenRouter's `GET /models` lists it; only the fields Atlas uses.
#[derive(Debug, serde::Deserialize)]
pub struct ListedModel {
    pub id: String,
    pub name: String,
    pub context_length: Option<i64>,
    pub pricing: Pricing,
    #[serde(default)]
    pub architecture: Architecture,
    #[serde(default)]
    pub supported_parameters: Vec<String>,
    pub expiration_date: Option<String>,
}

/// Prices in USD per token, as decimal strings; routers list `-1`.
#[derive(Debug, serde::Deserialize)]
pub struct Pricing {
    pub prompt: String,
    pub completion: String,
}

/// What a model accepts as input.
#[derive(Debug, Default, serde::Deserialize)]
pub struct Architecture {
    #[serde(default)]
    pub input_modalities: Vec<String>,
}

impl OpenRouter {
    /// Every model OpenRouter offers. The endpoint is public, so no key is needed.
    pub async fn models(&self) -> Result<Vec<ListedModel>> {
        #[derive(serde::Deserialize)]
        struct Models {
            data: Vec<ListedModel>,
        }
        let response = self.http.get(format!("{}/models", self.base_url)).send().await?.error_for_status()?;
        Ok(response.json::<Models>().await?.data)
    }
}
