use super::*;

impl Desktop {
    pub(super) fn clear_claim(&mut self) {
        self.claim = None;
        self.claim_open = false;
        self.claim_index = 0;
        self.book_review = false;
    }
    pub(super) fn claim_action(&mut self, action: Action, cx: &mut Context<Self>) {
        use crate::Action::*;
        let Some(session) = self.session.clone() else {
            return;
        };
        self.request = None;
        match action {
            Claims => {
                self.claim_open = !self.claim_open;
                return;
            }
            BookReview => {
                self.book_review = true;
                return;
            }
            ClaimNext => {
                if let Some(plan) = &self.claim {
                    self.claim_index = (self.claim_index + 1) % plan.sources.len();
                }
                return;
            }
            ClaimOpen => {
                if let Some(plan) = &self.claim
                    && let Some((path, version)) = plan.sources.iter().nth(self.claim_index)
                {
                    let file = Source {
                        root: plan.root.clone(),
                        relative: path.clone(),
                        version: *version,
                    };
                    self.stop_preview(cx);
                    self.file = Some(file);
                    self.page = 1;
                    self.query.clear();
                    self.menu = true;
                }
                return;
            }
            _ => {}
        }
        let workspace = session.workspace;
        let worker = workspace.clone();
        let plan = self.claim.take();
        self.busy = true;
        self.status = "Checking workspace and receipts…".into();
        let cancel = self.cancel.clone();
        let job = cx.background_spawn(async move {
            match action {
                BookSave => {
                    claims::save_book(&worker)?;
                    Ok(None)
                }
                ClaimApprove | ClaimRefuse => {
                    let approved = plan.ok_or_else(|| anyhow::anyhow!("Review the sheet first"))?;
                    claims::resolve(&worker, approved, action == ClaimApprove, &cancel).map(Some)
                }
                _ => claims::prepare(&worker, action == BookRun, &cancel).map(Some),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                if workspace.check().is_err() {
                    return;
                }
                s.busy = false;
                s.book_review = false;
                s.claim_index = 0;
                match result {
                    Ok(value) => {
                        s.status = value
                            .as_ref()
                            .map(|p| format!("Claim · {}", p.state))
                            .unwrap_or_else(|| "Claims playbook saved".into());
                        s.claim = value;
                    }
                    Err(error) => s.status = format!("Claim stopped · {error:#}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn claim_panel(&mut self, cx: &mut Context<Self>) -> Div {
        use crate::Action::*;
        let mut panel = column().p_2().bg(rgb(PAPER));
        let Some(session) = &self.session else {
            return panel;
        };
        let Some(root) = &self.folder else {
            return panel.child("Choose a folder with policy.txt and receipts/");
        };
        panel = panel.child(format!(
            "{} · {} · Claims v1 · {}",
            session.workspace.name,
            root.display(),
            claims::DESCRIPTION
        ));
        let mut actions = row()
            .flex_wrap()
            .child(self.button("Prepare or resume claim", ClaimScan, cx))
            .child(self.button("Save as playbook", BookReview, cx))
            .child(self.button("Run saved playbook", BookRun, cx));
        if self.book_review {
            actions = actions.child(self.button("Confirm permissions", BookSave, cx));
        }
        if let Some(plan) = &self.claim {
            let file = plan.sources.keys().nth(self.claim_index).unwrap();
            let ready = plan.state == "awaiting approval";
            let details = format!(
                "{} · {} · {} files read · {}\n{}\n{}",
                plan.output,
                plan.state,
                plan.sources.len(),
                file.display(),
                plan.gaps.join("\n"),
                plan.sheet
            );
            panel = panel.child(
                div()
                    .id("sheet")
                    .max_h(px(132.))
                    .overflow_y_scroll()
                    .child(details),
            );
            actions = actions
                .child(self.button("Next source", ClaimNext, cx))
                .child(self.button("Inspect source ▾", ClaimOpen, cx));
            if ready {
                actions = actions
                    .child(self.button("Approve CSV creation", ClaimApprove, cx))
                    .child(self.button("Refuse", ClaimRefuse, cx));
            }
        }
        panel.child(actions)
    }
}
