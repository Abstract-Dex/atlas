use super::*;
use crate::local::{Change, Installation};
use std::fs;
use zeroize::Zeroizing;

fn quote(who: &str, rev: u32, base: u64, install: &str, expiry: &str) -> String {
    format!(
        "Letterhead\nContractor: {who}\nRevision: {rev}\nScope (tax included): reception\nBase: INR {base}\nInstallation: {install}\nValid through: {expiry}\n"
    )
}

#[test]
fn fortnight_revision_expiry_and_suppression() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = Installation::at(dir.path().join("app"))?.0;
    let root = dir.path().join("offers");
    let revisions = root.join("revisions");
    fs::create_dir_all(&revisions)?;
    for (who, price) in [("A", 480000), ("B", 495000), ("C", 540000)] {
        let expiry = if who == "B" {
            "2026-12-18"
        } else {
            "2027-03-01"
        };
        fs::write(
            root.join(format!("{who}.txt")),
            quote(who, 1, price, "included", expiry),
        )?;
    }
    let session = app
        .authenticate(true, Zeroizing::new("test password".into()))?
        .change(Change::Folder(Some(root.clone())))?;
    let ws = &session.workspace;
    let start = chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")?.timestamp();
    let db = gateway::open(ws)?;
    db.execute("INSERT INTO answers(task,created,question,answer,trace) VALUES('answer',?,'Compare offers','Choose A','test')",[start])?;
    let day = 86400;
    let check = |card: &Card, cmd: Command, n: i64| {
        run(ws, 0, card, cmd, start + n * day, &Cancel::default())
    };
    let empty = check(&Card::default(), Command::Check, 0)?;
    let proposal = check(
        &empty,
        Command::Preview("A | 500000 | 2 | revisions | Price".into()),
        0,
    )?;
    assert!(version(&db)?.is_none());
    let base = check(&proposal, Command::Confirm, 0)?;
    let a = root.join("A.txt");
    fs::write(
        &a,
        fs::read_to_string(&a)?.replace("Letterhead", "Cosmetic"),
    )?;
    assert!(!check(&base, Command::Check, 1)?.notice);
    memory::apply(ws, memory::Edit::Load, start + 14 * day)?;
    let revised = revisions.join("revision.txt");
    fs::write(&revised, quote("A", 2, 480000, "INR 45000", "2027-03-01"))?;
    let review = check(&Card::default(), Command::Check, 14)?;
    assert!(review.notice);
    let now = review.current.as_ref().unwrap();
    assert_eq!(now.coverage.len(), 4);
    assert_eq!(now.offers["A"].total(), 525000);
    assert!(
        now.offers["A"]
            .describe(now.day, &now.terms)
            .contains("₹25,000 over budget")
    );
    let b = now.best().unwrap();
    assert_eq!(b.contractor, "B");
    assert!(b.describe(now.day, &now.terms).contains("Fri"));
    assert_eq!(
        review.baseline.as_ref().unwrap().offers["A"].total(),
        480000
    );
    let quiet = check(&review, Command::Dismiss, 14)?;
    assert!(!check(&quiet, Command::Check, 14)?.notice);
    let warning = check(&quiet, Command::Check, 15)?;
    assert!(warning.notice);
    let expired = check(&warning, Command::Check, 18)?;
    assert!(expired.current.unwrap().best().is_none());
    fs::remove_file(&revised)?;
    let missing = check(&warning, Command::Check, 18)?;
    assert!(missing.current.is_none() && missing.error.is_some());
    fs::write(&revised, "unclear")?;
    let incomplete = check(&warning, Command::Check, 19)?;
    assert!(incomplete.current.is_none() && incomplete.error.is_some());
    let paused = check(&incomplete, Command::Pause, 20)?;
    assert!(check(&paused, Command::Check, 21)?.paused);
    memory::apply(ws, memory::Edit::Forget("answer".into()), start + 22 * day)?;
    assert!(version(&db)?.is_none());
    assert!(check(&paused, Command::Resume, 22).is_err());
    Ok(())
}
