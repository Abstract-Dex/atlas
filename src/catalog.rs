//! The catalog: every model OpenRouter offers, as last fetched.
//!
//! `atlas serve` refreshes it on startup and on "Refresh models", and caches
//! it in Postgres. Routers (`openrouter/auto`, any model priced at `-1`) and
//! Jev are left out, because they can never be part of a pool. A model that
//! disappears from OpenRouter is kept but marked unlisted, so pools that use
//! it can show it as unavailable.

use anyhow::Result;
use chrono::{NaiveDate, Utc};
use sqlx::PgPool;

use crate::{app::App, openrouter::ListedModel};

/// A catalog model with the facts routing and the picker need.
#[derive(Clone, Debug)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// USD per prompt token.
    pub prompt_price: f64,
    /// USD per completion token.
    pub completion_price: f64,
    pub context_length: i32,
    pub tools: bool,
    pub vision: bool,
    pub expiration_date: Option<NaiveDate>,
    /// Whether the latest refresh still found it.
    pub listed: bool,
}

impl Model {
    /// Usable today: still offered and not past its expiry date.
    pub fn available(&self) -> bool {
        self.listed && self.expiration_date.is_none_or(|date| date > Utc::now().date_naive())
    }

    /// The price used to sort models into tiers: prompt plus completion, per token.
    pub fn price(&self) -> f64 {
        self.prompt_price + self.completion_price
    }

    /// Price badge, per million tokens.
    pub fn price_label(&self) -> String {
        format!("${:.2} / ${:.2} per M", self.prompt_price * 1e6, self.completion_price * 1e6)
    }

    /// Context badge, in thousands of tokens.
    pub fn context_label(&self) -> String {
        match self.context_length {
            n if n >= 1_000_000 => format!("{}M", n / 1_000_000),
            n => format!("{}K", n / 1000),
        }
    }
}

/// Fetches the catalog from OpenRouter and caches it.
pub async fn refresh(app: &App) -> Result<usize> {
    let models: Vec<Model> = app.openrouter.models().await?.into_iter().filter_map(from_listing).collect();
    let mut tx = app.db.begin().await?;
    for m in &models {
        sqlx::query!(
            "INSERT INTO catalog_models
                 (id, name, prompt_price, completion_price, context_length, tools, vision, expiration_date, listed, fetched_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, true, now())
             ON CONFLICT (id) DO UPDATE SET
                 name = $2, prompt_price = $3, completion_price = $4, context_length = $5, tools = $6,
                 vision = $7, expiration_date = $8, listed = true, fetched_at = now()",
            m.id,
            m.name,
            m.prompt_price,
            m.completion_price,
            m.context_length,
            m.tools,
            m.vision,
            m.expiration_date
        )
        .execute(&mut *tx)
        .await?;
    }
    let ids: Vec<String> = models.iter().map(|m| m.id.clone()).collect();
    sqlx::query!("UPDATE catalog_models SET listed = false WHERE id <> ALL($1)", &ids).execute(&mut *tx).await?;
    tx.commit().await?;
    tracing::info!(models = models.len(), "catalog refreshed");
    Ok(models.len())
}

/// Every model the latest refresh found, by name.
pub async fn list(db: &PgPool) -> Result<Vec<Model>> {
    let models = sqlx::query_as!(Model, "SELECT id, name, prompt_price, completion_price, context_length, tools, vision, expiration_date, listed FROM catalog_models WHERE listed ORDER BY name")
        .fetch_all(db)
        .await?;
    Ok(models)
}

/// Converts an OpenRouter listing, leaving out routers and Jev.
fn from_listing(m: ListedModel) -> Option<Model> {
    let prompt_price: f64 = m.pricing.prompt.parse().ok()?;
    let completion_price: f64 = m.pricing.completion.parse().ok()?;
    if m.id == "openrouter/auto" || m.id.contains("typesafe/jev") || prompt_price < 0.0 || completion_price < 0.0 {
        return None;
    }
    Some(Model {
        tools: m.supported_parameters.iter().any(|p| p == "tools"),
        vision: m.architecture.input_modalities.iter().any(|i| i == "image"),
        expiration_date: m.expiration_date.and_then(|d| NaiveDate::parse_from_str(&d, "%Y-%m-%d").ok()),
        context_length: m.context_length.unwrap_or(0).clamp(0, i32::MAX as i64) as i32,
        id: m.id,
        name: m.name,
        prompt_price,
        completion_price,
        listed: true,
    })
}
