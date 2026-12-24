use crate::{
    files::Cancel,
    gateway,
    local::Workspace,
    memory,
    quotes::{Snapshot, Terms, scan},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

#[cfg(test)]
mod tests;

pub fn setup(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS decision(
        id INTEGER PRIMARY KEY CHECK(id=1),source TEXT REFERENCES turns(task) ON DELETE CASCADE,
        revision INTEGER,baseline TEXT,current TEXT,checked INTEGER,paused INTEGER,ack TEXT);
        CREATE TABLE IF NOT EXISTS decision_log(
        id INTEGER REFERENCES decision(id) ON DELETE CASCADE,revision INTEGER,confirmed INTEGER,snapshot TEXT,
        PRIMARY KEY(id,revision));
        CREATE TRIGGER IF NOT EXISTS forget_decision AFTER UPDATE OF hidden ON turns
        WHEN new.hidden=1 BEGIN DELETE FROM decision WHERE source=new.task; END;")?;
    Ok(())
}

#[derive(Default, Clone)]
pub struct Card {
    pub source: String,
    pub revision: i64,
    pub baseline: Option<Snapshot>,
    pub current: Option<Snapshot>,
    pub pending: bool,
    pub paused: bool,
    pub notice: bool,
    pub error: Option<String>,
    pub checked: i64,
}

pub enum Command {
    Check,
    Preview(String),
    Confirm,
    Pause,
    Resume,
    Stop,
    Dismiss,
}

fn source(db: &Connection) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "WITH RECURSIVE excluded(id) AS (
                SELECT task FROM answers WHERE folder IS NOT NULL AND folder IS NOT (SELECT folder FROM policy)
                UNION SELECT dependent FROM provenance JOIN excluded ON source=excluded.id)
             SELECT task FROM turns JOIN memory_state ON turns.thread=memory_state.thread
             WHERE hidden=0 AND task NOT IN excluded AND task NOT IN(SELECT task FROM notes)
             ORDER BY seq DESC LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?)
}

