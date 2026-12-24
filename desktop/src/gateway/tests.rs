use super::*;
use crate::local::{Change, Installation, PROVIDERS};
use uuid::Uuid;

fn reply(model: Model) -> Value {
    if model.provider == "Anthropic" {
        json!({"content":[{"text":"Verified [1]"}],"usage":{"input_tokens":20,"output_tokens":5}})
    } else {
        json!({"choices":[{"message":{"content":"Verified [1]"}}],"usage":{"prompt_tokens":20,"completion_tokens":5,"cost":0.0001}})
    }
}

#[test]
fn one_key_mixed_pin_fallback_and_caps() -> Result<()> {
    assert!(citations("No answer on the page.", &[])?.is_empty());
    let dir = tempfile::tempdir()?;
    let docs = dir.path().join("papers");
    std::fs::create_dir(&docs)?;
    let pdf = docs.join("paper.pdf");
    std::fs::copy("../tests/fixtures/sample.pdf", &pdf)?;
    let cancel = Cancel::default();
    let source = Source::select(docs.clone(), &pdf, &cancel)?;
    let install = Installation::at(dir.path().join("install"))?.0;
    let mut session = install
        .authenticate(true, Zeroizing::new("test password".into()))?
        .change(Change::Folder(Some(docs)))?;
    let mut keys = Keys::new();
    let question = |workspace: Workspace| Request {
        workspace,
        file: Some(source.clone()),
        page: 1,
        question: "Compare costs".into(),
        revision: 0,
        context: String::new(),
        sources: vec![],
        task: Uuid::new_v4().to_string(),
        pin: None,
        classify: false,
    };
    for provider in PROVIDERS {
        session = session.change(Change::Assign(provider, provider.to_string()))?;
        keys.insert(provider.to_owned(), Zeroizing::new(vec![1]));
        let only = Keys::from([(provider.to_owned(), Zeroizing::new(vec![1]))]);
        let answer =
            question(session.workspace.clone()).execute(only, &cancel, |model, _, body| {
                assert_eq!(model.provider, provider);
                assert!(body.to_string().contains("PDF lines:"));
                Ok(reply(model))
            })?;
        assert!(answer.text.contains("[1]"));
        assert_eq!(answer.highlight, Some(0));
    }
    let mut mixed = question(session.workspace.clone());
    mixed.classify = true;
    let answer = mixed.execute(keys.clone(), &cancel, |model, _, body| {
        if model.id == JEV {
            assert_eq!(body["state"]["text"], "Compare costs");
            bail!("timeout");
        }
        Ok(reply(model))
    })?;
    assert!(answer.trace.contains("Local fallback"));
    assert!(answer.trace.contains("pending routing"));
    mixed.task = Uuid::new_v4().to_string();
    mixed.pin = Some("Anthropic");
    mixed.execute(keys.clone(), &cancel, |model, _, _| {
        assert_eq!(model.provider, "Anthropic");
        Ok(reply(model))
    })?;
    mixed.pin = None;
    mixed.task = Uuid::new_v4().to_string();
    let answer = mixed.execute(keys.clone(), &cancel, |model, _, _| {
        if model.id == JEV {
            return Ok(json!({"usage":{"cost":0.000002},"answers":{"difficulty":{"score":0.0}}}));
        }
        assert_eq!(model.provider, "OpenAI");
        Ok(reply(model))
    })?;
    assert!(answer.trace.contains("Jev"));
    let mut chat = question(session.workspace.clone());
    chat.file = None;
    chat.context = "Tentative: group by client".into();
    chat.execute(keys.clone(), &cancel, |model, _, body| {
        assert!(body.to_string().contains("Tentative"));
        assert!(!body.to_string().contains("PDF lines"));
        Ok(reply(model))
    })?;
    let db = open(&session.workspace)?;
    db.execute("UPDATE usage SET actual=?", [MONTH_CAP])?;
    let blocked =
        question(session.workspace.clone()).execute(keys, &cancel, |_, _, _| panic!("over budget"));
    assert!(blocked.err().unwrap().to_string().contains("Budget"));
    assert!(
        citations(
            "See [2]",
            &[files::Line {
                text: "line".into(),
                bounds: [0.; 4]
            }]
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn concurrent_reservations_cannot_spend_the_last_slot_twice() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let app = Installation::at(dir.path().join("install"))?.0;
    let session = app.authenticate(true, Zeroizing::new("test password".into()))?;
    let mut db = open(&session.workspace)?;
    for n in 0..9 {
        reserve(&mut db, &n.to_string(), "chat", POOL[0], TASK_CAP)?;
    }
    let handles: Vec<_> = (10..14)
        .map(|n| {
            let path = session.workspace.path.clone();
            std::thread::spawn(move || {
                reserve(
                    &mut Connection::open(path)?,
                    &n.to_string(),
                    "chat",
                    POOL[0],
                    TASK_CAP,
                )
            })
        })
        .collect();
    let accepted = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(Result::is_ok)
        .count();
    assert_eq!(accepted, 1);
    Ok(())
}
