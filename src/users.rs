//! The install's one user: onboarding, passwords and sessions.
//!
//! There is exactly one user and no roles (ADR 0001); the database refuses a
//! second one. Passwords are hashed with argon2. A session is a random token
//! in a cookie, stored only as its SHA-256 hash.

use anyhow::{Result, anyhow};
use argon2::{
    Argon2, PasswordHash, PasswordHasher, PasswordVerifier,
    password_hash::SaltString,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use rand::RngCore;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

/// The person who signs in to Atlas.
#[derive(Clone, Debug)]
pub struct User {
    pub id: Uuid,
    pub name: String,
}

/// Whether onboarding has created the user yet.
pub async fn exists(db: &PgPool) -> Result<bool> {
    Ok(sqlx::query_scalar!(r#"SELECT EXISTS (SELECT 1 FROM users) AS "exists!""#).fetch_one(db).await?)
}

/// Creates the user, or returns `None` if one already exists.
pub async fn create(db: &PgPool, name: &str, password: &str) -> Result<Option<User>> {
    let hash = hash(password.to_string()).await?;
    let user = sqlx::query_as!(
        User,
        "INSERT INTO users (name, password_hash) VALUES ($1, $2) ON CONFLICT DO NOTHING RETURNING id, name",
        name,
        hash
    )
    .fetch_optional(db)
    .await?;
    Ok(user)
}

/// Returns the user if the name and password match.
pub async fn verify(db: &PgPool, name: &str, password: &str) -> Result<Option<User>> {
    let Some(row) = sqlx::query!("SELECT id, name, password_hash FROM users WHERE name = $1", name)
        .fetch_optional(db)
        .await?
    else {
        return Ok(None);
    };
    let password = password.to_string();
    let matches = tokio::task::spawn_blocking(move || {
        let parsed = PasswordHash::new(&row.password_hash).map_err(|e| anyhow!("stored hash: {e}"))?;
        anyhow::Ok(Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
    })
    .await??;
    Ok(matches.then_some(User { id: row.id, name: row.name }))
}

/// Starts a session and returns its token, which only the cookie holds.
pub async fn start_session(db: &PgPool, user: &User) -> Result<String> {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let token = B64.encode(bytes);
    sqlx::query!("INSERT INTO sessions (token_hash, user_id) VALUES ($1, $2)", token_hash(&token), user.id)
        .execute(db)
        .await?;
    Ok(token)
}

/// A live session: who is signed in and which workspace they are looking at.
#[derive(Clone, Debug)]
pub struct Session {
    pub user: User,
    pub workspace_id: Option<Uuid>,
}

/// The session a token belongs to, if it is still live.
pub async fn session(db: &PgPool, token: &str) -> Result<Option<Session>> {
    let row = sqlx::query!(
        "SELECT u.id, u.name, s.workspace_id FROM sessions s JOIN users u ON u.id = s.user_id
         WHERE s.token_hash = $1 AND s.created_at > now() - interval '30 days'",
        token_hash(token)
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| Session { user: User { id: r.id, name: r.name }, workspace_id: r.workspace_id }))
}

/// Points the session at another workspace.
pub async fn set_session_workspace(db: &PgPool, token: &str, workspace_id: Uuid) -> Result<()> {
    sqlx::query!("UPDATE sessions SET workspace_id = $2 WHERE token_hash = $1", token_hash(token), workspace_id)
        .execute(db)
        .await?;
    Ok(())
}

/// Ends a session.
pub async fn end_session(db: &PgPool, token: &str) -> Result<()> {
    sqlx::query!("DELETE FROM sessions WHERE token_hash = $1", token_hash(token)).execute(db).await?;
    Ok(())
}

async fn hash(password: String) -> Result<String> {
    tokio::task::spawn_blocking(move || {
        let mut bytes = [0u8; 16];
        rand::rng().fill_bytes(&mut bytes);
        let salt = SaltString::encode_b64(&bytes).map_err(|e| anyhow!("salt: {e}"))?;
        let hash = Argon2::default().hash_password(password.as_bytes(), &salt).map_err(|e| anyhow!("hashing: {e}"))?;
        Ok(hash.to_string())
    })
    .await?
}

fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}
