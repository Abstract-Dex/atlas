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
