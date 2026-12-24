use super::*;
use crate::local::{Change, Installation};
use std::{fs, os::unix::fs::symlink};
use zeroize::Zeroizing;

fn open(workspace: Workspace, new: Option<String>) -> Result<Scan> {
    Scan::open(workspace, new, &Cancel::default())
}

fn finish(job: &mut Scan) -> Result<Report> {
    loop {
        let report = job.advance(&Cancel::default())?;
        if !report.pending {
            return Ok(report);
        }
    }
}

#[test]
fn resume_after_unlock_and_clear_when_permission_changes() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("quotes");
    let sub = root.join("projects");
    fs::create_dir_all(&sub)?;
    for number in 0..40 {
        fs::write(sub.join(format!("{number}.txt")), "Quote\nBudget ₹800")?;
    }
    let private = tmp.path().join("other.txt");
    fs::write(&private, "Budget ₹100")?;
    symlink(&private, root.join("outside.txt"))?;
    use std::os::unix::ffi::OsStrExt;
    fs::write(
        root.join(std::ffi::OsStr::from_bytes(b"\xff.txt")),
        "Budget",
    )?;
    fs::write(root.join("photo.png"), "Budget")?;
    fs::write(root.join("bad.txt"), [255])?;
    let login = |create| {
        Installation::at(tmp.path().join("app"))?
            .0
            .authenticate(create, Zeroizing::new("one account".into()))
    };
    {
        let session = login(true)?.change(Change::Folder(Some(root.clone())))?;
        let mut job = open(session.workspace.clone(), Some("budget".into()))?;
        assert!(job.advance(&Cancel::default())?.pending);
        let stop = Cancel::default();
        stop.stop();
        assert!(job.advance(&stop).is_err());
        session.lock();
        assert!(job.report().is_err());
    }
    let session = login(false)?;
    let mut job = open(session.workspace.clone(), None)?;
    let report = finish(&mut job)?;
    assert_eq!(report.options.len(), 40);
    assert_eq!(report.gaps.len(), 4);
    assert!(
        report
            .summary
            .contains("40 checked · 2 skipped · 2 failed · 0 queued")
    );
    assert_eq!(report.options[0].2, Some(1));
    let first = &report.options[0].0;
    fs::write(root.join(&first.relative), "Changed")?;
    assert!(first.checked(std::io::sink(), &Cancel::default()).is_err());
    assert!(open(session.workspace.clone(), Some("||unknown".into())).is_err());
    assert_eq!(job.report()?.options.len(), 40);
    let second = session
        .change(Change::Create("New".into()))?
        .change(Change::Folder(Some(root.clone())))?;
    assert!(job.report().is_err());
    assert!(open(second.workspace.clone(), None).is_err());
    let back = second.change(Change::Switch(session.workspace.id.clone()))?;
    let mut resume = open(back.workspace.clone(), None)?;
    assert_eq!(finish(&mut resume)?.options.len(), 40);
    let back = back.change(Change::Folder(Some(root.clone())))?;
    assert_eq!(
        open(back.workspace.clone(), None)?.report()?.options.len(),
        40
    );
    let revoked = back.change(Change::Folder(None))?;
    assert!(resume.report().is_err());
    let renewed = revoked.change(Change::Folder(Some(root)))?;
    assert!(open(renewed.workspace, None).is_err());
    Ok(())
}

#[test]
fn date_type_path_text_and_document_positions() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("docs");
    fs::create_dir(&root)?;
    let doc = crate::document::sample(
        "http://purl.oclc.org/ooxml/wordprocessingml/main",
        "<w:p/><w:p><w:r><w:t>Eastern plots</w:t></w:r></w:p>",
    )?;
    fs::write(root.join("Terms.DOCX"), doc)?;
    fs::write(
        root.join("terms.pdf"),
        include_bytes!("../../../tests/fixtures/sample.pdf"),
    )?;
    let session = Installation::at(tmp.path().join("app"))?
        .0
        .authenticate(true, Zeroizing::new("one account".into()))?
        .change(Change::Folder(Some(root.clone())))?;
    let run = |filter: &str| finish(&mut open(session.workspace.clone(), Some(filter.into()))?);
    assert_eq!(run("exact region of the document that supports it. Atlas keeps every passage anchored to the page it came from, so an answer")?.options.len(),1);
    assert_eq!(
        run("northern sites. Atlas keeps every passage anchored")?
            .options
            .len(),
        1
    );
    assert!(run("supports it. Figure 1")?.options.is_empty());
    let report = run("eastern plots")?;
    assert_eq!(report.options.len(), 2);
    assert_eq!(report.options[0].2, Some(1));
    assert_eq!(report.options[1].1, 1);
    let day =
        DateTime::<Utc>::from(fs::metadata(root.join("Terms.DOCX"))?.modified()?).date_naive();
    assert_eq!(
        run(&format!("| TER | docx | {day} | {day}"))?.options.len(),
        1
    );
    assert!(run("|prices")?.options.is_empty());
    assert!(run("||||1970-01-01")?.options.is_empty());
    assert!(run("|||2025-01-01|2024-01-01").is_err());
    assert_eq!(run("")?.options.len(), 2);
    Ok(())
}

#[test]
fn receipt_search_can_treat_pipes_as_text() -> Result<()> {
    let phrase = "A001 | Client name | INR 800";
    let filter = Filter::parse(&format!("literal:{phrase}"))?;
    assert!(filter.text.unwrap().is_match(phrase));
    assert!(filter.path.is_none() && filter.extension.is_empty());
    Ok(())
}
