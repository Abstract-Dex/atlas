//! Conversations and their messages.
//!
//! A conversation belongs to a workspace and is private to the user who
//! started it, so every query filters by both. Each user message is followed
//! by an assistant reply; the reply's id identifies the turn, and the ledger
//! entries of the calls that wrote it point at that id. A conversation may
//! have a Scope, the documents it is limited to, fixed when it is created.
//! It also keeps a summary of its oldest answered messages for the Harness's memory.

use anyhow::Result;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// A conversation as the Chat tab lists it.
#[derive(Clone, Debug)]
pub struct Conversation {
    pub id: Uuid,
    pub title: String,
    /// The documents it is limited to; `None` for the whole workspace.
    pub scope: Option<Vec<Uuid>>,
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

/// A turn waiting to be answered: its id, its conversation and the question it answers.
#[derive(Clone, Debug)]
pub struct Turn {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub conversation_id: Uuid,
    pub question: String,
    /// The conversation's Scope; `None` for the whole workspace.
    pub scope: Option<Vec<Uuid>>,
    /// The pool model the override pinned every call of the turn to, if it did.
    pub pinned: Option<String>,
}

/// One answered message, as later turns read it.
#[derive(Clone, Debug)]
pub struct Said {
    /// user or assistant.
    pub role: String,
    pub content: String,
}

/// A conversation's summary of its oldest answered messages.
#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub text: String,
    /// How many answered messages, from the first, it covers.
    pub covers: usize,
}

/// Who is asking: the conversation's workspace and user.
#[derive(Clone, Copy, Debug)]
pub struct Owner {
    pub workspace_id: Uuid,
    pub user_id: Uuid,
}

/// Starts a conversation with its title (cut to 80 characters) and Scope, if it has one.
pub async fn create(db: &PgPool, owner: Owner, title: &str, scope: Option<&[Uuid]>) -> Result<Uuid> {
    let title: String = title.chars().take(80).collect();
    let id = sqlx::query_scalar!(
        "INSERT INTO conversations (workspace_id, user_id, title, scope) VALUES ($1, $2, $3, $4) RETURNING id",
        owner.workspace_id,
        owner.user_id,
        title,
        scope
    )
    .fetch_one(db)
    .await?;
    Ok(id)
}

/// The owner's conversations in this workspace, newest first.
pub async fn list(db: &PgPool, owner: Owner) -> Result<Vec<Conversation>> {
    let rows = sqlx::query_as!(
        Conversation,
        "SELECT id, title, scope FROM conversations WHERE workspace_id = $1 AND user_id = $2 ORDER BY created_at DESC",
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
        "SELECT id, title, scope FROM conversations WHERE id = $1 AND workspace_id = $2 AND user_id = $3",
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

/// Adds a question and its pending reply, pinned to a pool model if `pinned` names one; returns the turn's id.
pub async fn ask(db: &PgPool, workspace_id: Uuid, conversation_id: Uuid, question: &str, pinned: Option<&str>) -> Result<Uuid> {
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
        "INSERT INTO messages (conversation_id, workspace_id, role, status, pinned_model) VALUES ($1, $2, 'assistant', 'pending', $3) RETURNING id",
        conversation_id,
        workspace_id,
        pinned
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(turn)
}

/// Records an exchange that happened elsewhere, such as the earlier messages an API request carries,
/// as an answered question so later turns remember it.
pub async fn record(db: &PgPool, workspace_id: Uuid, conversation_id: Uuid, question: &str, answer: &str) -> Result<()> {
    // One statement per message, so each gets its own, later, timestamp.
    let mut tx = db.begin().await?;
    for (role, content) in [("user", question), ("assistant", answer)] {
        sqlx::query!(
            "INSERT INTO messages (conversation_id, workspace_id, role, content) VALUES ($1, $2, $3, $4)",
            conversation_id,
            workspace_id,
            role,
            content
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Claims a pending turn for answering; `None` if it is not the owner's or someone else claimed it.
pub async fn claim(db: &PgPool, owner: Owner, turn_id: Uuid) -> Result<Option<Turn>> {
    let row = sqlx::query!(
        r#"UPDATE messages m SET status = 'running'
           FROM conversations c
           WHERE m.id = $1 AND m.status = 'pending' AND c.id = m.conversation_id
             AND c.workspace_id = $2 AND c.user_id = $3
           RETURNING m.workspace_id, m.conversation_id, c.scope, m.pinned_model,
             (SELECT q.content FROM messages q WHERE q.conversation_id = m.conversation_id AND q.role = 'user'
              AND q.created_at < m.created_at ORDER BY q.created_at DESC LIMIT 1) AS "question!""#,
        turn_id,
        owner.workspace_id,
        owner.user_id
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| Turn {
        id: turn_id,
        workspace_id: r.workspace_id,
        conversation_id: r.conversation_id,
        question: r.question,
        scope: r.scope,
        pinned: r.pinned_model,
    }))
}

/// The answered messages before `turn`, oldest first: each question with its reply, skipping failed turns.
pub async fn history(db: &PgPool, turn: &Turn) -> Result<Vec<Said>> {
    let rows = sqlx::query!(
        "SELECT id, role, content, status FROM messages
         WHERE conversation_id = $1 AND created_at < (SELECT created_at FROM messages WHERE id = $2)
         ORDER BY created_at",
        turn.conversation_id,
        turn.id
    )
    .fetch_all(db)
    .await?;
    let mut said = Vec::new();
    // Messages come in pairs: a question, then its reply. The last row is this turn's question.
    for [question, reply] in rows.as_chunks::<2>().0 {
        if question.role == "user" && reply.role == "assistant" && reply.status == "done" {
            said.push(Said { role: "user".into(), content: question.content.clone() });
            said.push(Said { role: "assistant".into(), content: reply.content.clone() });
        }
    }
    Ok(said)
}

/// The conversation's summary of its oldest answered messages.
pub async fn summary(db: &PgPool, conversation_id: Uuid) -> Result<Summary> {
    let row = sqlx::query!("SELECT summary, summarized FROM conversations WHERE id = $1", conversation_id).fetch_one(db).await?;
    Ok(Summary { text: row.summary, covers: row.summarized as usize })
}

/// Replaces the conversation's summary.
pub async fn summarize(db: &PgPool, conversation_id: Uuid, summary: &Summary) -> Result<()> {
    sqlx::query!(
        "UPDATE conversations SET summary = $2, summarized = $3 WHERE id = $1",
        conversation_id,
        summary.text,
        summary.covers as i32
    )
    .execute(db)
    .await?;
    Ok(())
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
