use super::*;

impl Desktop {
    pub(super) fn edit(&mut self, form: Form) {
        self.request = None;
        if self.form == Form::Chat {
            self.saved_draft = std::mem::take(&mut self.draft);
        }
        self.draft.zeroize();
        self.form = form;
    }

    pub(super) fn close_form(&mut self) {
        if self.form != Form::Chat {
            self.draft.zeroize();
            if self.session.is_some() {
                self.draft = std::mem::take(&mut self.saved_draft);
                self.form = Form::Chat;
            }
        }
    }

    pub(super) fn lock(&mut self, cx: &mut Context<Self>) {
        self.search.clear();
        self.clear_claim();
        self.reset_review();
        self.memory = memory::View::default();
        self.memory_open = false;
        if let Some(s) = self.session.take() {
            s.lock();
        }
        self.stop_preview(cx);
        self.folder = None;
        self.pending = None;
        self.file = None;
        self.settings = false;
        self.selected = None;
        self.busy = false;
        self.query.clear();
        self.saved_draft.zeroize();
        self.draft.zeroize();
        self.form = Form::Login;
        self.history.clear();
        self.list = ListState::new(0, ListAlignment::Bottom, px(160.));
        self.status.clear();
        cx.notify();
    }

    fn accept(&mut self, session: Session, cx: &mut Context<Self>) {
        self.search.clear();
        self.clear_claim();
        self.pending = None;
        self.busy = false;
        self.status = "Local PDF search".into();
        let switched = self
            .session
            .as_ref()
            .is_none_or(|s| s.workspace.id != session.workspace.id);
        let folder_changed = self.folder != session.workspace.folder;
        if switched || folder_changed {
            self.stop_preview(cx);
            self.memory = memory::View::default();
            self.history.clear();
            self.list = ListState::new(0, ListAlignment::Bottom, px(160.));
            self.file = None;
            self.query.clear();
        }
        self.folder = session.workspace.folder.clone();
        self.session = Some(session);
        self.close_form();
        if switched {
            self.pin = None;
            self.classify = false;
            self.draft.zeroize();
            self.settings = false;
            self.memory_open = false;
        }
        self.refresh_memory(memory::Edit::Load, cx);
        cx.notify();
    }

