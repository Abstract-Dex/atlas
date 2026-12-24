//! Extractive, offline maintenance. Each segment covers one immutable turn.
//! SQLite serializes eligibility, source validation and coverage in a short transaction.
use crate::{gateway, local::Workspace};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const WEEK: i64 = 168 * 3600;
#[cfg(test)]
mod tests;
const RECENT: i64 = 12_000;

#[derive(Default, Clone)]
pub struct View {
    pub thread: String,
    pub paused: bool,
    pub private: bool,
    pub revision: i64,
    pub context: String,
    pub sources: Vec<String>,
    pub items: Vec<Item>,
    pub history: Vec<(String, String)>,
}

#[derive(Clone)]
pub struct Item {
    pub id: String,
    pub label: String,
    pub pinned: bool,
    pub note: bool,
}

pub enum Edit {
    Load,
    Retained,
    New(bool),
    Pause,
    Remember(String),
    Pin(String),
    Correct(String, String),
    Forget(String),
    Clear,
    Source(String),
    Delete(String),
}

impl View {
    pub fn recall(&self, question: &str) -> (String, Vec<String>) {
        let mut context = self.context.clone();
        let mut sources = self.sources.clone();
        let query = question.to_lowercase();
        let broad = query.contains("discuss") || query.contains("remember");
        let mut matches = 0;
        for item in &self.items {
            if item.note || item.label.is_empty() || sources.contains(&item.id) {
                continue;
            }
            let label = item.label.to_lowercase();
            if broad
                || query
                    .split_whitespace()
                    .any(|word| word.len() > 4 && label.contains(word))
            {
                let excerpt: String = item.label.chars().take(560).collect();
                context.push_str(&format!("Earlier discussion: {excerpt}\n"));
                sources.push(item.id.clone());
                matches += 1;
                if matches == 3 {
                    break;
                }
            }
        }
        (context, sources)
    }
}

fn suppress(db: &Connection, id: &str) -> Result<()> {
    db.execute(
        "WITH RECURSIVE affected(id) AS (VALUES(?1) UNION
        SELECT dependent FROM provenance JOIN affected ON source=affected.id)
        UPDATE turns SET hidden=1 WHERE task IN affected",
        [id],
    )?;
    db.execute(
        "DELETE FROM segments WHERE task IN (SELECT task FROM turns WHERE hidden=1)",
        [],
    )?;
    Ok(())
}

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch("PRAGMA foreign_keys=ON;
    CREATE TABLE IF NOT EXISTS memory_state(id INTEGER PRIMARY KEY CHECK(id=1), thread TEXT,private INTEGER,paused INTEGER,revision INTEGER,sweep INTEGER);
    INSERT OR IGNORE INTO memory_state VALUES(1,'initial',0,0,0,0);
    CREATE TABLE IF NOT EXISTS turns(seq INTEGER PRIMARY KEY,task TEXT UNIQUE,thread TEXT,created INTEGER,hidden INTEGER,revision INTEGER,covered INTEGER DEFAULT 0);
    CREATE INDEX IF NOT EXISTS recent ON turns(thread,hidden,seq DESC);
    CREATE INDEX IF NOT EXISTS overdue ON turns(hidden,covered,created);
    CREATE TABLE IF NOT EXISTS segments(task TEXT PRIMARY KEY REFERENCES turns(task) ON DELETE CASCADE,revision INTEGER,extract TEXT,created INTEGER);
    CREATE TABLE IF NOT EXISTS notes(task TEXT PRIMARY KEY REFERENCES turns(task) ON DELETE CASCADE,content TEXT,pinned INTEGER);
    CREATE TABLE IF NOT EXISTS provenance(
        source TEXT REFERENCES turns(task) ON DELETE CASCADE,
        dependent TEXT REFERENCES turns(task) ON DELETE CASCADE,PRIMARY KEY(source,dependent));
    CREATE TRIGGER IF NOT EXISTS capture AFTER INSERT ON answers BEGIN
        INSERT INTO turns(task,thread,created,hidden,revision)
        SELECT new.task,thread,new.created,paused OR private,1 FROM memory_state;
    END;
    INSERT OR IGNORE INTO turns(task,thread,created,hidden,revision)
        SELECT task,'initial',created,1,1 FROM answers WHERE NOT EXISTS(SELECT 1 FROM turns);")?;
    Ok(())
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn summarize(db: &Connection, thread: &str, time: i64) -> Result<()> {
    // Keep the most recent complete turns until their combined byte bound is reached.
    // One additional batch of aged turns catches up across inactive threads.
    let due: bool = db.query_row("SELECT sweep<=? FROM memory_state", [time - 86400], |r| {
        r.get(0)
    })?;
    let mut select = db.prepare(
        "WITH window AS (
            SELECT t.task, SUM(length(CAST(question AS BLOB))+length(CAST(answer AS BLOB))+64)
            OVER (ORDER BY seq DESC) AS size
        FROM turns t JOIN answers USING(task) WHERE hidden=0 AND covered=0 AND thread=?1
    ) SELECT t.task,t.revision,a.question,a.answer
        FROM turns t JOIN answers a USING(task)
        WHERE t.hidden=0 AND t.covered=0 AND (t.task IN (SELECT task FROM window WHERE size>?2)
            OR (?3 AND t.created<=?4)) ORDER BY seq LIMIT 64",
    )?;
    let mut rows = select.query(params![thread, RECENT, due, time - WEEK])?;
    let mut count = 0;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let revision: i64 = row.get(1)?;
        let extract = |v: String| v.chars().take(280).collect::<String>();
        let summary = format!(
            "You: {}\nAtlas: {}",
            extract(row.get(2)?),
            extract(row.get(3)?)
        );
        db.execute(
            "INSERT INTO segments VALUES(?,?,?,?)",
            params![id, revision, summary, time],
        )?;
        db.execute("UPDATE turns SET covered=1 WHERE task=?", [id])?;
        count += 1;
    }
    if due && count > 0 && count < 64 {
        db.execute("UPDATE memory_state SET sweep=?", [time])?;
    }
    Ok(())
}

