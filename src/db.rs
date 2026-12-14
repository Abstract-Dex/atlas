//! The Postgres connection pool and schema migrations.
//!
//! Postgres holds every relational record (users, workspaces, catalog, jobs,
//! ledger, conversations). Migrations in `migrations/` run on every boot.

use anyhow::Result;
use sqlx::{PgPool, postgres::PgPoolOptions};

/// Connects to Postgres and brings the schema up to date.
pub async fn connect(url: &str) -> Result<PgPool> {
    let pool = PgPoolOptions::new().max_connections(16).connect(url).await?;
    sqlx::migrate!().run(&pool).await?;
    Ok(pool)
}
