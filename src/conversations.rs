//! Conversations and their messages.
//!
//! A conversation belongs to a workspace and is private to the user who
//! started it, so every query filters by both. Each user message is followed
//! by an assistant reply; the reply's id identifies the turn, and the ledger
//! entries of the calls that wrote it point at that id.

use anyhow::Result;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// A conversation as the Chat tab lists it.
#[derive(Clone, Debug)]
pub struct Conversation {
    pub id: Uuid,
    pub title: String,
}

/// One message; an assistant message is a turn.
#[derive(Clone, Debug)]
pub struct Message {
    pub id: Uuid,
    pub role: String,
    pub content: String,
    pub status: String,
    pub error: Option<String>,
    /// Why the answer's citations were changed, if they were.
    pub warning: Option<String>,
}

/// A turn waiting to be answered: its id and the question it answers.
#[derive(Clone, Debug)]
pub struct Turn {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub question: String,
}

/// Who is asking: the conversation's workspace and user.
#[derive(Clone, Copy, Debug)]
pub struct Owner {
    pub workspace_id: Uuid,
    pub user_id: Uuid,
}

/// Starts a conversation titled after its first question.
pub async fn create(db: &PgPool, owner: Owner, question: &str) -> Result<Uuid> {
    let title: String = question.chars().take(80).collect();
    let id = sqlx::query_scalar!(
        "INSERT INTO conversations (workspace_id, user_id, title) VALUES ($1, $2, $3) RETURNING id",
        owner.workspace_id,
        owner.user_id,
        title
    )
    .fetch_one(db)
    .await?;
    Ok(id)
}

/// The owner's conversations in this workspace, newest first.
pub async fn list(db: &PgPool, owner: Owner) -> Result<Vec<Conversation>> {
    let rows = sqlx::query_as!(
        Conversation,
        "SELECT id, title FROM conversations WHERE workspace_id = $1 AND user_id = $2 ORDER BY created_at DESC",
        owner.workspace_id,
        owner.user_id
    )
    .fetch_all(db)
    .await?;
    Ok(rows)
}

/// One of the owner's conversations, if it is theirs and in this workspace.
pub async fn get(db: &PgPool, owner: Owner, id: Uuid) -> Result<Option<Conversation>> {
    let row = sqlx::query_as!(
        Conversation,
        "SELECT id, title FROM conversations WHERE id = $1 AND workspace_id = $2 AND user_id = $3",
        id,
        owner.workspace_id,
        owner.user_id
    )
    .fetch_optional(db)
    .await?;
    Ok(row)
}

/// The conversation's messages, oldest first.
pub async fn messages(db: &PgPool, conversation_id: Uuid) -> Result<Vec<Message>> {
    let rows = sqlx::query_as!(
        Message,
        "SELECT id, role, content, status, error, warning FROM messages WHERE conversation_id = $1 ORDER BY created_at",
        conversation_id
    )
    .fetch_all(db)
    .await?;
    Ok(rows)
}

/// Adds a question and its pending reply; returns the turn's id.
pub async fn ask(db: &PgPool, workspace_id: Uuid, conversation_id: Uuid, question: &str) -> Result<Uuid> {
    let mut tx = db.begin().await?;
    sqlx::query!(
        "INSERT INTO messages (conversation_id, workspace_id, role, content) VALUES ($1, $2, 'user', $3)",
        conversation_id,
        workspace_id,
        question
    )
    .execute(&mut *tx)
    .await?;
    let turn = sqlx::query_scalar!(
        "INSERT INTO messages (conversation_id, workspace_id, role, status) VALUES ($1, $2, 'assistant', 'pending') RETURNING id",
        conversation_id,
        workspace_id
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(turn)
}

/// Claims a pending turn for answering; `None` if it is not the owner's or someone else claimed it.
pub async fn claim(db: &PgPool, owner: Owner, turn_id: Uuid) -> Result<Option<Turn>> {
    let row = sqlx::query!(
        r#"UPDATE messages m SET status = 'running'
           FROM conversations c
           WHERE m.id = $1 AND m.status = 'pending' AND c.id = m.conversation_id
             AND c.workspace_id = $2 AND c.user_id = $3
           RETURNING m.workspace_id,
             (SELECT q.content FROM messages q WHERE q.conversation_id = m.conversation_id AND q.role = 'user'
              AND q.created_at < m.created_at ORDER BY q.created_at DESC LIMIT 1) AS "question!""#,
        turn_id,
        owner.workspace_id,
        owner.user_id
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| Turn { id: turn_id, workspace_id: r.workspace_id, question: r.question }))
}

/// One of the owner's turns, whatever its status.
pub async fn turn(db: &PgPool, owner: Owner, turn_id: Uuid) -> Result<Option<Message>> {
    let row = sqlx::query_as!(
        Message,
        "SELECT m.id, m.role, m.content, m.status, m.error, m.warning FROM messages m JOIN conversations c ON c.id = m.conversation_id
         WHERE m.id = $1 AND m.role = 'assistant' AND c.workspace_id = $2 AND c.user_id = $3",
        turn_id,
        owner.workspace_id,
        owner.user_id
    )
    .fetch_optional(db)
    .await?;
    Ok(row)
}

/// Stores a turn's finished answer and any warning about its citations.
pub async fn finish(conn: &mut PgConnection, turn_id: Uuid, answer: &str, warning: Option<&str>) -> Result<()> {
    sqlx::query!("UPDATE messages SET status = 'done', content = $2, warning = $3 WHERE id = $1", turn_id, answer, warning)
        .execute(conn)
        .await?;
    Ok(())
}

/// Marks a turn failed; no partial answer is kept.
pub async fn fail(db: &PgPool, turn_id: Uuid, error: &str) -> Result<()> {
    sqlx::query!("UPDATE messages SET status = 'failed', content = '', error = $2 WHERE id = $1", turn_id, error)
        .execute(db)
        .await?;
    Ok(())
}
