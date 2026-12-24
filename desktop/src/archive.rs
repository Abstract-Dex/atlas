use crate::{
    files::{Cancel, Source},
    local::Workspace,
};
use crate::{gateway, memory};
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

#[derive(Clone)]
pub struct Transcript {
    pub text: String,
    workspace: String,
    index: i64,
    search: Option<String>,
    revision: Option<i64>,
    selected: usize,
    citations: Vec<Citation>,
}

#[derive(Clone)]
struct Citation {
    number: i64,
    name: String,
    version: String,
    page: u32,
    line: Option<usize>,
}

impl Citation {
    fn position(&self) -> String {
        if let Some(unit) = crate::document::Unit::for_path(std::path::Path::new(&self.name)) {
            format!("{} {}", unit.name(), self.number)
        } else {
            format!("page {}", self.page)
        }
    }
}

impl Transcript {
    pub(crate) fn find(workspace: &Workspace, query: &str, index: i64) -> Result<Self> {
        let query = query.trim();
        ensure!(!query.is_empty(), "Type a search phrase in the draft");
        let mut db = gateway::open(workspace)?;
        // Simple Unicode folding keeps matches on original character boundaries.
        let phrase = regex::RegexBuilder::new(&regex::escape(query))
            .case_insensitive(true)
            .build()?;
        db.create_scalar_function(
            "contains_phrase",
            1,
            rusqlite::functions::FunctionFlags::SQLITE_UTF8,
            move |args| Ok(phrase.is_match(&args.get::<String>(0)?)),
        )?;
        let tx = db.transaction()?;
        memory::permitted(&tx)?;
        let revision: i64 = tx
            .query_row(
                "SELECT revision FROM memory_state WHERE paused=0 AND private=0",
                [],
                |r| r.get(0),
            )
            .optional()?
            .context("Return to a chat with memory enabled")?;
        // Only collect IDs. Fetch one full answer at a time, outside normal recall.
        let mut matches = tx.prepare(
            "SELECT task FROM turns JOIN permitted USING(task)
             WHERE hidden=0 AND task NOT IN (SELECT task FROM notes)
             AND (contains_phrase(question) OR contains_phrase(answer))
             ORDER BY seq DESC",
        )?;
        let native = matches
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut imported = Vec::new();
        if tx.table_exists(None, "legacy_messages")? {
            imported = tx
                .prepare(
                    "SELECT position FROM legacy_messages
                     WHERE contains_phrase(content) ORDER BY position",
                )?
                .query_map([], |row| row.get::<_, i64>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
        }
        let count = native.len() + imported.len();
        ensure!(count > 0, "No matching messages in this workspace");
        let index = index.rem_euclid(count as i64) as usize;
        let mut view = if let Some(task) = native.get(index) {
            Self::native(workspace, &tx, task)?
        } else {
            Self::read(workspace, imported[index - native.len()])?
        };
        view.text = format!("Match {} of {count}\n{}", index + 1, view.text);
        view.index = index as i64;
        view.search = Some(query.to_owned());
        view.revision = Some(revision);
        workspace.check()?;
        Ok(view)
    }

    fn native(workspace: &Workspace, db: &Connection, task: &str) -> Result<Self> {
        let mut text = db.query_row(
            "SELECT question, answer, trace FROM permitted WHERE task=?",
            [task],
            |row| {
                let question: String = row.get(0)?;
                let answer: String = row.get(1)?;
                let trace: String = row.get(2)?;
                Ok(format!("You · {question}\n\nAtlas · {answer}\n\n{trace}"))
            },
        )?;
        let mut citations = Vec::new();
        let mut anchors = db.prepare(
            "SELECT relative,lower(hex(version)),page,value->>'line'
             FROM permitted,json_each(evidence) WHERE task=? AND folder IS NOT NULL ORDER BY key",
        )?;
        let mut rows = anchors.query([task])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let page = row.get(2)?;
            let number: i64 = row.get(3)?;
            ensure!(number > 0, "Missing cited line");
            let citation = Citation {
                name,
                version: row.get(1)?,
                page,
                number,
                line: Some((number - 1) as usize),
            };
            text.push_str(&format!(
                "\n[{number}] {} · {}",
                citation.name,
                citation.position()
            ));
            citations.push(citation);
        }
        Ok(Self {
            text,
            workspace: workspace.id.clone(),
            index: 0,
            search: None,
            revision: None,
            selected: 0,
            citations,
        })
    }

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
                citations.push(Citation {
                    number,
                    name,
                    version,
                    page,
                    line: None,
                });
            } else {
                text.push_str(&format!("\n[{number}] No local page"));
            }
        }
        workspace.check()?;
        Ok(Self {
            text,
            workspace: workspace.id.clone(),
            search: None,
            revision: None,
            selected: 0,
            index,
            citations,
        })
    }

    pub(crate) fn open(
        &self,
        workspace: &Workspace,
        cancel: &Cancel,
    ) -> Result<(Source, u32, Option<usize>)> {
        ensure!(self.workspace == workspace.id, "Workspace changed");
        let citation = self
            .citations
            .get(self.selected)
            .context("No local citation")?;
        let root = workspace
            .folder
            .as_ref()
            .context("Grant the originals folder first")?;
        workspace.authorize_read(root)?;
        if let Some(revision) = self.revision {
            memory::verify(&gateway::open(workspace)?, revision)?;
        }
        let source = Source::select(root.clone(), &root.join(&citation.name), cancel)?;
        let digest: String = source.version.iter().map(|b| format!("{b:02x}")).collect();
        ensure!(
            digest == citation.version,
            "Original changed. Reconnect the cited version."
        );
        workspace.authorize_read(root)?;
        Ok((source, citation.page, citation.line))
    }

    pub fn selected_label(&self) -> Option<String> {
        self.citations
            .get(self.selected)
            .map(|c| format!("Open [{}] · {}", c.number, c.position()))
    }
    pub fn multiple_citations(&self) -> bool {
        self.citations.len() > 1
    }
    fn advance(&mut self) {
        self.selected = (self.selected + 1) % self.citations.len().max(1);
    }
}

