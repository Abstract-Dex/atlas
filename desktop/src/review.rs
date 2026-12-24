use super::*;
use decision::Command;

impl Desktop {
    pub(super) fn reset_review(&mut self) {
        self.review_cancel.stop();
        self.review_cancel = Cancel::default();
        self.review_running = false;
        self.decision = decision::Card::default();
        self.review_open = false;
    }
    pub(super) fn pdf_selected(&self) -> bool {
        self.file
            .as_ref()
            .is_some_and(|f| f.relative.extension().is_none_or(|ext| ext != "txt"))
    }
    pub(super) fn decision_job(&mut self, command: Command, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let workspace = session.workspace;
        let worker = workspace.clone();
        let revision = self.memory.revision;
        let previous = self.decision.clone();
        let cancel = self.review_cancel.clone();
        let generation = cancel.clone();
        self.request = None;
        self.review_running = true;
        let clear = matches!(command, Command::Confirm);
        let submitted = self.draft.clone();
        let job = cx.background_spawn(async move {
            decision::run(
                &worker,
                revision,
                &previous,
                command,
                memory::now(),
                &cancel,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                if generation.check().is_err()
                    || workspace.check().is_err()
                    || revision != s.memory.revision
                {
                    return;
                }
                s.review_running = false;
                match result {
                    Ok(card) => {
                        if clear
                            && card.error.is_none()
                            && s.form == Form::Chat
                            && s.draft == submitted
                        {
                            s.draft.zeroize();
                        }
                        s.review_open |= card.notice || card.error.is_some() || card.pending;
                        s.decision = card;
                    }
                    Err(error) => {
                        s.decision.current = None;
                        s.decision.pending = false;
                        s.status = format!("Check failed · {error:#}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn review_action(&mut self, action: Action, cx: &mut Context<Self>) {
        use crate::Action::*;
        if self.review_running {
            return;
        }
        self.request = None;
        let command = match action {
            Review => {
                self.review_open = !self.review_open;
                return;
            }
            Criteria => {
                self.draft = self
                    .decision
                    .baseline
                    .as_ref()
                    .map(|b| b.terms.draft())
                    .unwrap_or_else(|| {
                        "A | 500000 | 7 | revisions | Installed cost within budget".into()
                    });
                return;
            }
            Propose => Command::Preview(self.draft.clone()),
            ConfirmDecision => {
                if self.decision.current.as_ref().is_none_or(|snapshot| {
                    quotes::Terms::parse(&self.draft).ok().as_ref() != Some(&snapshot.terms)
                }) {
                    self.status = "Draft changed. Review the criteria again.".into();
                    return;
                }
                Command::Confirm
            }
            PauseDecision => {
                if self.decision.paused {
                    Command::Resume
                } else {
                    Command::Pause
                }
            }
            StopDecision => Command::Stop,
            Acknowledge => Command::Dismiss,
            DraftMessage => {
                if let Some(offer) = self.decision.current.as_ref().and_then(|c| c.best()) {
                    self.draft = format!(
                        "Could you reconfirm the installed price of {} and validity of quote {}?",
                        quotes::inr(offer.total()),
                        offer.contractor
                    );
                }
                return;
            }
            ClauseA | ClauseB | ClauseC => {
                if let Some(current) = self.decision.current.clone() {
                    let key = match action {
                        ClauseA => "A",
                        ClauseB => "B",
                        _ => "C",
                    };
                    let offer = &current.offers[key];
                    self.stop_preview(cx);
                    self.page = 1;
                    self.query.clear();
                    self.file = Some(Source {
                        root: current.root.clone(),
                        relative: offer.path.clone(),
                        version: offer.version,
                    });
                    self.menu = true;
                }
                return;
            }
            _ => Command::Check,
        };
        self.decision_job(command, cx);
    }

    pub(super) fn review_panel(&mut self, cx: &mut Context<Self>) -> Div {
        use crate::Action::*;
        let card = self.decision.clone();
        let mut details = Vec::new();
        let mut controls = row().flex_wrap();
        if let Some(base) = &card.baseline {
            details.push(format!(
                "Confirmed v{} · {} · {} limit · {} · last verified {}",
                card.revision,
                base.terms.choice,
                quotes::inr(base.terms.limit),
                base.terms.reason,
                chrono::DateTime::from_timestamp(card.checked, 0).unwrap_or_default()
            ));
            controls = controls
                .child(self.button(
                    if card.paused {
                        "Resume tracking"
                    } else {
                        "Pause tracking"
                    },
                    PauseDecision,
                    cx,
                ))
                .child(self.button("Stop tracking", StopDecision, cx));
        }
        if let Some(error) = card.error {
            if card.baseline.is_none() && card.revision > 0 {
                return column()
                    .child(error)
                    .child(self.button("Stop tracking", StopDecision, cx));
            }
            details.push(error);
        }
        if !card.paused {
            details.push("Edit the draft as choice | INR limit | warning days | revision subfolder | reason. Review before confirming.".into());
            controls = controls
                .child(self.button("Edit choice or criteria", Criteria, cx))
                .child(self.button("Review draft", Propose, cx))
                .child(self.button("Check now", CheckNow, cx));
        }
        if let Some(current) = card.current {
            details.push(format!(
                "{} · {} · tax included · {} · A.txt, B.txt, C.txt plus {} · {} files checked",
                current.terms.draft(),
                current.offers["A"].scope,
                current.root.display(),
                current.terms.revisions,
                current.coverage.len()
            ));
            for (key, offer) in &current.offers {
                if let Some(base) = &card.baseline {
                    let old = &base.offers[key];
                    if old.version != offer.version || old.path != offer.path {
                        details.push(format!(
                            "Historical {} v{:02x?} · {}",
                            old.path.display(),
                            &old.version[..6],
                            old.clauses
                        ));
                    }
                }
                details.push(offer.describe(current.day, &current.terms));
                let action = match key.as_str() {
                    "A" => ClauseA,
                    "B" => ClauseB,
                    _ => ClauseC,
                };
                controls = controls.child(self.button(format!("{key} clauses ▾"), action, cx));
            }
            if let Some(best) = current.best() {
                details.push(format!(
                    "Lowest eligible offer · {}. Reconfirm price and validity.",
                    best.contractor
                ));
                controls = controls.child(self.button("Draft reconfirmation", DraftMessage, cx));
            } else {
                details.push("No verified offer is eligible.".into());
            }
            if card.pending {
                controls =
                    controls.child(self.button("Confirm this baseline", ConfirmDecision, cx));
            } else if card.notice {
                controls = controls.child(self.button("Keep choice and dismiss", Acknowledge, cx));
            }
        }
        column()
            .bg(rgb(PAPER))
            .p_2()
            .child(
                div()
                    .id("review-text")
                    .max_h(px(145.))
                    .overflow_y_scroll()
                    .child(details.join("\n")),
            )
            .child(controls)
    }
}
