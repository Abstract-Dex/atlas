//! API keys: how other apps reach one workspace through the API.
//!
//! A key is `atlas-<id>-<secret>`. It is shown once when created; only an
//! argon2 hash of the secret is stored, so the id finds the row and the hash
//! checks the secret. A key belongs to one workspace, so API calls never name
//! one. A revoked key is refused at once.

use anyhow::Result;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use chrono::{DateTime, Utc};
use rand::RngCore;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{conversations::Owner, crypto};

const PREFIX: &str = "atlas-";

/// A key as Settings lists it, without its secret.
#[derive(Clone, Debug)]
pub struct ApiKey {
    pub id: Uuid,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub revoked_at: Option<DateTime<Utc>>,
}

impl ApiKey {
    /// The start of the key, enough to recognise it.
    pub fn hint(&self) -> String {
        format!("{PREFIX}{}…", &self.id.simple().to_string()[..8])
    }
}

/// Creates a key for the workspace and returns it with the full key, which is never stored.
pub async fn create(db: &PgPool, workspace_id: Uuid, name: &str) -> Result<(ApiKey, String)> {
    let id = Uuid::new_v4();
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let secret = B64.encode(bytes);
    let secret_hash = crypto::hash(secret.clone()).await?;
    let key = sqlx::query_as!(
        ApiKey,
        "INSERT INTO api_keys (id, workspace_id, name, secret_hash) VALUES ($1, $2, $3, $4)
         RETURNING id, name, created_at, revoked_at",
        id,
        workspace_id,
        name,
        secret_hash
    )
    .fetch_one(db)
    .await?;
    Ok((key, format!("{PREFIX}{}-{secret}", id.simple())))
}

/// The workspace's keys, newest first, revoked ones included.
pub async fn list(db: &PgPool, workspace_id: Uuid) -> Result<Vec<ApiKey>> {
    Ok(sqlx::query_as!(
        ApiKey,
        "SELECT id, name, created_at, revoked_at FROM api_keys WHERE workspace_id = $1 ORDER BY created_at DESC",
        workspace_id
    )
    .fetch_all(db)
    .await?)
}

/// Revokes one of the workspace's keys.
pub async fn revoke(db: &PgPool, workspace_id: Uuid, id: Uuid) -> Result<()> {
    sqlx::query!(
        "UPDATE api_keys SET revoked_at = now() WHERE id = $1 AND workspace_id = $2 AND revoked_at IS NULL",
        id,
        workspace_id
    )
    .execute(db)
    .await?;
    Ok(())
}

/// The workspace a live key belongs to, with its user; `None` for a wrong, unknown or revoked key.
pub async fn authenticate(db: &PgPool, key: &str) -> Result<Option<Owner>> {
    let Some((id, secret)) = key.strip_prefix(PREFIX).and_then(|rest| rest.split_once('-')) else {
        return Ok(None);
    };
    let Ok(id) = Uuid::parse_str(id) else {
        return Ok(None);
    };
    let Some(row) = sqlx::query!(
        "SELECT k.workspace_id, w.user_id, k.secret_hash FROM api_keys k JOIN workspaces w ON w.id = k.workspace_id
         WHERE k.id = $1 AND k.revoked_at IS NULL",
        id
    )
    .fetch_optional(db)
    .await?
    else {
        return Ok(None);
    };
    let owner = Owner { workspace_id: row.workspace_id, user_id: row.user_id };
    Ok(crypto::verify(secret.to_string(), row.secret_hash).await?.then_some(owner))
}
