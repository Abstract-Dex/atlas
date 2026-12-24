use super::*;
use crate::Action::*;

#[derive(Default)]
pub(super) struct Search {
    pub open: bool,
    running: Option<Cancel>,
    report: Option<scan::Report>,
    index: usize,
    gap: usize,
}

impl Search {
    pub(super) fn clear(&mut self) {
        if let Some(token) = self.running.take() {
            token.stop()
        }
        *self = Self::default();
    }
}

impl Desktop {
    pub(super) fn folder_search(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        self.request = None;
        match action {
            Browse => self.search.open = !self.search.open,
            PauseScan => {
                if let Some(token) = self.search.running.take() {
                    token.stop()
                }
                self.status = "Paused. Resume to continue the saved search.".into();
            }
            NewScan | ResumeScan => {
                if self.search.running.is_some() {
                    return;
                }
                self.search.clear();
                self.search.open = true;
                let token = Cancel::default();
                self.search.running = Some(token.clone());
                let new = (action == NewScan).then(|| self.draft.clone());
                self.status = "Searching locally…".into();
                let workspace = session.workspace;
                let worker = workspace.clone();
                let cancel = token.clone();
                let open = cx.background_spawn(async move {
                    cancel.check()?;
                    scan::Scan::open(worker, new, &cancel)
                });
                cx.spawn(async move |this, cx| {
                    let mut scan = open.await;
                    loop {
                        if token.check().is_err() || workspace.check().is_err() {
                            break;
                        }
                        let cancel = token.clone();
                        let (next, result) = cx
                            .background_spawn(async move {
                                let report = match &mut scan {
                                    Ok(job) => job.advance(&cancel),
                                    Err(err) => Err(anyhow::anyhow!(err.to_string())),
                                };
                                (scan, report)
                            })
                            .await;
                        scan = next;
                        let pending = result.as_ref().is_ok_and(|r| r.pending);
                        if token.check().is_err() || workspace.check().is_err() {
                            break;
                        }
                        let updated = this.update(cx, |s, cx| {
                            if !pending {
                                s.search.running = None
                            }
                            match result {
                                Ok(report) => {
                                    if !pending {
                                        s.status =
                                            format!("{} matching files", report.options.len());
                                    }
                                    s.search.report = Some(report);
                                }
                                Err(error) => s.status = error.to_string(),
                            }
                            cx.notify();
                        });
                        if updated.is_err() || !pending {
                            break;
                        }
                    }
                })
                .detach();
            }
            _ => {
                let Some(report) = &self.search.report else {
                    return;
                };
                match action {
                    NextMatch if !report.options.is_empty() => {
                        self.search.index = (self.search.index + 1) % report.options.len()
                    }
                    NextGap if !report.gaps.is_empty() => {
                        self.search.gap = (self.search.gap + 1) % report.gaps.len()
                    }
                    OpenMatch => {
                        if let Some((file, page, line)) =
                            report.options.get(self.search.index).cloned()
                        {
                            self.stop_preview(cx);
                            self.file = Some(file);
                            self.page = page;
                            self.query.clear();
                            self.load_at(false, line, cx);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    pub(super) fn search_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let mut panel = column().bg(rgb(PAPER)).p_2().text_sm();
        let mut actions = row().flex_wrap();
        if self.search.running.is_some() {
            actions = actions.child(self.button("Pause scan", PauseScan, cx));
        } else {
            panel = panel.child(
                "Saved locally from draft · text | path | type | from | through · YYYY-MM-DD",
            );
            actions = actions
                .child(self.button("New scan", NewScan, cx))
                .child(self.button("Resume saved", ResumeScan, cx));
        }
        if let Some(report) = &self.search.report {
            let hit = report.options.get(self.search.index).map(|(file, _, _)| {
                format!(
                    "{}/{} · {}",
                    self.search.index + 1,
                    report.options.len(),
                    file.relative.display()
                )
            });
            let gap = report
                .gaps
                .get(self.search.gap)
                .map(|name| format!("{}/{} · {name}", self.search.gap + 1, report.gaps.len()));
            panel = panel.child(
                div()
                    .id("scan-summary")
                    .max_h(px(60.))
                    .overflow_y_scroll()
                    .child(report.summary.clone()),
            );
            if let Some(label) = hit {
                panel = panel.child(label);
                actions = actions
                    .child(self.button("Open match", OpenMatch, cx))
                    .child(self.button("Next match", NextMatch, cx));
            }
            if let Some(label) = gap {
                panel = panel.child(label);
                actions = actions.child(self.button("Next gap", NextGap, cx));
            }
        }
        panel.child(actions)
    }
}
