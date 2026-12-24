use super::*;
use crate::archive::Transcript;
use crate::local::Installation;
use zeroize::Zeroizing;

const START: i64 = 1_770_000_000;
#[test]
fn revoked_folder_blocks_derived_transcripts() -> Result<()> {
    let (_dir, ws) = fixture()?;
    let db = gateway::open(&ws)?;
    add(&db, "pdf", "original")?;
    add(&db, "followup", "quotation")?;
    db.execute("UPDATE answers SET folder='/old' WHERE task='pdf'", [])?;
    db.execute("INSERT INTO provenance VALUES('pdf','followup')", [])?;
    let view = apply(&ws, Edit::Load, START)?;
    assert!(view.history.is_empty() && view.items.is_empty());
    assert!(apply(&ws, Edit::Source("followup".into()), START).is_err());
    assert!(Transcript::find(&ws, "original", 0).is_err());
    assert!(Transcript::find(&ws, "quotation", 0).is_err());
    Ok(())
}
#[test]
fn interrupted_coverage_rolls_back_and_switch_invalidates_worker() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = Installation::at(dir.path().join("app"))?.0;
    let session = app.authenticate(true, Zeroizing::new("sample password".into()))?;
    let ws = &session.workspace;
    let mut db = gateway::open(ws)?;
    add(&db, "p", "Personal matter")?;
    {
        let tx = db.transaction()?;
        summarize(&tx, "initial", START + 3 * WEEK)?;
        // Dropping this uncommitted job simulates interruption between coverage and commit.
    }
    assert_eq!(
        db.query_row("SELECT covered FROM turns", [], |r| r.get::<_, i64>(0))?,
        0
    );
    let recovered = apply(ws, Edit::Load, START + 3 * WEEK)?;
    assert_eq!(recovered.items.len(), 1);
    assert!(
        Transcript::find(ws, "matter", 0)?
            .text
            .contains("Personal matter")
    );
    let work = session.change(crate::local::Change::Create("Work".into()))?;
    assert!(apply(ws, Edit::Load, START + 3 * WEEK).is_err());
    let other = apply(&work.workspace, Edit::Load, START + 3 * WEEK)?;
    assert!(other.recall("Personal matter").0.is_empty());
    assert!(Transcript::find(&work.workspace, "matter", 0).is_err());
    assert!(Transcript::find(ws, "matter", 0).is_err());
    Ok(())
}
fn fixture() -> Result<(tempfile::TempDir, Workspace)> {
    let dir = tempfile::tempdir()?;
    let app = Installation::at(dir.path().join("app"))?.0;
    let session = app.authenticate(true, Zeroizing::new("example password".into()))?;
    Ok((dir, session.workspace))
}

fn add(db: &Connection, id: &str, question: &str) -> Result<()> {
    db.execute("INSERT INTO answers(task,created,question,answer,trace) VALUES(?,?,?,'Maybe. Later detail.','test')",params![id,START,question])?;
    Ok(())
}

#[test]
fn exact_cutoff_concurrent_restart_and_suppression() -> Result<()> {
    let (_dir, ws) = fixture()?;
    let db = gateway::open(&ws)?;
    add(&db, "quiet", "Use INR. Grouping is tentative.")?;
    let before = apply(&ws, Edit::Load, START + WEEK - 60)?;
    assert!(before.context.contains("tentative"));
    let jobs = (0..2)
        .map(|_| {
            let clone = ws.clone();
            std::thread::spawn(move || apply(&clone, Edit::Load, START + WEEK))
        })
        .collect::<Vec<_>>();
    for job in jobs {
        let view = job.join().unwrap()?;
        assert!(view.context.is_empty());
        assert!(view.recall("What did we discuss?").0.contains("tentative"));
    }
    let count = || db.query_row("SELECT count(*) FROM segments", [], |r| r.get::<_, i64>(0));
    assert_eq!(count()?, 1);
    add(&db, "later", "Resurfaced quote")?;
    db.execute("INSERT INTO provenance VALUES('quiet','later')", [])?;
    let source = apply(&ws, Edit::Source("quiet".into()), START + WEEK)?;
    assert_eq!(source.history[0].1, "Use INR. Grouping is tentative.");
    let forgotten = apply(&ws, Edit::Forget("quiet".into()), START + WEEK)?;
    assert!(forgotten.items.is_empty());
    assert!(Transcript::find(&ws, "tentative", 0).is_err());
    assert!(Transcript::find(&ws, "resurfaced", 0).is_err());
    assert!(verify(&db, before.revision).is_err());
    assert_eq!(count()?, 0);
    apply(&ws, Edit::Load, START + 3 * WEEK)?;
    assert_eq!(count()?, 0);
    let history = apply(&ws, Edit::Delete("quiet".into()), START + 3 * WEEK)?.history;
    assert_eq!(history.len(), 2);
    Ok(())
}

#[test]
fn eight_day_correction_pin_pause_and_private_chat() -> Result<()> {
    let (_dir, ws) = fixture()?;
    let day8 = START + WEEK + 86400;
    let first = apply(&ws, Edit::Remember("Use INR".into()), START)?;
    let currency = first.items[0].id.clone();
    apply(&ws, Edit::Pin(currency.clone()), START)?;
    apply(
        &ws,
        Edit::Remember("Tentative: group by client".into()),
        START,
    )?;
    let fresh = apply(&ws, Edit::New(false), day8)?;
    assert!(fresh.context.contains("INR") && fresh.context.contains("Tentative"));
    apply(&ws, Edit::Correct(currency, "Use EUR".into()), day8)?;
    apply(&ws, Edit::Forget(fresh.items[1].id.clone()), day8)?;
    let db = gateway::open(&ws)?;
    apply(&ws, Edit::Pause, day8)?;
    add(&db, "paused", "Paused topic")?;
    apply(&ws, Edit::Pause, day8)?;
    assert!(apply(&ws, Edit::New(true), day8)?.context.is_empty());
    add(&db, "private", "Private topic")?;
    let retained = apply(&ws, Edit::Retained, day8)?;
    assert!(retained.recall("remember").0.is_empty());
    assert_eq!(retained.items[0].id, "private");
    apply(&ws, Edit::Delete(retained.items[0].id.clone()), day8)?;
    assert!(apply(&ws, Edit::Source("private".into()), day8).is_err());
    let visible = apply(&ws, Edit::New(false), day8 + WEEK)?;
    assert!(Transcript::find(&ws, "topic", 0).is_err());
    assert_eq!(visible.context, "Workspace note: Use EUR\n");
    assert_eq!(visible.items.len(), 1);
    assert!(apply(&ws, Edit::Clear, day8 + WEEK)?.items.is_empty());
    Ok(())
}

#[test]
fn busy_thread_overflow_is_covered_once() -> Result<()> {
    let (_dir, ws) = fixture()?;
    let db = gateway::open(&ws)?;
    for i in 0..20 {
        add(&db, &i.to_string(), &"x".repeat(1500))?;
    }
    let first = apply(&ws, Edit::Load, START)?;
    assert!(!first.context.is_empty() && first.context.len() <= RECENT as usize);
    let count = || db.query_row("SELECT count(*) FROM segments", [], |r| r.get::<_, i64>(0));
    assert!(count()? > 0);
    apply(&ws, Edit::Load, START + WEEK)?;
    assert_eq!(count()?, 20);
    Ok(())
}
