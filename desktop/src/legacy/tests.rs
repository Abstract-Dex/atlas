use super::*;
use crate::{
    archive::Transcript,
    files::{self, Cancel},
    local::Change,
};
use serde_json::json;
use std::fs;

#[test]
fn verified_import_retry_restart_and_cited_page() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let bucket = temp.path().join("bucket");
    let dest = temp.path().join("backup");
    let workspace = Uuid::new_v4().to_string();
    let document = Uuid::new_v4().to_string();
    let turn = Uuid::new_v4().to_string();
    let thread = Uuid::new_v4().to_string();
    let key = format!("{workspace}/documents/{document}.pdf");
    let pdf = include_bytes!("../../../tests/fixtures/sample.pdf");
    fs::create_dir_all(bucket.join(&workspace).join("documents"))?;
    fs::write(bucket.join(&key), pdf)?;
    let mut data = json!({
        "format":1,"workspace":{"id": workspace,"name":"Personal"},
        "documents":[{"id":document,"workspace_id":workspace,"storage_key":key,
            "size_bytes":pdf.len(),"sha256":format!("{:x}",Sha256::digest(pdf))}],
        "conversations":[{"id":thread,"workspace_id":workspace,"summary":"Thread only","title":"Contract"}],
        "messages":[{"id":turn,"conversation_id":thread,"workspace_id":workspace,"role":"assistant","content":"See [2, 3]"},
            {"id":Uuid::new_v4().to_string(),"conversation_id":thread,"workspace_id":workspace,
             "role":"assistant","content":"","status":"failed","error":"Provider unavailable"}],
        "evidence":[{"turn_id":turn,"workspace_id":workspace,"document_id":document,"number":1,"page":2},
            {"turn_id":turn,"workspace_id":workspace,"document_id":document,"number":2,"page":1},
            {"turn_id":turn,"workspace_id":workspace,"number":3,"kind":"web"}],
        "traces":[],"pool":[],"refusals":[],
        "ledger":[{"id":Uuid::new_v4().to_string(),"workspace_id":workspace,"cost":"0.0030000001"}],
        "total":"0.0030000001"
    });
    let source = Snapshot::parse(data.to_string().as_bytes())?;
    data["total"] = json!("0.0030000000");
    assert!(Snapshot::parse(data.to_string().as_bytes()).is_err());
    data["total"] = json!("0.0030000001");
    data["ledger"][0]["workspace_id"] = json!(thread);
    assert!(Snapshot::parse(data.to_string().as_bytes()).is_err());
    source.stage(&bucket, &dest)?;
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(fs::metadata(&dest)?.permissions().mode() & 0o077, 0);
    assert!(source.stage(&bucket, &dest).is_err());
    let backup = Snapshot::verify(&dest)?;
    let root = temp.path().join("app");
    assert!(!root.exists());
    let login = || Zeroizing::new("test password".to_owned());
    let id;
    {
        let (install, _) = Installation::at(root.clone())?;
        let personal = install.authenticate(true, login())?;
        assert!(Transcript::read(&personal.workspace, 0).is_err());
        personal.lock();
        assert!(backup.activate(&personal).is_err());
        let personal = install.authenticate(false, login())?;
        id = backup.activate(&personal)?;
        assert_eq!(backup.activate(&personal)?, id);
    }
    let (install, _) = Installation::at(root)?;
    let personal = install.authenticate(false, login())?;
    assert_eq!(personal.spaces.len(), 2);
    assert_eq!(personal.workspace.name, "Personal");
    let imported = personal.change(Change::Switch(id))?;
    assert!(imported.workspace.credentials.is_empty());
    let view = Transcript::read(&imported.workspace, 0)?;
    assert!(
        Transcript::find(&imported.workspace, "see [2", 0)?
            .text
            .contains("See [2, 3]")
    );
    assert!(
        Transcript::read(&imported.workspace, 1)?
            .text
            .contains("failed · Provider unavailable")
    );
    assert!(view.text.contains("See [2, 3]"));
    assert!(!view.text.contains("[1]"));
    assert!(view.text.contains("[3] No local page"));
    assert!(!view.text.contains("Thread only"));
    let cancel = Cancel::default();
    assert!(view.open(&imported.workspace, &cancel).is_err());
    let folder = dest.join("originals");
    let granted = imported.change(Change::Folder(Some(folder.clone())))?;
    let (file, number, line) = view.open(&granted.workspace, &cancel)?;
    assert_eq!(line, None);
    assert_eq!(number, 1);
    assert_eq!(
        files::page(&file, number, "eastern plots", &cancel)?.count,
        2
    );
    fs::write(folder.join(format!("{document}.pdf")), b"changed")?;
    assert!(view.open(&granted.workspace, &cancel).is_err());
    assert!(Snapshot::verify(&dest).is_err());
    assert_eq!(fs::read(bucket.join(key))?, pdf);
    let back = granted.change(Change::Switch(personal.workspace.id))?;
    assert_eq!(back.workspace.name, "Personal");
    Ok(())
}
