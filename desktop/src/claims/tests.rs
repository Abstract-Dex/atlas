use super::*;
use crate::local::{Change, Installation};
use std::fs;
use zeroize::Zeroizing;

#[test]
fn refusal_late_invoice_and_recovery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("claim");
    let receipts = root.join("receipts");
    fs::create_dir_all(&receipts)?;
    fs::write(root.join("policy.txt"), "Per receipt: INR 5000")?;
    fs::write(receipts.join("a.txt"), "A1 | Client | INR 800")?;
    let app = Installation::at(dir.path().join("install"))?.0;
    let session = app
        .authenticate(true, Zeroizing::new("sample password".into()))?
        .change(Change::Folder(Some(root.clone())))?;
    let ws = &session.workspace;
    let cancel = Cancel::default();
    assert!(prepare(ws, true, &cancel).is_err());
    let first = prepare(ws, false, &cancel)?;
    let path = root.join(&first.output);
    resolve(ws, first.clone(), false, &cancel)?;
    assert!(!path.exists());
    assert!(resolve(ws, first, true, &cancel).is_err());
    save_book(ws)?;
    let old = prepare(ws, true, &cancel)?;
    fs::write(receipts.join("b.txt"), "B1 | O’Connor, Inc. | INR 600")?;
    assert!(resolve(ws, old, true, &cancel).is_err());
    let updated = prepare(ws, true, &cancel)?;
    let output = root.join(&updated.output);
    assert!(updated.sheet.contains("Total,,1400"));
    assert!(updated.sheet.contains("\"O’Connor, Inc.\""));
    resolve(ws, updated.clone(), true, &cancel)?;
    assert_eq!(fs::read_to_string(&output)?, updated.sheet);
    open(ws)?.execute("UPDATE claim_tasks SET state='running'", [])?;
    assert_eq!(prepare(ws, true, &cancel)?.state, "completed");
    assert!(resolve(ws, updated, true, &cancel).is_err());
    assert_eq!(fs::read_dir(&root)?.count(), 3);
    fs::create_dir(receipts.join("gap"))?;
    assert_eq!(prepare(ws, true, &cancel)?.state, "paused");
    fs::remove_dir(receipts.join("gap"))?;
    assert_eq!(prepare(ws, true, &cancel)?.state, "completed");
    fs::write(receipts.join("a.txt"), "A1 | =no | INR 800")?;
    let blocked = prepare(ws, false, &cancel)?;
    assert_eq!(blocked.state, "paused");
    assert!(resolve(ws, blocked, true, &cancel).is_err());
    fs::write(receipts.join("a.txt"), "A2 | Client | INR 800")?;
    let pending = prepare(ws, true, &cancel)?;
    let other = session.change(Change::Folder(None))?;
    assert!(resolve(ws, pending.clone(), true, &cancel).is_err());
    assert!(resolve(&other.workspace, pending, true, &cancel).is_err());
    Ok(())
}
