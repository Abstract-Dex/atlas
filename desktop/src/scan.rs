//! A single replaceable, workspace-local folder search. Persist paths and
//! positions, never extracted text. Directory expansion and its cursor commit together.
use crate::{
    document::Unit,
    files::{self, Cancel, Source},
    local::Workspace,
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, NaiveDate, Utc};
use regex::{Regex, RegexBuilder};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

mod playbook;
pub use playbook::Book;

pub enum Start {
    New(String),
    Saved(Book, String),
    Resume,
}

const LIMIT: i64 = 20_000;
struct Filter {
    text: Option<Regex>,
    path: Option<Regex>,
    extension: String,
    from: Option<NaiveDate>,
    through: Option<NaiveDate>,
}

fn literal(value: &str) -> Result<Option<Regex>> {
    if value.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        RegexBuilder::new(&regex::escape(value))
            .case_insensitive(true)
            .build()?,
    ))
}

impl Filter {
    fn parse(draft: &str) -> Result<Self> {
        ensure!(draft.len() <= 1024, "Limit folder filters to 1,024 bytes");
        let (phrase, filters) = if let Some(value) = draft.strip_prefix("literal:") {
            (value, "")
        } else {
            draft.split_once('|').unwrap_or((draft, ""))
        };
        let mut fields = filters.split('|').map(str::trim);
        let text = literal(phrase.trim())?;
        let path = literal(fields.next().unwrap_or_default())?;
        let extension = fields.next().unwrap_or_default().to_ascii_lowercase();
        ensure!(
            matches!(extension.as_str(), "" | "pdf" | "txt" | "docx"),
            "Use pdf, txt or docx"
        );
        let mut date = || {
            fields
                .next()
                .filter(|v| !v.is_empty())
                .map(str::parse::<NaiveDate>)
                .transpose()
                .context("Use YYYY-MM-DD for dates")
        };
        let from = date()?;
        let through = date()?;
        ensure!(
            fields.next().is_none() && !matches!((from,through),(Some(a),Some(b)) if a>b),
            "Check the filter order and date range"
        );
        Ok(Self {
            text,
            path,
            extension,
            from,
            through,
        })
    }

    fn inspect(&self, root: &Path, path: &Path, cancel: &Cancel) -> Result<Outcome> {
        let metadata = files::metadata(root, path)?;
        if metadata.is_dir() {
            let children = files::raw_entries(root, path, 4096)
                .context("Cannot list directory (limit 4,096 entries)")?;
            return Ok(Outcome::Directory(children));
        }
        let unit = Unit::for_path(path);
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if !metadata.is_file() || (unit.is_none() && !ext.eq_ignore_ascii_case("pdf")) {
            return Ok(Outcome::Skip("Unsupported type"));
        }
        let date = DateTime::<Utc>::from(metadata.modified()?).date_naive();
        if (!self.extension.is_empty() && !ext.eq_ignore_ascii_case(&self.extension))
            || self
                .path
                .as_ref()
                .is_some_and(|p| !p.is_match(path.to_str().unwrap_or_default()))
            || self.from.is_some_and(|d| date < d)
            || self.through.is_some_and(|d| date > d)
        {
            return Ok(Outcome::Skip("Outside filter"));
        }
        let source = Source::select(root.to_owned(), &root.join(path), cancel)?;
        let position = match (&self.text, unit) {
            (None, _) => Some(1),
            (Some(text), Some(unit)) => unit
                .read(&source, cancel)?
                .iter()
                .position(|line| text.is_match(line))
                .map(|i| i + 1),
            (Some(text), None) => pdf_match(&source, text, cancel)?,
        };
        Ok(Outcome::Checked(source.version, position))
    }
}