fn version(db: &Connection) -> Result<Option<(String, i64)>> {
    Ok(db
        .query_row("SELECT source,revision FROM decision", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?)
}

fn event(current: &Snapshot, baseline: &Snapshot) -> String {
    current.changes(baseline).join("|")
}

pub fn run(
    ws: &Workspace,
    revision: i64,
    previous: &Card,
    command: Command,
    time: i64,
    cancel: &Cancel,
) -> Result<Card> {
    let mut db = gateway::open(ws)?;
    memory::verify(&db, revision)?;
    let enabled: bool = db.query_row(
        "SELECT NOT paused AND NOT private FROM memory_state",
        [],
        |r| r.get(0),
    )?;
    if !enabled {
        return Ok(Card::default());
    }
    let initial = version(&db)?;
    let mut card = Card::default();
    if let Some((id, v)) = &initial {
        let (encoded, checked, paused): (String, i64, bool) =
            db.query_row("SELECT baseline,checked,paused FROM decision", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        let baseline: Snapshot = serde_json::from_str(&encoded)?;
        if !matches!(command, Command::Stop) && ws.authorize_read(&baseline.root).is_err() {
            return Ok(Card {
                source: id.clone(),
                revision: *v,
                error: Some("Reconnect the confirmed quote folder".into()),
                ..Default::default()
            });
        }
        card.source = id.clone();
        card.revision = *v;
        card.baseline = Some(baseline);
        card.paused = paused;
        card.checked = checked;
    } else if let Some(id) = source(&db)? {
        card.source = id;
    } else {
        return Ok(card);
    }
    if !matches!(command, Command::Check) {
        ensure!(
            card.source == previous.source && card.revision == previous.revision,
            "Decision changed. Check again."
        );
    }
    if matches!(command, Command::Pause | Command::Stop) {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        memory::verify(&tx, revision)?;
        ensure!(
            initial.is_some() && version(&tx)? == initial,
            "Decision changed"
        );
        ws.check()?;
        if matches!(command, Command::Stop) {
            tx.execute("DELETE FROM decision", [])?;
            card = Card {
                source: source(&tx)?.unwrap_or_default(),
                ..Default::default()
            };
        } else {
            tx.execute("UPDATE decision SET paused=1", [])?;
            card.paused = true;
        }
        tx.commit()?;
        return Ok(card);
    }
    if card.paused && !matches!(command, Command::Resume) {
        return Ok(card);
    }
    let terms = match &command {
        Command::Preview(text) => Terms::parse(text)?,
        Command::Confirm => previous
            .current
            .as_ref()
            .context("Preview criteria first")?
            .terms
            .clone(),
        _ => match &card.baseline {
            Some(base) => base.terms.clone(),
            None => return Ok(card),
        },
    };
    let day = chrono::DateTime::from_timestamp(time, 0)
        .context("Invalid clock")?
        .date_naive();
    let current = match scan(ws, terms, day, cancel) {
        Ok(value) => value,
        Err(error) => {
            card.error = Some(format!("Verification incomplete · {error:#}"));
            return Ok(card);
        }
    };
    if let Some(base) = &card.baseline {
        for (id, old) in &base.offers {
            let new = &current.offers[id];
            if old.revision > new.revision || old.scope != new.scope {
                card.error = Some(format!("Verify {id} revision and scope"));
                return Ok(card);
            }
        }
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    memory::verify(&tx, revision)?;
    ensure!(version(&tx)? == initial, "Decision changed");
    if initial.is_some() {
        let encoded: String = tx.query_row("SELECT current FROM decision", [], |r| r.get(0))?;
        let verified: Snapshot = serde_json::from_str(&encoded)?;
        for (id, prior) in verified.offers {
            if current.offers[&id].revision < prior.revision {
                card.error = Some(format!("Latest verified revision missing for {id}"));
                return Ok(card);
            }
        }
    }
    let paused: bool = tx.query_row(
        "SELECT COALESCE((SELECT paused FROM decision),0)",
        [],
        |r| r.get(0),
    )?;
    ensure!(paused == card.paused, "Tracking changed");
    ws.authorize_read(&current.root)?;
    cancel.check()?;
    ensure!(
        scan(ws, current.terms.clone(), day, cancel)? == current,
        "Quotes changed. Check again."
    );
    let snapshot = serde_json::to_string(&current)?;
    match command {
        Command::Preview(_) => card.pending = true,
        Command::Confirm => {
            ensure!(
                previous.pending && previous.current.as_ref() == Some(&current),
                "Review the latest quotes first"
            );
            card.revision += 1;
            tx.execute("INSERT INTO decision VALUES(1,?1,?2,?3,?3,?4,0,'')
                ON CONFLICT(id) DO UPDATE SET revision=?2,baseline=?3,current=?3,checked=?4,paused=0,ack=''",
                params![card.source,card.revision,snapshot,time])?;
            tx.execute(
                "INSERT INTO decision_log VALUES(1,?,?,?)",
                params![card.revision, time, snapshot],
            )?;
            card.baseline = Some(current.clone());
            card.checked = time;
        }
        _ => {
            let base = card.baseline.as_ref().context("No confirmed decision")?;
            let key = event(&current, base);
            let mut ack;
            if matches!(command, Command::Dismiss) {
                ensure!(previous.current.as_ref() == Some(&current), "Event changed");
                ack = key.clone();
            } else {
                ack = tx.query_row("SELECT ack FROM decision", [], |r| r.get(0))?;
            }
            if key.is_empty() {
                ack.clear();
            }
            card.notice = !key.is_empty() && key != ack;
            card.paused = false;
            card.checked = time;
            tx.execute(
                "UPDATE decision SET current=?,checked=?,paused=0,ack=?",
                params![snapshot, time, ack],
            )?;
        }
    }
    card.current = Some(current);
    ws.check()?;
    cancel.check()?;
    tx.commit()?;
    Ok(card)
}