use crate::{Action, Desktop};
use gpui::{AppContext, Context};

#[cfg(test)]
mod tests;

impl Desktop {
    pub(super) fn archive_action(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        if action == Action::NextCitation {
            if let Some(view) = &mut self.archive {
                view.advance();
            }
            return;
        }
        let previous = self.archive.clone();
        let search = match action {
            Action::FindChats => Some(self.draft.clone()),
            Action::ArchiveNext | Action::ArchivePrev => {
                previous.as_ref().and_then(|v| v.search.clone())
            }
            _ => None,
        };
        self.busy = true;
        let token = self.cancel.clone();
        let worker = token.clone();
        let job = cx.background_spawn(async move {
            let workspace = session.workspace;
            if action == Action::ArchivePage {
                let view = previous.context("Choose a message")?;
                let page = view.open(&workspace, &worker)?;
                return Ok::<_, anyhow::Error>((Some(view), Some(page)));
            }
            let index = match action {
                Action::ArchiveNext => previous.map_or(0, |v| v.index + 1),
                Action::ArchivePrev => previous.map_or(0, |v| v.index - 1),
                _ => 0,
            };
            let view = match search {
                Some(query) => Transcript::find(&workspace, &query, index)?,
                None => Transcript::read(&workspace, index)?,
            };
            Ok((Some(view), None))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                if token.check().is_err() {
                    return;
                }
                s.busy = false;
                match result {
                    Ok((view, Some((source, page, line)))) => {
                        s.query.clear();
                        s.file = Some(source);
                        s.page = page;
                        s.archive = view;
                        s.load_at(false, line, cx);
                    }
                    Ok((view, None)) => {
                        s.stop_preview(cx);
                        s.file = None;
                        s.query.clear();
                        let searching = view.as_ref().is_some_and(|v| v.search.is_some());
                        s.archive = view;
                        s.sidebar = true;
                        s.status = if searching {
                            "Local chat search"
                        } else {
                            "Imported transcript · excluded from recall"
                        }
                        .into();
                    }
                    Err(error) => s.status = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
