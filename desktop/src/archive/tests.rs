use super::Transcript;
use crate::{
    files::{self, Cancel, Source},
    gateway,
    local::{Change, Installation},
    memory,
};
use anyhow::Result;
use rusqlite::params;
use std::fs;
use zeroize::Zeroizing;

#[test]
fn search_reopens_only_the_selected_version_and_line() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let install = Installation::at(dir.path().join("app"))?.0;
    let session = install.authenticate(true, Zeroizing::new("sample password".into()))?;
    let root = dir.path().join("quotes");
    fs::create_dir(&root)?;
    let file = root.join("terms.pdf");
    let bytes = include_bytes!("../../../tests/fixtures/sample.pdf");
    fs::write(&file, bytes)?;
    let active = session.change(Change::Folder(Some(root.clone())))?;
    let ws = &active.workspace;
    let cancel = Cancel::default();
    let source = Source::select(root.clone(), &file, &cancel)?;
    let db = gateway::open(ws)?;
    db.execute("INSERT INTO answers VALUES('one',1,'Terms?', 'Offer [1] [2]', 'route', ?, 'terms.pdf', ?, 1, ?)",
        params![root.to_str(),source.version,r#"[{"line":1},{"line":2}]"#])?;
    db.execute("INSERT INTO answers(task,created,question,answer,trace) VALUES('two',2,'Offer?','Later Échéance ΚΟΣΜΟΣ Grüße','route')",[])?;
    assert!(Transcript::find(ws, "se", 0).is_err());
    assert!(Transcript::find(ws, ".*", 0).is_err());
    assert!(Transcript::find(ws, "grüße", 0)?.text.contains("Later"));
    for phrase in ["ΚΟΣ", "κοσ", "κος"] {
        assert!(Transcript::find(ws, phrase, 0)?.text.contains("Later"));
    }
    assert!(Transcript::find(ws, "échéance", 0)?.text.contains("Later"));
    assert!(Transcript::find(ws, "offer", 0)?.text.contains("Later"));
    let mut older = Transcript::find(ws, "offer", -1)?;
    assert!(older.multiple_citations());
    assert_eq!(older.open(ws, &cancel)?.2, Some(0));
    older.advance();
    let (source, page, line) = older.open(ws, &cancel)?;
    assert_eq!(line, Some(1));
    assert_eq!(
        files::page_at(&source, page, "", line, &cancel)?.highlighted,
        line
    );
    fs::write(&file, b"changed")?;
    assert!(older.open(ws, &cancel).is_err());
    fs::write(&file, bytes)?;
    memory::apply(ws, memory::Edit::Forget("one".into()), memory::now())?;
    assert!(older.open(ws, &cancel).is_err());
    let other = active
        .change(Change::Create("Other".into()))?
        .change(Change::Folder(Some(root)))?;
    assert!(older.open(&other.workspace, &cancel).is_err());
    Ok(())
}
