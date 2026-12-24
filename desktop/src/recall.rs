use super::*;
use memory::Edit;

impl Desktop {
    pub(super) fn refresh_memory(&mut self, edit: Edit, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        self.busy = true;
        self.reset_review();
        self.request = None;
        let workspace = session.workspace;
        let worker = workspace.clone();
        let source = matches!(edit, Edit::Source(_));
        let clear_draft = matches!(edit, Edit::New(_) | Edit::Remember(_) | Edit::Correct(..));
        let job = cx.background_spawn(async move { memory::apply(&worker, edit, memory::now()) });
        cx.spawn(async move |this,cx|{
            let result=job.await;
            let _=this.update(cx,|s,cx|{
                if workspace.check().is_err(){return;}
                s.busy=false;
                match result{
                    Ok(mut view)=>{
                        if clear_draft{s.draft.zeroize();}
                        if s.memory.thread==view.thread && !source {
                            // Anchor local searches to the number of subsequent saved messages.
                            for (after,entry) in s.history.drain(..).rev().enumerate(){
                                if matches!(entry.0.as_str(),"PDF find"|"PDF match"){
                                    let position=view.history.len().saturating_sub(after);
                                    view.history.insert(position,entry);
                                }
                            }
                        }
                        s.history=std::mem::take(&mut view.history);
                        s.list=ListState::new(s.history.len(),ListAlignment::Bottom,px(160.));
                        if s.history.is_empty(){
                            s.message("Atlas","Choose a folder and select a PDF, or open Memory to save a note and review previous discussions.".into());
                        }
                        s.memory_index=0;
                        s.memory=view;
                        if !source && !s.memory.paused && !s.memory.private {
                            s.decision_job(decision::Command::Check,cx);
                        }
                        s.status=if source{"Original transcript · use Memory to return"}else if s.memory.private{"Private chat · excluded from memory"}else{"Ready"}.into();
                    }
                    Err(error)=>{
                        s.status=format!("Memory unavailable: {error}");
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn memory_action(&mut self, action: Action, cx: &mut Context<Self>) {
        use crate::Action::*;
        if self.archive.is_some() {
            self.stop_preview(cx);
        }
        self.request = None;
        if action == Memory {
            self.close_form();
            self.settings = false;
            self.memory_open = !self.memory_open;
            self.refresh_memory(Edit::Load, cx);
            return;
        }
        let current = self.memory.items.get(self.memory_index);
        let edit = match action {
            NewChat | PrivateChat => {
                self.stop_preview(cx);
                self.file = None;
                self.query.clear();
                self.memory_open = false;
                Edit::New(action == PrivateChat)
            }
            PauseMemory => Edit::Pause,
            Retained => Edit::Retained,
            Note => Edit::Remember(self.draft.clone()),
            Clear => Edit::Clear,
            NextItem => {
                self.memory_index = (self.memory_index + 1) % self.memory.items.len().max(1);
                return;
            }
            _ => {
                let Some(item) = current else { return };
                let id = item.id.clone();
                match action {
                    EditNote => Edit::Correct(id, self.draft.clone()),
                    PinNote => Edit::Pin(id),
                    Forget => Edit::Forget(id),
                    DeleteTurn => Edit::Delete(id),
                    SourceTurn => {
                        self.memory_open = false;
                        Edit::Source(id)
                    }
                    _ => return,
                }
            }
        };
        self.refresh_memory(edit, cx);
    }

    pub(super) fn memory_panel(&mut self, cx: &mut Context<Self>) -> Div {
        use crate::Action::*;
        let mut controls = row()
            .flex_wrap()
            .child(self.button("New chat", NewChat, cx))
            .child(self.button("Private chat", PrivateChat, cx))
            .child(self.button(
                if self.memory.paused {
                    "Resume"
                } else {
                    "Pause"
                },
                PauseMemory,
                cx,
            ));
        controls = controls.child(self.button("Retained transcripts", Retained, cx));
        if let Some(item) = self
            .memory
            .items
            .get(self.memory_index)
            .filter(|i| i.label.is_empty())
        {
            return controls
                .child(format!("Turn {}", item.id))
                .child(self.button("Next", NextItem, cx))
                .child(self.button("Original", SourceTurn, cx))
                .child(self.button("Delete turn", DeleteTurn, cx));
        }
        if self.memory.paused || self.memory.private {
            return controls;
        }
        controls = controls
            .child(self.button("Save draft as note", Note, cx))
            .child(self.button("Find draft in chats", FindChats, cx));
        let mut panel = column().p_2().bg(rgb(PAPER)).child(controls);
        if let Some(item) = self.memory.items.get(self.memory_index).cloned() {
            let mut actions = row()
                .flex_wrap()
                .child(self.button("Next", NextItem, cx))
                .child(self.button("Original", SourceTurn, cx));
            if item.note {
                actions = actions
                    .child(self.button(if item.pinned { "Unpin" } else { "Pin" }, PinNote, cx))
                    .child(self.button("Replace with draft", EditNote, cx));
            }
            actions = actions
                .child(self.button("Forget", Forget, cx))
                .child(self.button("Clear memory", Clear, cx))
                .child(self.button("Delete turn", DeleteTurn, cx));
            panel =
                panel
                    .child(
                        div()
                            .id("memory-source")
                            .max_h(px(100.))
                            .overflow_y_scroll()
                            .child(item.label),
                    )
                    .child(actions)
                    .child(div().text_sm().child(
                        "Forget and Clear keep transcripts. Delete turn removes the original.",
                    ));
        }
        panel
    }
}