fn pdf_match(source: &Source, text: &Regex, cancel: &Cancel) -> Result<Option<usize>> {
    let snapshot = tempfile::NamedTempFile::new()?;
    source.checked(snapshot.as_file(), cancel)?;
    let bytes = files::helper(
        Command::new("pdftotext").arg(snapshot.path()).arg("-"),
        cancel,
    )?;
    let pages = std::str::from_utf8(&bytes)?;
    let mut blank = pages.trim().is_empty();
    for (index, page) in pages.split_terminator('\u{c}').enumerate() {
        let mut block = String::new();
        for line in page.lines().chain(std::iter::once("")) {
            let line = line.trim();
            if line.is_empty() {
                if text.is_match(&block) {
                    return Ok(Some(index + 1));
                }
                block.clear();
            } else {
                if !block.is_empty() {
                    block.push(' ')
                }
                block.push_str(line);
            }
        }
        if text.is_match(page) {
            return Ok(Some(index + 1));
        }
        blank |= page.trim().is_empty();
    }
    ensure!(
        !blank,
        "PDF has pages without extracted text. Check for scans."
    );
    Ok(None)
}

enum Outcome {
    Directory(Vec<PathBuf>),
    Skip(&'static str),
    Checked([u8; 32], Option<usize>),
}

pub struct Report {
    pub proposal: Option<Book>,
    pub summary: String,
    pub pending: bool,
    pub options: Vec<(Source, u32, Option<usize>)>,
    pub gaps: Vec<String>,
}

pub struct Scan {
    db: Connection,
    workspace: Workspace,
    root: PathBuf,
    filter: Filter,
    query: String,
    id: String,
    version: Option<i64>,
}

impl Scan {
    pub fn open(workspace: Workspace, start: Start, cancel: &Cancel) -> Result<Self> {
        let root = workspace.folder.clone().context("Choose a folder first")?;
        workspace.authorize_read(&root)?;
        let mut db = Connection::open(&workspace.path)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS folder_search(id TEXT PRIMARY KEY,query TEXT NOT NULL);
          CREATE TABLE IF NOT EXISTS candidates(path TEXT PRIMARY KEY,state TEXT DEFAULT 'pending',reason TEXT,version BLOB,position INTEGER);
          CREATE INDEX IF NOT EXISTS candidate_state ON candidates(state);
          DROP TRIGGER IF EXISTS clear_search;
          CREATE TRIGGER IF NOT EXISTS clear_changed_search AFTER UPDATE OF folder ON policy
          WHEN old.folder IS NOT new.folder BEGIN
              DELETE FROM folder_search;
              DELETE FROM candidates;
          END;")?;
        playbook::setup(&db)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        workspace.authorize_read(&root)?;
        cancel.check()?;
        let (id, query): (String, String) = if let Start::New(query) | Start::Saved(_, query) =
            &start
        {
            let id = uuid::Uuid::new_v4().to_string();
            tx.execute_batch("DELETE FROM folder_search; DELETE FROM candidates; INSERT INTO candidates(path) VALUES('.');")?;
            tx.execute("INSERT INTO folder_search VALUES(?,?)", params![id, query])?;
            if let Start::Saved(book, _) = &start {
                book.bind(&workspace, &tx, &id)?;
            }
            (id, query.clone())
        } else {
            tx.query_row("SELECT id,query FROM folder_search", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()?
            .context("Start a folder search first")?
        };
        let mut filter = Filter::parse(&query)?;
        let version = Book::resume(&tx, &id, &mut filter)?;
        cancel.check()?;
        tx.commit()?;
        Ok(Self {
            db,
            workspace,
            root,
            filter,
            query,
            id,
            version,
        })
    }

    pub fn advance(&mut self, cancel: &Cancel) -> Result<Report> {
        let start = Instant::now();
        for _ in 0..32 {
            cancel.check()?;
            self.workspace.authorize_read(&self.root)?;
            let Some(path) = self
                .db
                .query_row(
                    "SELECT path FROM candidates WHERE state='pending' ORDER BY rowid LIMIT 1",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            else {
                break;
            };
            let outcome = self.filter.inspect(&self.root, Path::new(&path), cancel);
            cancel.check()?;
            let tx = self
                .db
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            self.workspace.authorize_read(&self.root)?;
            cancel.check()?;
            let claimed = tx.execute(
                "UPDATE candidates SET state='directory' WHERE path=? AND state='pending'
                 AND EXISTS(SELECT 1 FROM folder_search WHERE id=?)",
                params![path, self.id],
            )?;
            ensure!(claimed == 1, "Search replaced. Resume the latest search.");
            match outcome {
                Ok(Outcome::Directory(entries)) => {
                    let count: i64 =
                        tx.query_row("SELECT count(*) FROM candidates", [], |r| r.get(0))?;
                    if count + entries.len() as i64 > LIMIT {
                        tx.execute("UPDATE candidates SET state='failed',reason='Search limit reached' WHERE path=?",[path])?;
                    } else {
                        let mut add = tx.prepare("INSERT INTO candidates(path) VALUES(?)")?;
                        for child in entries {
                            cancel.check()?;
                            if let Some(name) = child.to_str() {
                                add.execute([name])?;
                            } else {
                                tx.execute("INSERT INTO candidates(path,state,reason) VALUES(?,'skipped','Non-UTF-8 filename')",[child.as_os_str().as_encoded_bytes()])?;
                            }
                        }
                    }
                }
                Ok(Outcome::Checked(version, position)) => {
                    tx.execute(
                        "UPDATE candidates SET state='checked',version=?,position=? WHERE path=?",
                        params![version, position.map(|n| n as i64), path],
                    )?;
                }
                Ok(Outcome::Skip(reason)) => {
                    tx.execute(
                        "UPDATE candidates SET state='skipped',reason=? WHERE path=?",
                        params![reason, path],
                    )?;
                }
                Err(error) => {
                    tx.execute(
                        "UPDATE candidates SET state='failed',reason=? WHERE path=?",
                        params![error.to_string(), path],
                    )?;
                }
            }
            cancel.check()?;
            tx.commit()?;
            if start.elapsed() >= Duration::from_millis(150) {
                break;
            }
        }
        self.report()
    }

    pub fn report(&self) -> Result<Report> {
        self.workspace.authorize_read(&self.root)?;
        let tx = self.db.unchecked_transaction()?;
        ensure!(
            tx.prepare("SELECT 1 FROM folder_search WHERE id=?")?
                .exists([&self.id])?,
            "Search replaced"
        );
        let (checked, skipped, failed, pending): (i64, i64, i64, i64) = tx.query_row(
            "SELECT sum(state='checked'),sum(state='skipped'),
                    sum(state='failed'),sum(state='pending') FROM candidates",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let mut options = Vec::new();
        let mut gaps = Vec::new();
        if pending == 0 {
            let mut statement = tx.prepare(
                "SELECT CASE WHEN typeof(path)='blob' THEN 'Path bytes ' || hex(path) ELSE path END,
                        reason,version,position FROM candidates
                 WHERE position IS NOT NULL OR reason IS NOT NULL ORDER BY path",
            )?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let name: String = row.get(0)?;
                if let Some(reason) = row.get::<_, Option<String>>(1)? {
                    gaps.push(format!("{name} · {reason}"));
                    continue;
                }
                let source = Source {
                    root: self.root.clone(),
                    relative: name.into(),
                    version: row.get(2)?,
                };
                let number: u32 = row.get(3)?;
                let (page, anchor) = if Unit::for_path(&source.relative).is_some() {
                    (1, self.filter.text.as_ref().map(|_| number as usize - 1))
                } else {
                    (number, None)
                };
                options.push((source, page, anchor));
            }
        }
        let coverage = if failed > 0 || pending > 0 {
            "Partial"
        } else {
            "Finished"
        };
        let proposal = if pending == 0 && self.version.is_none() {
            Some(Book::draft(&self.workspace, &tx, &self.id, &self.filter)?)
        } else {
            None
        };
        let prefix = self
            .version
            .map(|v| format!("Folder search v{v} · "))
            .unwrap_or_default();
        let summary = format!(
            "{prefix}{coverage} · {checked} checked · {skipped} skipped · {failed} failed · {pending} queued · {}",
            self.query
        );
        Ok(Report {
            proposal,
            summary,
            pending: pending > 0,
            options,
            gaps,
        })
    }
}

#[cfg(test)]
mod tests;
