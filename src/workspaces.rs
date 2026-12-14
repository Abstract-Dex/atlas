//! Workspaces: the boundary that owns documents, keys, pool, settings and usage.
//!
//! Every workspace belongs to the one user and holds its own OpenRouter key,
//! and optionally a Brave Search key for web access, both sealed with the app key. Every workspace-owned record carries its id, and
//! every query filters by it (ADR 0001).

use anyhow::Result;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::{crypto, routing::RoutingPolicy};

/// A workspace as the console lists it.
#[derive(Clone, Debug)]
pub struct Workspace {
    pub id: Uuid,
    pub name: String,
}

/// Creates a workspace with an already-validated OpenRouter key.
pub async fn create(conn: &mut PgConnection, app_key: &[u8; 32], user_id: Uuid, name: &str, openrouter_key: &str) -> Result<Workspace> {
    let workspace = sqlx::query_as!(
        Workspace,
        "INSERT INTO workspaces (user_id, name, openrouter_key) VALUES ($1, $2, $3) RETURNING id, name",
        user_id,
        name,
        crypto::seal(app_key, openrouter_key)
    )
    .fetch_one(conn)
    .await?;
    Ok(workspace)
}

/// The user's workspaces, newest first.
pub async fn list(db: &PgPool, user_id: Uuid) -> Result<Vec<Workspace>> {
    let workspaces = sqlx::query_as!(
        Workspace,
        "SELECT id, name FROM workspaces WHERE user_id = $1 ORDER BY created_at DESC, id",
        user_id
    )
    .fetch_all(db)
    .await?;
    Ok(workspaces)
}

/// The workspace's OpenRouter key, decrypted.
pub async fn openrouter_key(db: &PgPool, app_key: &[u8; 32], workspace_id: Uuid) -> Result<String> {
    let sealed = sqlx::query_scalar!("SELECT openrouter_key FROM workspaces WHERE id = $1", workspace_id)
        .fetch_one(db)
        .await?;
    crypto::open(app_key, &sealed)
}

/// Replaces the workspace's OpenRouter key with an already-validated one.
pub async fn set_openrouter_key(db: &PgPool, app_key: &[u8; 32], workspace_id: Uuid, key: &str) -> Result<()> {
    sqlx::query!("UPDATE workspaces SET openrouter_key = $2 WHERE id = $1", workspace_id, crypto::seal(app_key, key))
        .execute(db)
        .await?;
    Ok(())
}

/// The workspace's routing policy.
pub async fn routing_policy(db: &PgPool, workspace_id: Uuid) -> Result<RoutingPolicy> {
    let name = sqlx::query_scalar!("SELECT routing_policy FROM workspaces WHERE id = $1", workspace_id)
        .fetch_one(db)
        .await?;
    Ok(RoutingPolicy::parse(&name).unwrap_or(RoutingPolicy::Balanced))
}

/// Changes the workspace's routing policy.
pub async fn set_routing_policy(db: &PgPool, workspace_id: Uuid, policy: RoutingPolicy) -> Result<()> {
    sqlx::query!("UPDATE workspaces SET routing_policy = $2 WHERE id = $1", workspace_id, policy.as_str())
        .execute(db)
        .await?;
    Ok(())
}

/// A workspace's web access setting, as Settings shows it.
#[derive(Clone, Debug)]
pub struct WebAccess {
    pub enabled: bool,
    /// The last four characters of the stored Brave Search key, if there is one.
    pub key_hint: Option<String>,
}

/// The workspace's web access setting.
pub async fn web_access(db: &PgPool, app_key: &[u8; 32], workspace_id: Uuid) -> Result<WebAccess> {
    let row = sqlx::query!("SELECT web_access, brave_key FROM workspaces WHERE id = $1", workspace_id).fetch_one(db).await?;
    let key_hint = match row.brave_key {
        Some(sealed) => {
            let key = crypto::open(app_key, &sealed)?;
            Some(format!("…{}", &key[key.len().saturating_sub(4)..]))
        }
        None => None,
    };
    Ok(WebAccess { enabled: row.web_access, key_hint })
}

/// The workspace's Brave Search key, decrypted, when web access is on.
pub async fn brave_key(db: &PgPool, app_key: &[u8; 32], workspace_id: Uuid) -> Result<Option<String>> {
    let sealed = sqlx::query_scalar!("SELECT brave_key FROM workspaces WHERE id = $1 AND web_access", workspace_id)
        .fetch_optional(db)
        .await?
        .flatten();
    sealed.map(|sealed| crypto::open(app_key, &sealed)).transpose()
}

/// Turns web access on or off, replacing the Brave Search key when `key` is given.
pub async fn set_web_access(db: &PgPool, app_key: &[u8; 32], workspace_id: Uuid, enabled: bool, key: Option<&str>) -> Result<()> {
    let sealed = key.map(|key| crypto::seal(app_key, key));
    sqlx::query!(
        "UPDATE workspaces SET web_access = $2, brave_key = COALESCE($3, brave_key) WHERE id = $1",
        workspace_id,
        enabled,
        sealed
    )
    .execute(db)
    .await?;
    Ok(())
}