pub fn verify(db: &Connection, revision: i64) -> Result<()> {
    let current: i64 = db.query_row("SELECT revision FROM memory_state", [], |r| r.get(0))?;
    ensure!(
        current == revision,
        "Memory changed. Review the request again."
    );
    Ok(())
}

pub(crate) fn permitted(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TEMP VIEW permitted AS
        WITH RECURSIVE excluded(id) AS (
            SELECT task FROM answers WHERE folder IS NOT NULL AND folder IS NOT (SELECT folder FROM policy)
            UNION SELECT dependent FROM provenance JOIN excluded ON source=excluded.id)
        SELECT * FROM answers WHERE task NOT IN excluded;")?;
    Ok(())
}

pub fn apply(ws: &Workspace, edit: Edit, time: i64) -> Result<View> {
    let mut db = gateway::open(ws)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let (mut thread, mut private, mut paused, mut revision): (String, bool, bool, i64) = tx
        .query_row(
            "SELECT thread,private,paused,revision FROM memory_state",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
    let mut source = None;
    let retained = matches!(edit, Edit::Retained);
    let changed = !matches!(edit, Edit::Load | Edit::Source(_) | Edit::Retained);
    match edit {
        Edit::Load | Edit::Retained => {}
        Edit::New(mode) => {
            private = mode;
            thread = Uuid::new_v4().to_string();
        }
        Edit::Pause => paused = !paused,
        Edit::Source(id) => source = Some(id),
        Edit::Clear => {
            tx.execute_batch(
                "DELETE FROM notes; DELETE FROM segments; UPDATE turns SET hidden=1;",
            )?;
        }
        Edit::Forget(id) => {
            tx.execute("DELETE FROM notes WHERE task=?", [&id])?;
            suppress(&tx, &id)?;
        }
        Edit::Delete(id) => {
            suppress(&tx, &id)?;
            tx.execute("DELETE FROM answers WHERE task=?", [&id])?;
            tx.execute("DELETE FROM turns WHERE task=?", [&id])?;
        }
        Edit::Pin(id) => {
            tx.execute("UPDATE notes SET pinned=NOT pinned WHERE task=?", [id])?;
        }
        Edit::Correct(id, text) => {
            check_note(&text, paused, private)?;
            suppress(&tx, &id)?;
            ensure!(
                tx.execute("UPDATE notes SET content=? WHERE task=?", params![text, id])? == 1,
                "Note missing"
            );
            tx.execute(
                "UPDATE turns SET hidden=1,revision=revision+1 WHERE task=?",
                [id],
            )?;
        }
        Edit::Remember(text) => {
            check_note(&text, paused, private)?;
            let task = Uuid::new_v4().to_string();
            tx.execute("INSERT INTO answers(task,created,question,answer,trace) VALUES(?,?,?,'Saved as a note','Memory')",params![task,time,text])?;
            tx.execute("UPDATE turns SET covered=1 WHERE task=?", [&task])?;
            tx.execute("INSERT INTO notes VALUES(?,?,0)", params![task, text])?;
        }
    }
    if changed {
        revision += 1;
        tx.execute(
            "UPDATE memory_state SET thread=?,private=?,paused=?,revision=?",
            params![thread, private, paused, revision],
        )?;
    }
    let mut view = View {
        thread,
        private,
        paused,
        revision,
        ..Default::default()
    };
    permitted(&tx)?;
    if !paused && !private {
        summarize(&tx, &view.thread, time)?;
        let mut statement=tx.prepare("
            SELECT t.task,COALESCE(n.content,s.extract,CASE WHEN t.created<=?1
                THEN 'You: '||substr(question,1,280)||char(10)||'Atlas: '||substr(answer,1,280)
                ELSE 'You: '||question||char(10)||'Atlas: '||answer END),
                COALESCE(pinned,0),n.task IS NOT NULL,t.thread,t.covered,t.created
            FROM turns t JOIN permitted a USING(task) LEFT JOIN notes n USING(task) LEFT JOIN segments s USING(task)
            WHERE
              (n.task IS NOT NULL OR (hidden=0 AND (s.task IS NOT NULL OR covered=0)))
            ORDER BY COALESCE(pinned,0) DESC,seq DESC LIMIT 100")?;
        let mut rows = statement.query([time - WEEK])?;
        let mut notes = 0;
        let mut recent = Vec::new();
        let mut size = 0;
        while let Some(row) = rows.next()? {
            let item = Item {
                id: row.get(0)?,
                label: row.get(1)?,
                pinned: row.get(2)?,
                note: row.get(3)?,
            };
            let same = row.get::<_, String>(4)? == view.thread;
            let covered: bool = row.get(5)?;
            if item.note && notes < 5 {
                view.sources.push(item.id.clone());
                view.context
                    .push_str(&format!("Workspace note: {}\n", item.label));
                notes += 1;
            } else if !item.note
                && same
                && !covered
                && row.get::<_, i64>(6)? > time - WEEK
                && size + item.label.len() < RECENT as usize
            {
                view.sources.push(item.id.clone());
                size += item.label.len() + 1;
                recent.push(item.label.clone());
            }
            view.items.push(item);
        }
        for turn in recent.iter().rev() {
            view.context.push_str(turn);
            view.context.push('\n');
        }
    }
    if retained {
        // Return handles only. The owner explicitly chooses an original to display.
        let mut stmt = tx.prepare(
            "SELECT task FROM turns JOIN permitted USING(task)
            WHERE hidden=1 AND task NOT IN (SELECT task FROM notes) ORDER BY seq DESC",
        )?;
        view.items = stmt
            .query_map([], |r| {
                Ok(Item {
                    id: r.get(0)?,
                    label: String::new(),
                    note: false,
                    pinned: false,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
    }
    if let Some(id) = source {
        let original = tx
            .query_row(
                "SELECT question,answer FROM permitted WHERE task=?",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
            .context("Source missing")?;
        view.history = vec![
            ("You".into(), original.0),
            ("Original answer".into(), original.1),
        ];
    } else {
        let mut statement=tx.prepare("SELECT question,answer,trace FROM turns JOIN permitted USING(task) WHERE thread=? ORDER BY seq DESC LIMIT 50")?;
        let rows = statement
            .query_map([&view.thread], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (question, answer, trace) in rows.into_iter().rev() {
            view.history.push(("You".into(), question));
            view.history.push((trace, answer));
        }
    }
    ws.check()?;
    tx.commit()?;
    Ok(view)
}

fn check_note(value: &str, paused: bool, private: bool) -> Result<()> {
    ensure!(!paused && !private, "Memory unavailable in this chat");
    ensure!(
        !value.trim().is_empty() && value.len() <= 500,
        "Use 1–500 bytes for a note"
    );
    ensure!(
        !value.contains("sk-") && !value.to_ascii_lowercase().contains("password"),
        "Keep credentials out of notes"
    );
    Ok(())
}
