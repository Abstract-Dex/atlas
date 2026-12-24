//! Only the reviewed file types and extraction permission are reusable.
//! Query values and versioned file references belong to individual runs.
use super::{Filter, LIMIT};
use crate::local::Workspace;
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Book {
    draft_id: Option<String>,
    workspace: String,
    revision: i64,
    root: PathBuf,
    version: i64,
    extension: String,
    extract: bool,
}

pub(super) fn setup(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS search_books(
        version INTEGER PRIMARY KEY,extension TEXT NOT NULL,extract INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS search_run(id TEXT PRIMARY KEY,version INTEGER NOT NULL);
        CREATE TRIGGER IF NOT EXISTS revoke_search_book AFTER UPDATE OF folder ON policy WHEN old.folder IS NOT new.folder BEGIN
            DELETE FROM search_books;
        END;
        CREATE TRIGGER IF NOT EXISTS clear_search_run AFTER DELETE ON folder_search BEGIN
            DELETE FROM search_run WHERE id=old.id;
        END;",
    )?;
    Ok(())
}

impl Book {
    fn current(ws: &Workspace, db: &Connection) -> Result<Option<Self>> {
        let root = ws.folder.clone().context("Choose a folder first")?;
        ws.authorize_read(&root)?;
        Ok(db
            .query_row(
                "SELECT version,extension,extract FROM search_books ORDER BY version DESC LIMIT 1",
                [],
                |r| {
                    Ok(Self {
                        draft_id: None,
                        workspace: ws.id.clone(),
                        revision: ws.revision,
                        root,
                        version: r.get(0)?,
                        extension: r.get(1)?,
                        extract: r.get(2)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn load(ws: &Workspace) -> Result<Self> {
        ws.check()?;
        let db = Connection::open(&ws.path)?;
        if !db.table_exists(None::<&str>, "search_books")? {
            anyhow::bail!("Save a search playbook first")
        }
        Self::current(ws, &db)?.context("Save a search playbook first")
    }

    pub(super) fn draft(
        ws: &Workspace,
        db: &Connection,
        id: &str,
        filter: &Filter,
    ) -> Result<Self> {
        let version = Self::current(ws, db)?.map_or(1, |b| b.version + 1);
        Ok(Self {
            draft_id: Some(id.to_owned()),
            workspace: ws.id.clone(),
            revision: ws.revision,
            root: ws.folder.clone().context("Choose a folder first")?,
            version,
            extension: filter.extension.clone(),
            extract: filter.text.is_some(),
        })
    }

    pub fn description(&self) -> String {
        let types = if self.extension.is_empty() {
            "PDF, TXT and DOCX"
        } else {
            &self.extension
        };
        let access = if self.extract {
            "hash and search text"
        } else {
            "hash only"
        };
        format!(
            "Folder search v{} · manual · list {} · {} for {} · up to {LIMIT} entries · show local matches and coverage gaps · no model, network or file writes",
            self.version,
            self.root.display(),
            access,
            types
        )
    }

    pub fn save(&self, ws: &Workspace) -> Result<()> {
        ensure!(
            ws.id == self.workspace && ws.revision == self.revision,
            "Review permissions again"
        );
        ws.authorize_read(&self.root)?;
        let mut db = Connection::open(&ws.path)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (id, query): (String, String) = tx
            .query_row(
                "SELECT id,query FROM folder_search
                WHERE NOT EXISTS(SELECT 1 FROM candidates WHERE state='pending')
                AND NOT EXISTS(SELECT 1 FROM search_run)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .context("Finish a search before saving")?;
        let current = Self::draft(ws, &tx, &id, &Filter::parse(&query)?)?;
        ensure!(
            *self == current,
            "Search changed. Review permissions again."
        );
        tx.execute(
            "INSERT INTO search_books VALUES(?,?,?)",
            params![self.version, self.extension, self.extract],
        )?;
        ws.check()?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn bind(&self, ws: &Workspace, db: &Connection, id: &str) -> Result<()> {
        ensure!(
            Self::current(ws, db)?.as_ref() == Some(self),
            "Review the latest playbook"
        );
        db.execute(
            "INSERT INTO search_run VALUES(?,?)",
            params![id, self.version],
        )?;
        Ok(())
    }

    pub(super) fn resume(db: &Connection, id: &str, filter: &mut Filter) -> Result<Option<i64>> {
        let version: Option<i64> = db
            .query_row("SELECT version FROM search_run WHERE id=?", [id], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(v) = version {
            let (ext, extract): (String, bool) = db.query_row(
                "SELECT extension,extract FROM search_books WHERE version=?",
                [v],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            ensure!(
                extract || filter.text.is_none(),
                "Text search permission required"
            );
            if !ext.is_empty() {
                ensure!(
                    filter.extension.is_empty() || filter.extension == ext,
                    "Playbook limits searches to {ext}"
                );
                filter.extension = ext;
            }
        }
        Ok(version)
    }
}
