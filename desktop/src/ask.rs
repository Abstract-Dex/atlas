use super::*;
use gateway::{Keys, Request};

impl Desktop {
    pub(super) fn prepare_question(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        self.request = None;
        self.busy = true;
        let workspace = session.workspace;
        let worker = workspace.clone();
        let job = cx.background_spawn(async move {
            memory::apply(&worker, memory::Edit::Load, memory::now())
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                if workspace.check().is_err() {
                    return;
                }
                s.busy = false;
                match result {
                    Ok(view) => s.prepare_with(&view),
                    Err(error) => s.status = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn prepare_with(&mut self, view: &memory::View) {
        let Some(session) = &self.session else {
            return;
        };
        self.request = None;
        if self.draft.trim().is_empty() || self.draft.len() > 8192 {
            self.status = "Enter a question of up to 8,192 bytes".into();
            return;
        }
        let (context, sources) = view.recall(&self.draft);
        let request = Request {
            task: uuid::Uuid::new_v4().to_string(),
            workspace: session.workspace.clone(),
            file: self
                .file
                .clone()
                .filter(|f| f.relative.extension().is_none_or(|ext| ext != "txt")),
            page: self.page,
            question: self.draft.clone(),
            context,
            sources,
            revision: view.revision,
            pin: self.pin,
            classify: self.classify
                && self.pin.is_none()
                && session
                    .workspace
                    .credentials
                    .iter()
                    .any(|(p, _)| p == "OpenRouter"),
        };
        if request.approved_pool().is_empty() {
            self.status = "Assign the requested provider in Settings or choose Auto".into();
            return;
        }
        self.request = Some(request);
        self.status = "Estimated caps · $1 per question · $10 per month".into();
    }

    pub(super) fn ask(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.request.take() else {
            return;
        };
        if request.question != self.draft || request.workspace.check().is_err() {
            self.status = "The request changed. Review it again.".into();
            return;
        }
        self.stop_preview(cx);
        self.busy = true;
        self.status = "Checking evidence and provider access…".into();
        let cancel = self.cancel.clone();
        let allowed = request.approved_pool();
        let reads: Vec<_> = request
            .workspace
            .credentials
            .iter()
            .filter(|(name, _)| allowed.contains(&name.as_str()))
            .map(|(provider, id)| (provider.clone(), cx.read_credentials(id)))
            .collect();
        cx.spawn(async move |this, cx| {
            let mut keys = Keys::new();
            for (provider, read) in reads {
                if let Ok(Some((saved, value))) = read.await
                    && saved == provider
                {
                    keys.insert(provider, Zeroizing::new(value));
                }
            }
            if cancel.check().is_err() {
                return;
            }
            let worker = cancel.clone();
            let answer = cx
                .background_spawn(async move { request.run(keys, &worker) })
                .await;
            let _ = this.update(cx, |s, cx| {
                if cancel.check().is_err() {
                    return;
                }
                s.busy = false;
                match answer {
                    Ok(reply) => {
                        let question = std::mem::take(&mut s.draft);
                        s.message("You", question);
                        s.message(&reply.trace, reply.text);
                        s.query.clear();
                        s.load_at(false, reply.highlight, cx);
                        s.refresh_memory(memory::Edit::Load, cx);
                    }
                    Err(error) => s.status = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }
}
