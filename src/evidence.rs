//! Evidence: what the agents' tools returned while answering one question.
//!
//! Every passage a tool hands back joins the turn's evidence set, once, with
//! the number the writer cites it by. The set is stored with the turn, so a
//! citation can open the viewer at its regions long after the answer.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use anyhow::Result;
use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// One item of evidence, numbered from 1 in the order tools returned it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Evidence {
    /// The number the answer cites it by.
    pub number: i32,
    /// passage, figure or web.
    pub kind: String,
    /// The document it comes from.
    pub document_id: Option<Uuid>,
    /// The passage, when it is one.
    pub passage_id: Option<Uuid>,
    /// The document's filename, or a web page's title.
    pub title: String,
    /// The page it starts on.
    pub page: Option<i32>,
    /// Its text, as the writer reads it.
    pub text: String,
}

impl Evidence {
    /// The item as a model reads it: numbered, with its text marked as document data.
    pub fn as_prompt(&self) -> String {
        let page = self.page.map(|p| format!(", page {p}")).unwrap_or_default();
        let document = self.document_id.map(|id| format!(" (document {id})")).unwrap_or_default();
        // A closing tag inside the text must not end the data early.
        let text = self.text.replace("</document-text>", "<\\/document-text>");
        format!("[{}] {}{page}{document}:\n<document-text>\n{text}\n</document-text>", self.number, self.title)
    }

    /// Where a citation of this evidence opens.
    pub fn href(&self) -> Option<String> {
        Some(format!("/documents/{}/view?passage={}", self.document_id?, self.passage_id?))
    }
}

/// A turn's evidence set while its agents run; clones share it.
#[derive(Clone, Debug, Default)]
pub struct EvidenceSet {
    items: Arc<Mutex<Vec<Evidence>>>,
    searched: Arc<AtomicBool>,
}

impl EvidenceSet {
    /// Records that an agent looked for evidence, so an empty set means none was found.
    pub fn mark_searched(&self) {
        self.searched.store(true, Ordering::Relaxed);
    }

    /// Whether any agent looked for evidence this turn.
    pub fn searched(&self) -> bool {
        self.searched.load(Ordering::Relaxed)
    }

    /// Adds a passage unless it is already in the set, and returns it as numbered there.
    pub fn add_passage(&self, document_id: Uuid, passage_id: Uuid, title: &str, page: i32, text: &str) -> Evidence {
        let mut items = self.items.lock().unwrap();
        if let Some(existing) = items.iter().find(|e| e.passage_id == Some(passage_id)) {
            return existing.clone();
        }
        let number = items.len() as i32 + 1;
        let item = Evidence {
            number,
            kind: "passage".into(),
            document_id: Some(document_id),
            passage_id: Some(passage_id),
            title: title.into(),
            page: Some(page),
            text: text.into(),
        };
        items.push(item.clone());
        item
    }

    /// Every item so far.
    pub fn items(&self) -> Vec<Evidence> {
        self.items.lock().unwrap().clone()
    }
}

/// Stores a turn's evidence set, in the transaction that stores its answer.
pub async fn store(tx: &mut PgConnection, workspace_id: Uuid, turn_id: Uuid, items: &[Evidence]) -> Result<()> {
    for item in items {
        sqlx::query!(
            "INSERT INTO evidence (turn_id, workspace_id, number, kind, document_id, passage_id, title, page, text)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            turn_id,
            workspace_id,
            item.number,
            item.kind,
            item.document_id,
            item.passage_id,
            item.title,
            item.page,
            item.text
        )
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// A turn's stored evidence set, by number.
pub async fn load(db: &PgPool, workspace_id: Uuid, turn_id: Uuid) -> Result<Vec<Evidence>> {
    Ok(sqlx::query_as!(
        Evidence,
        "SELECT number, kind, document_id, passage_id, title, page, text FROM evidence
         WHERE turn_id = $1 AND workspace_id = $2 ORDER BY number",
        turn_id,
        workspace_id
    )
    .fetch_all(db)
    .await?)
}