    pub(super) fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        self.request = None;
        let Some(session) = self.session.clone() else {
            return;
        };
        let retired = match &change {
            Change::Replace(_, old, _) => Some(old.clone()),
            _ => None,
        };
        if self.remote.is_none()
            && matches!(
                change,
                Change::Assign(..) | Change::Replace(..) | Change::Revoke(_)
            )
        {
            self.cancel.stop();
            self.cancel = Cancel::default();
            self.sidebar = self.preview.is_some();
        } else {
            self.stop_preview(cx);
        }
        self.busy = true;
        self.status = "Updating workspace…".into();
        let generation = self.cancel.clone();
        let job = cx.background_spawn(async move { session.change(change) });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                if generation.check().is_err() {
                    return;
                }
                match result {
                    Ok(session) => {
                        if let Some(old) = retired {
                            cx.delete_credentials(&old).detach();
                        }
                        s.accept(session, cx)
                    }
                    Err(error) => {
                        if s.session
                            .as_ref()
                            .is_some_and(|current| current.workspace.check().is_err())
                        {
                            s.lock(cx);
                        }
                        s.busy = false;
                        s.status = error.to_string();
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn submit_form(&mut self, cx: &mut Context<Self>) {
        let input = Zeroizing::new(std::mem::take(&mut self.draft));
        match self.form {
            Form::Workspace => self.change(Change::Create(input.to_string()), cx),
            Form::Create | Form::Login => {
                let Some(install) = self.installation.clone() else {
                    return;
                };
                let create = self.form == Form::Create;
                self.busy = true;
                self.status = "Checking password…".into();
                let job = cx.background_spawn(async move { install.authenticate(create, input) });
                cx.spawn(async move |this, cx| {
                    let result = job.await;
                    let _ = this.update(cx, |s, cx| match result {
                        Ok(session) => s.accept(session, cx),
                        Err(error) => {
                            s.status = error.to_string();
                            s.busy = false;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            Form::Key(provider) => {
                if input.trim().is_empty() {
                    self.status = "Enter a key".into();
                    return;
                }
                let existing = self.session.as_ref().and_then(|s| {
                    s.workspace
                        .credentials
                        .iter()
                        .find(|(p, _)| p == provider)
                        .map(|(_, key)| key.clone())
                });
                let reference = format!("atlas://credentials/{}", uuid::Uuid::new_v4());
                let validation = cx.background_spawn(async move {
                    gateway::validate(provider, input.trim())?;
                    anyhow::Ok(input)
                });
                let generation = self.cancel.clone();
                self.busy = true;
                self.status = "Validating key with provider…".into();
                cx.spawn(async move |this, cx| {
                    let input = match validation.await {
                        Ok(input) => input,
                        Err(error) => {
                            let _ = this.update(cx, |s, cx| {
                                if generation.check().is_ok() {
                                    s.busy = false;
                                    s.status = error.to_string();
                                    cx.notify();
                                }
                            });
                            return;
                        }
                    };
                    if generation.check().is_err() {
                        return;
                    }
                    let Ok(save) = cx.update(|cx| {
                        cx.write_credentials(&reference, provider, input.trim().as_bytes())
                    }) else {
                        return;
                    };
                    drop(input);
                    let result = save.await;
                    let _ = this.update(cx, |s, cx| {
                        if generation.check().is_err() {
                            if result.is_ok() {
                                cx.delete_credentials(&reference).detach();
                            }
                            return;
                        }
                        if result.is_ok() {
                            let change = match existing {
                                Some(old) => Change::Replace(provider, old, reference),
                                None => Change::Assign(provider, reference),
                            };
                            s.change(change, cx);
                        } else {
                            s.busy = false;
                            s.status =
                                "Could not save key. Unlock the system keychain and retry.".into();
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Form::Chat => {}
        }
    }

    pub(super) fn form_value(&self) -> String {
        if !self.draft.is_empty() {
            return if self.form == Form::Workspace {
                self.draft.clone()
            } else {
                "•".repeat(self.draft.chars().count())
            };
        }
        match self.form {
            Form::Key(provider) => format!("Paste your {provider} key · Escape to cancel"),
            Form::Workspace => "Workspace name · Escape to cancel".into(),
            Form::Create => "Choose a password · 8 or more characters".into(),
            _ => "Password".into(),
        }
    }

    pub(super) fn account_view(&mut self, cx: &mut Context<Self>) -> Div {
        let label = if self.form == Form::Create {
            "Create account"
        } else {
            "Log in"
        };
        let mut panel = column()
            .w(px(420.))
            .p_6()
            .rounded_lg()
            .bg(white())
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::BOLD)
                    .child("Atlas"),
            )
            .child("Local account")
            .child(
                div()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(TEAL))
                    .overflow_hidden()
                    .child(self.form_value()),
            )
            .child(div().text_sm().child(self.status.clone()));
        if !self.busy {
            panel = panel.child(self.button(label, Action::Submit, cx));
        }
        column()
            .size_full()
            .items_center()
            .justify_center()
            .bg(rgb(PAPER))
            .text_color(rgb(INK))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(panel)
    }

    pub(super) fn settings_view(&mut self, cx: &mut Context<Self>) -> Div {
        let mut panel = column()
            .p_3()
            .bg(rgb(PAPER))
            .rounded_md()
            .child(row().child(self.button("New workspace", Action::NewSpace, cx)));
        if let Some(folder) = &self.folder {
            panel = panel.child(row().child(folder.display().to_string()).child(self.button(
                "Revoke folder",
                Action::RevokeFolder,
                cx,
            )));
        }
        let mut keys = row().flex_wrap();
        for (provider, action) in
            PROVIDERS
                .into_iter()
                .zip([Action::OpenAI, Action::Anthropic, Action::OpenRouter])
        {
            let workspace = &self.session.as_ref().unwrap().workspace;
            let verb = if workspace.credentials.iter().any(|(p, _)| p == provider) {
                "Revoke"
            } else if workspace.saved.iter().any(|(p, _)| p == provider) {
                "Assign saved"
            } else {
                "Add"
            };
            keys = keys.child(self.button(format!("{verb} {provider} key"), action, cx));
            if verb == "Revoke" {
                let replace = match action {
                    Action::OpenAI => Action::ReplaceOpenAI,
                    Action::Anthropic => Action::ReplaceAnthropic,
                    _ => Action::ReplaceOpenRouter,
                };
                keys = keys.child(self.button(
                    format!("Replace {provider} in all assigned workspaces"),
                    replace,
                    cx,
                ));
            }
        }
        panel.child(keys)
    }
}
