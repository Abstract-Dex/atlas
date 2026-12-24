use crate::{
    files::{Cancel, Source},
    local::Workspace,
};
use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use std::collections::HashSet;

// Match the legacy harness's comma-separated [n, m] markers. Keep evidence order.
fn cited(content: &str) -> HashSet<i64> {
    content
        .split(']')
        .filter_map(|part| part.rsplit_once('['))
        .filter_map(|(_, list)| {
            list.split(',')
                .map(|value| value.trim().parse::<i64>().ok())
                .collect::<Option<Vec<_>>>()
        })
        .flatten()
        .collect()
}

pub struct Transcript {
    pub text: String,
    pub index: i64,
    citations: Vec<(String, String, u32)>,
}

impl Transcript {
    pub fn read(workspace: &Workspace, index: i64) -> Result<Self> {
        workspace.check()?;
        let db = Connection::open_with_flags(&workspace.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let available: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='legacy_messages')",
            [],
            |row| row.get(0),
        )?;
        ensure!(available, "No imported chats in this workspace");
        let count: i64 =
            db.query_row("SELECT count(*) FROM legacy_messages", [], |row| row.get(0))?;
        ensure!(count > 0, "No imported messages");
        let index = index.rem_euclid(count);
        let (turn, thread, role, content): (String, String, String, String) = db.query_row(
            "SELECT id,thread,role,content FROM legacy_messages WHERE position=?",
            [index],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let title: String = db
            .query_row(
                "SELECT value->>'title' FROM legacy_manifest,json_each(snapshot,'$.conversations')
             WHERE value->>'id'=?",
                [&thread],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(thread);
        let (status, error): (String, Option<String>) = db.query_row(
            "SELECT coalesce(value->>'status','done'),value->>'error'
             FROM legacy_manifest,json_each(snapshot,'$.messages') WHERE key=?",
            [index],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut text = format!("{title} · {role} · {} of {count}\n\n{content}\n", index + 1);
        if status != "done" {
            text.push_str(&format!(
                "\n{status} · {}",
                error.as_deref().unwrap_or("Incomplete at export")
            ));
        }
        let mut citations = Vec::new();
        let markers = cited(&content);
        let mut query = db.prepare(
            "SELECT number,filename,sha256,page FROM legacy_anchors WHERE turn=? ORDER BY number",
        )?;
        let mut result = query.query([turn])?;
        while let Some(row) = result.next()? {
            let number: i64 = row.get(0)?;
            if !markers.contains(&number) {
                continue;
            }
            if let (Some(name), Some(version), Some(page)) = (
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<u32>>(3)?,
            ) {
                text.push_str(&format!("\n[{number}] {name} · page {page}"));
                citations.push((name, version, page));
            } else {
                text.push_str(&format!("\n[{number}] No local page"));
            }
        }
        workspace.check()?;
        Ok(Self {
            text,
            index,
            citations,
        })
    }

    pub(crate) fn open(&self, workspace: &Workspace, cancel: &Cancel) -> Result<(Source, u32)> {
        let (name, hash, page) = self.citations.first().context("No PDF citation")?;
        let root = workspace
            .folder
            .as_ref()
            .context("Grant the imported originals folder first")?;
        workspace.authorize_read(root)?;
        let source = Source::select(root.clone(), &root.join(name), cancel)?;
        let digest: String = source.version.iter().map(|b| format!("{b:02x}")).collect();
        ensure!(
            &digest == hash,
            "Original changed. Reconnect the verified export."
        );
        workspace.authorize_read(root)?;
        Ok((source, *page))
    }

    pub fn has_pdf(&self) -> bool {
        !self.citations.is_empty()
    }
}

use crate::{Action, Desktop};
use gpui::{AppContext, Context};

impl Desktop {
    pub(super) fn archive_action(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let previous = self.archive.take();
        self.stop_preview(cx);
        self.file = None;
        self.query.clear();
        self.busy = true;
        let token = self.cancel.clone();
        let worker = token.clone();
        let job = cx.background_spawn(async move {
            let workspace = session.workspace;
            if action == Action::ArchivePage {
                let page = previous
                    .context("Choose a message")?
                    .open(&workspace, &worker)?;
                return Ok::<_, anyhow::Error>((None, Some(page)));
            }
            let index = match action {
                Action::ArchiveNext => previous.map_or(0, |v| v.index + 1),
                Action::ArchivePrev => previous.map_or(0, |v| v.index - 1),
                _ => 0,
            };
            Ok((Some(Transcript::read(&workspace, index)?), None))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                if token.check().is_err() {
                    return;
                }
                s.busy = false;
                match result {
                    Ok((_, Some((source, page)))) => {
                        s.file = Some(source);
                        s.page = page;
                        s.load(false, cx);
                    }
                    Ok((view, None)) => {
                        s.archive = view;
                        s.sidebar = true;
                        s.status = "Imported transcript · excluded from recall".into();
                    }
                    Err(error) => s.status = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
