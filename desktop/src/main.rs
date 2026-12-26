mod account;
mod archive;
mod ask;
mod claim_ui;
mod claims;
mod decision;
mod document;
mod files;
mod gateway;
mod legacy;
mod local;
mod memory;
mod quotes;
mod recall;
mod remote;
mod review;
mod scan;
mod scan_ui;

use local::{Change, Installation, PROVIDERS, Session};
use zeroize::{Zeroize, Zeroizing};

use files::{Cancel, Source};
use gpui::{prelude::*, *};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

const INK: u32 = 0x182c32;
const TEAL: u32 = 0x00685c;
const MUTED: u32 = 0x51676f;
const PAPER: u32 = 0xf5f7f7;

#[derive(Clone, Copy, PartialEq)]
enum Action {
    DraftScanBook,
    ApproveScanBook,
    LoadScanBook,
    RunScanBook,
    Browse,
    NewScan,
    ResumeScan,
    PauseScan,
    NextMatch,
    OpenMatch,
    NextGap,
    FindChats,
    NextCitation,
    Archive,
    ArchiveNext,
    ArchivePrev,
    ArchivePage,
    RemotePreview,
    RemoteCopy,
    Claims,
    ClaimScan,
    ClaimApprove,
    ClaimRefuse,
    ClaimNext,
    ClaimOpen,
    BookReview,
    BookSave,
    BookRun,
    Review,
    Criteria,
    Propose,
    ConfirmDecision,
    PauseDecision,
    StopDecision,
    Acknowledge,
    CheckNow,
    DraftMessage,
    ClauseA,
    ClauseB,
    ClauseC,
    Memory,
    NewChat,
    PrivateChat,
    PauseMemory,
    Note,
    EditNote,
    NextItem,
    SourceTurn,
    PinNote,
    Forget,
    Clear,
    DeleteTurn,
    Retained,
    Route,
    Jev,
    Ask,
    Send,
    Dismiss,
    Lock,
    Settings,
    Switch,
    NewSpace,
    RevokeFolder,
    OpenAI,
    Anthropic,
    OpenRouter,
    ReplaceOpenAI,
    ReplaceAnthropic,
    ReplaceOpenRouter,
    Folder,
    Approve,
    Decline,
    File,
    Detach,
    Menu,
    Open,
    Reveal,
    Previous,
    Next,
    Narrow,
    Wide,
    Close,
    Submit,
}

#[derive(Clone, Copy, PartialEq)]
enum Form {
    Chat,
    Login,
    Create,
    Workspace,
    Key(&'static str),
}

struct Preview {
    count: u32,
    image: Arc<RenderImage>,
    caption: String,
    aspect: f32,
}

enum FileAction {
    Text(String),
    Show(Preview),
    Reveal(PathBuf),
}

struct Desktop {
    search: scan_ui::Search,
    archive: Option<archive::Transcript>,
    remote: Option<remote::Document>,
    claim: Option<claims::Plan>,
    claim_index: usize,
    claim_open: bool,
    book_review: bool,
    decision: decision::Card,
    review_cancel: Cancel,
    review_running: bool,
    review_open: bool,
    text_preview: Option<String>,
    memory: memory::View,
    memory_open: bool,
    memory_index: usize,
    request: Option<gateway::Request>,
    pin: Option<&'static str>,
    classify: bool,
    installation: Option<Arc<Installation>>,
    session: Option<Session>,
    form: Form,
    busy: bool,
    settings: bool,
    saved_draft: String,
    focus: FocusHandle,
    controls: Vec<Action>,
    selected: Option<Action>,
    history: Vec<(String, String)>,
    list: ListState,
    draft: String,
    status: String,
    folder: Option<PathBuf>,
    pending: Option<PathBuf>,
    file: Option<Source>,
    menu: bool,
    sidebar: bool,
    width: f32,
    page: u32,
    query: String,
    preview: Option<Preview>,
    cancel: Cancel,
    benchmark: bool,
}

impl Desktop {
    fn new(window: &mut Window, cx: &mut Context<Self>, bench: bool) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let history: Vec<_> = if bench {
            (0..10000)
                .map(|i| {
                    (
                        format!("Turn {}", i + 1),
                        "Compare the revised quote with the original scope and installed cost."
                            .into(),
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        if !bench {
            let job = cx.background_spawn(async { Installation::open() });
            cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |s, cx| {
                    match result {
                        Ok((install, exists)) => {
                            s.installation = Some(install);
                            s.form = if exists { Form::Login } else { Form::Create };
                            s.busy = false;
                            s.status = String::new();
                        }
                        Err(e) => s.status = e.to_string(),
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        Self {
            memory: memory::View::default(),
            remote: None,
            archive: None,
            search: scan_ui::Search::default(),
            claim: None,
            claim_index: 0,
            claim_open: false,
            book_review: false,
            decision: decision::Card::default(),
            review_cancel: Cancel::default(),
            review_running: false,
            review_open: false,
            text_preview: None,
            memory_open: false,
            memory_index: 0,
            request: None,
            pin: None,
            classify: false,
            installation: None,
            session: None,
            busy: !bench,
            settings: false,
            form: if bench { Form::Chat } else { Form::Login },
            saved_draft: String::new(),
            focus,
            controls: vec![],
            selected: None,
            list: ListState::new(history.len(), ListAlignment::Bottom, px(160.)),
            history,
            draft: String::new(),
            status: if bench {
                "Local PDF search"
            } else {
                "Opening Atlas…"
            }
            .into(),
            folder: None,
            pending: None,
            file: None,
            menu: false,
            sidebar: false,
            width: 440.,
            page: 1,
            query: String::new(),
            preview: None,
            cancel: Cancel::default(),
            benchmark: bench,
        }
    }

    fn message(&mut self, speaker: &str, text: String) {
        let end = self.history.len();
        self.history.push((speaker.into(), text));
        self.list.splice(end..end, 1);
        self.list.scroll_to(ListOffset {
            item_ix: end + 1,
            ..Default::default()
        });
    }

    fn stop_preview(&mut self, cx: &mut Context<Self>) {
        self.archive = None;
        self.remote = None;
        self.text_preview = None;
        self.request = None;
        self.cancel.stop();
        self.cancel = Cancel::default();
        if let Some(p) = self.preview.take() {
            cx.drop_image(p.image, None);
        }
        self.sidebar = false;
        self.menu = false;
    }

    fn pick(&mut self, folder: bool, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: None,
        });
        let generation = self.cancel.clone();
        cx.spawn(async move |this, cx| {
            let result = paths.await;
            let _ = this.update(cx, |s, cx| {
                if generation.check().is_err() {
                    return;
                }
                match result {
                    Ok(Ok(Some(mut paths))) if !paths.is_empty() => {
                        let path = paths.remove(0);
                        if folder {
                            s.pending = Some(path);
                        } else if let Some(root) = s.folder.clone() {
                            s.select(root, path, cx);
                        }
                    }
                    Ok(Ok(_)) => {}
                    _ => s.status = "Folder picker unavailable. Check your desktop portal.".into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select(&mut self, root: PathBuf, path: PathBuf, cx: &mut Context<Self>) {
        self.stop_preview(cx);
        self.file = None;
        self.status = "Checking file…".into();
        let token = self.cancel.clone();
        let worker = token.clone();
        let Some(session) = self.session.clone() else {
            return;
        };
        let job = cx.background_spawn(async move {
            session.workspace.authorize_read(&root)?;
            Source::select(root, &path, &worker)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                if token.check().is_err() {
                    return;
                }
                match result {
                    Ok(file) => {
                        s.file = Some(file);
                        s.page = 1;
                        s.query.clear();
                        s.load(false, cx);
                    }
                    Err(e) => s.status = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load(&mut self, reveal: bool, cx: &mut Context<Self>) {
        self.load_at(reveal, None, cx);
    }
    fn load_at(&mut self, reveal: bool, cited: Option<usize>, cx: &mut Context<Self>) {
        let Some(source) = self.file.clone() else {
            return;
        };
        let transcript = self.archive.take();
        self.stop_preview(cx);
        if !reveal {
            self.archive = transcript;
        }
        self.sidebar = !reveal;
        self.status = "Checking version…".into();
        let token = self.cancel.clone();
        let worker = token.clone();
        let number = self.page;
        let query = self.query.clone();
        let start = Instant::now();
        let session = self.session.clone();
        let fixture = self.benchmark;
        let job = cx.background_spawn(async move {
            if let Some(session) = session {
                session.workspace.authorize_read(&source.root)?;
            } else {
                anyhow::ensure!(fixture && !reveal, "Log in to read files");
            }
            if reveal {
                return source
                    .checked(std::io::sink(), &worker)
                    .map(FileAction::Reveal);
            }
            if let Some(unit) = document::Unit::for_path(&source.relative) {
                return Ok(FileAction::Text(unit.preview(&source, cited, &worker)?));
            }
            let page = files::page_at(&source, number, &query, cited, &worker)?;
            let caption = if let Some(i) = page.highlighted {
                page.lines[i].text.clone()
            } else if query.is_empty() {
                format!("{} lines of text", page.lines.len())
            } else {
                "No matching line on this page".into()
            };
            let mut pixels = page.pixels;
            let aspect = pixels.height() as f32 / pixels.width() as f32;
            for p in pixels.pixels_mut() {
                p.0.swap(0, 2);
            }
            let image = Arc::new(RenderImage::new([image::Frame::new(pixels)]));
            Ok(FileAction::Show(Preview {
                count: page.count,
                image,
                caption,
                aspect,
            }))
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |s, cx| {
                if token.check().is_err() {
                    return;
                }
                match result {
                    Ok(FileAction::Text(text)) => {
                        s.text_preview = Some(text);
                        s.status = "Text preview".into();
                    }
                    Ok(FileAction::Show(preview)) => {
                        if s.benchmark {
                            eprintln!("preview_ready_ms={}", start.elapsed().as_millis());
                        }
                        s.status = format!("Page {number}");
                        if !s.query.is_empty() {
                            s.message("PDF match", format!("Page {number} · {}", preview.caption));
                        }
                        s.preview = Some(preview);
                    }
                    Ok(FileAction::Reveal(path)) => {
                        cx.reveal_path(&path);
                        s.status = "Requested file manager".into();
                    }
                    Err(e) => s.status = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn act(&mut self, action: Action, cx: &mut Context<Self>) {
        use crate::Action::*;
        if self.busy && action != Lock {
            return;
        }
        self.selected = None;
        match action {
            DraftScanBook | ApproveScanBook | LoadScanBook | RunScanBook | Browse | NewScan
            | ResumeScan | PauseScan | NextMatch | OpenMatch | NextGap => {
                self.folder_search(action, cx)
            }
            FindChats | NextCitation | Archive | ArchiveNext | ArchivePrev | ArchivePage => {
                self.archive_action(action, cx)
            }
            RemotePreview | RemoteCopy => self.remote_action(action == RemoteCopy, cx),
            Claims | ClaimScan | ClaimApprove | ClaimRefuse | ClaimNext | ClaimOpen
            | BookReview | BookSave | BookRun => self.claim_action(action, cx),
            Review | Criteria | Propose | ConfirmDecision | PauseDecision | StopDecision
            | Acknowledge | CheckNow | DraftMessage | ClauseA | ClauseB | ClauseC => {
                self.review_action(action, cx)
            }
            Memory | NewChat | PrivateChat | PauseMemory | Note | EditNote | NextItem
            | SourceTurn | PinNote | Forget | Clear | DeleteTurn | Retained => {
                self.memory_action(action, cx)
            }
            Route => {
                self.request = None;
                self.pin = match self.pin {
                    None => Some(PROVIDERS[0]),
                    Some("OpenAI") => Some(PROVIDERS[1]),
                    Some("Anthropic") => Some(PROVIDERS[2]),
                    _ => None,
                };
            }
            Jev => {
                self.request = None;
                self.classify = !self.classify;
            }
            Ask => self.prepare_question(cx),
            Send => self.ask(cx),
            Dismiss => self.request = None,
            Lock => self.lock(cx),
            Settings => {
                self.settings = !self.settings;
                self.close_form();
            }
            Switch => {
                if let Some(s) = &self.session {
                    let i = s
                        .spaces
                        .iter()
                        .position(|(id, _)| id == &s.workspace.id)
                        .unwrap_or(0);
                    self.change(
                        Change::Switch(s.spaces[(i + 1) % s.spaces.len()].0.clone()),
                        cx,
                    );
                }
            }
            NewSpace => self.edit(Form::Workspace),
            ReplaceOpenAI => self.edit(Form::Key("OpenAI")),
            ReplaceAnthropic => self.edit(Form::Key("Anthropic")),
            ReplaceOpenRouter => self.edit(Form::Key("OpenRouter")),
            RevokeFolder => self.change(Change::Folder(None), cx),
            OpenAI | Anthropic | OpenRouter => {
                let provider = match action {
                    OpenAI => PROVIDERS[0],
                    Anthropic => PROVIDERS[1],
                    _ => PROVIDERS[2],
                };
                if let Some(s) = &self.session {
                    if s.workspace.credentials.iter().any(|(p, _)| p == provider) {
                        self.change(Change::Revoke(provider), cx);
                    } else if let Some((_, key)) =
                        s.workspace.saved.iter().find(|(p, _)| p == provider)
                    {
                        self.change(Change::Assign(provider, key.clone()), cx);
                    } else {
                        self.edit(Form::Key(provider));
                    }
                }
            }
            Folder => self.pick(true, cx),
            Approve => {
                if let Some(path) = self.pending.take() {
                    self.change(Change::Folder(Some(path)), cx);
                }
            }
            Decline => self.pending = None,
            File => self.pick(false, cx),
            Detach => {
                self.stop_preview(cx);
                self.file = None;
                self.query.clear();
                self.status = "File detached".into();
            }
            Menu => self.menu = !self.menu,
            Open => self.load(false, cx),
            Reveal => self.load(true, cx),
            Close => {
                self.stop_preview(cx);
                self.status = "Preview closed".into();
            }
            Previous | Next => {
                self.page = if action == Next {
                    self.page.saturating_add(1)
                } else {
                    self.page.saturating_sub(1).max(1)
                };
                self.load(false, cx);
            }
            Narrow => self.width = (self.width - 60.).max(380.),
            Wide => self.width = (self.width + 60.).min(620.),
            Submit if self.form != Form::Chat => self.submit_form(cx),
            Submit => {
                if !self.pdf_selected() {
                    self.prepare_question(cx);
                    cx.notify();
                    return;
                }
                self.query = std::mem::take(&mut self.draft);
                self.message("PDF find", self.query.clone());
                self.load(false, cx);
            }
        }
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        if key.modifiers.control && key.key == "l" && self.session.is_some() {
            self.lock(cx);
            cx.notify();
            return;
        }
        if self.busy {
            return;
        }
        if self.benchmark {
            let start = Instant::now();
            window.on_next_frame(move |_, _| {
                eprintln!("key_next_frame_us={}", start.elapsed().as_micros())
            });
        }
        match key.key.as_str() {
            "tab" => {
                let n = self.controls.len() + 1;
                let current = self
                    .controls
                    .iter()
                    .position(|a| Some(*a) == self.selected)
                    .unwrap_or(n - 1);
                let next = if key.modifiers.shift {
                    (current + n - 1) % n
                } else {
                    (current + 1) % n
                };
                self.selected = self.controls.get(next).copied();
            }
            "escape" => {
                self.selected = None;
                if self.request.is_some() {
                    self.request = None;
                } else if self.form != Form::Chat {
                    self.close_form();
                } else if self.pending.is_some() {
                    self.pending = None;
                } else if self.menu {
                    self.menu = false;
                } else {
                    self.act(Action::Close, cx);
                }
            }
            "enter" => self.act(
                self.selected
                    .filter(|a| self.controls.contains(a))
                    .unwrap_or(Action::Submit),
                cx,
            ),
            "pageup" => self.list.scroll_by(px(-360.)),
            "pagedown" => self.list.scroll_by(px(360.)),
            "home" => self.list.scroll_to(ListOffset::default()),
            "end" => self.list.scroll_to(ListOffset {
                item_ix: self.history.len(),
                ..Default::default()
            }),
            "backspace" => {
                self.draft.pop();
            }
            "v" if key.modifiers.secondary() => {
                if let Some(value) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.draft.extend(value.chars().take(8192));
                }
            }
            _ if !key.modifiers.control && !key.modifiers.platform => {
                if let Some(text) = &key.key_char {
                    self.selected = None;
                    self.draft.extend(text.chars().filter(|c| !c.is_control()));
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn button(
        &mut self,
        label: impl Into<SharedString>,
        action: Action,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.controls.push(action);
        let primary = matches!(action, Action::Approve | Action::Submit);
        div()
            .id(("control", action as usize))
            .cursor_pointer()
            .rounded_md()
            .text_sm()
            .px_3()
            .py_2()
            .border_2()
            .border_color(rgb(if self.selected == Some(action) {
                0xcb7713
            } else if primary {
                TEAL
            } else {
                0xe0e6e6
            }))
            .bg(rgb(if primary { TEAL } else { 0xffffff }))
            .text_color(rgb(if primary { 0xffffff } else { INK }))
            .hover(|s| s.border_color(rgb(0x23a999)))
            .child(label.into())
            .on_click(cx.listener(move |s, _, _, cx| s.act(action, cx)))
            .into_any_element()
    }
}

fn row() -> Div {
    div().flex().items_center().gap_2()
}
fn column() -> Div {
    div().flex().flex_col().gap_3().min_w_0().min_h_0()
}

impl Render for Desktop {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::Action::*;
        self.controls.clear();
        if !self.benchmark && self.session.is_none() {
            return self.account_view(cx);
        }
        let view = cx.entity();
        let chat = list(self.list.clone(), move |i, _, cx| {
            let (speaker, text) = &view.read(cx).history[i];
            column()
                .px_4()
                .py_3()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(TEAL))
                        .child(speaker.clone()),
                )
                .child(text.clone())
                .into_any_element()
        })
        .flex_1()
        .min_h_0();
        let mut toolbar = row()
            .flex_wrap()
            .child(self.button("Choose folder", Folder, cx));
        if self.folder.is_some() {
            toolbar = toolbar.child(self.button("Select PDF, TXT or DOCX", File, cx));
        }
        if let Some(file) = &self.file {
            toolbar =
                toolbar.child(self.button(format!("{}  ▾", file.relative.display()), Menu, cx));
        }
        let mut body = column().flex_1().h_full().p_5().bg(white());
        if let Some(s) = &self.session {
            let name = s.workspace.name.clone();
            let multiple = s.spaces.len() > 1;
            let mut bar = row()
                .child(div().text_lg().child(name))
                .flex_wrap()
                .child(self.button("Settings", Settings, cx))
                .child(self.button(
                    if self.memory.private {
                        "Private"
                    } else if self.memory.paused {
                        "Memory paused"
                    } else {
                        "Memory"
                    },
                    Memory,
                    cx,
                ));
            if multiple {
                bar = bar.child(self.button("Switch workspace", Switch, cx));
            }
            if self.form == Form::Chat
                && (!self.decision.source.is_empty() || self.decision.error.is_some())
            {
                let label = if self.decision.notice {
                    "Review change"
                } else if self.decision.baseline.is_some() {
                    "Tracked decision"
                } else {
                    "Keep this decision up to date"
                };
                bar = bar.child(self.button(label, Review, cx));
                if self.review_open {
                    body = body.child(self.review_panel(cx));
                }
            }
            if self.form == Form::Chat {
                if self.folder.is_some() {
                    bar = bar.child(self.button("Search folder", Browse, cx));
                    if self.search.open {
                        body = body.child(self.search_panel(cx));
                    }
                }
                bar = bar.child(self.button("Claims", Claims, cx));
                if self.claim_open {
                    body = body.child(self.claim_panel(cx));
                }
            }
            body = body.child(bar.child(self.button("Lock", Lock, cx)));
            if self.settings {
                body = body.child(self.settings_view(cx));
                if self.form == Form::Chat {
                    let id = self.session.as_ref().unwrap().workspace.id.clone();
                    body = body.child(
                        row()
                            .flex_wrap()
                            .child(format!(
                                "SSH atlas-{id} · enter document ID and position in draft"
                            ))
                            .child(self.button("Preview remote", RemotePreview, cx))
                            .child(self.button("Imported chats", Archive, cx)),
                    );
                }
            }
            if self.memory_open && self.form == Form::Chat {
                body = body.child(self.memory_panel(cx));
            }
            if self.form == Form::Chat {
                let mut routing = row().flex_wrap().child(self.button(
                    self.pin.unwrap_or("Auto · Balanced"),
                    Route,
                    cx,
                ));
                if self.pin.is_none() {
                    routing = routing.child(self.button(
                        if self.classify { "Jev on" } else { "Jev off" },
                        Jev,
                        cx,
                    ));
                }
                body = body.child(routing.child(self.button(
                    if self.pdf_selected() {
                        "Ask about page"
                    } else if self.file.is_some() {
                        "Ask about document"
                    } else {
                        "Ask"
                    },
                    Ask,
                    cx,
                )));
            }
            if let Some(request) = &self.request {
                let mut info = format!(
                    "{} · Send “{}”{} to one of {}? {}",
                    request.workspace.name,
                    request.question,
                    request
                        .file
                        .as_ref()
                        .map(|f| if document::Unit::for_path(&f.relative).is_some() {
                            format!(" and all extracted text from {}", f.relative.display())
                        } else {
                            format!(" and page {} of {}", request.page, f.relative.display())
                        })
                        .unwrap_or_default(),
                    request.approved_pool().join(", "),
                    if request.classify {
                        "OpenRouter Jev also receives up to 2,000 question characters."
                    } else {
                        ""
                    }
                );
                if !request.context.is_empty() {
                    info.push_str("\nIncluded context:\n");
                    info.push_str(&request.context);
                }
                body = body.child(
                    column()
                        .p_2()
                        .bg(rgb(0xfdf3d8))
                        .child(
                            div()
                                .id("disclosure")
                                .max_h(px(108.))
                                .overflow_y_scroll()
                                .child(info),
                        )
                        .child(
                            row()
                                .child(self.button("Send once", Send, cx))
                                .child(self.button("Cancel", Dismiss, cx)),
                        ),
                );
            }
        }
        body = body.child(
            row()
                .justify_between()
                .child(div().text_xl().font_weight(FontWeight::BOLD).child("Atlas"))
                .child(toolbar),
        );
        if self.menu {
            body = body.child(
                row()
                    .justify_end()
                    .child(self.button("Open in Atlas", Open, cx))
                    .child(self.button("Show in file manager", Reveal, cx))
                    .child(self.button("Detach", Detach, cx)),
            );
        }
        if let Some(path) = &self.pending {
            body = body.child(
                column()
                    .bg(rgb(0xfdf3d8))
                    .p_3()
                    .rounded_md()
                    .child(format!(
                        "Allow {} to read {} until revoked?",
                        self.session
                            .as_ref()
                            .map(|s| s.workspace.name.as_str())
                            .unwrap_or("Atlas"),
                        path.display()
                    ))
                    .child(
                        row()
                            .child(self.button("Allow read", Approve, cx))
                            .child(self.button("Decline", Decline, cx)),
                    ),
            );
        }
        let value = if self.form != Form::Chat {
            self.form_value()
        } else if self.draft.is_empty() && !self.pdf_selected() {
            "Ask Atlas or write a note".into()
        } else if self.draft.is_empty() {
            "Find a phrase on this page".into()
        } else {
            self.draft.clone()
        };
        body = body
            .child(chat)
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(self.status.clone()),
            )
            .child(
                row()
                    .p_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(if self.selected.is_none() {
                        TEAL
                    } else {
                        0xdde3e3
                    }))
                    .child(
                        div()
                            .id("draft")
                            .flex_1()
                            .min_w_0()
                            .max_h(px(128.))
                            .overflow_y_scroll()
                            .px_2()
                            .text_color(rgb(if self.draft.is_empty() { MUTED } else { INK }))
                            .child(value)
                            .on_click(cx.listener(|s, _, _, cx| {
                                s.selected = None;
                                cx.notify();
                            })),
                    )
                    .child(self.button(
                        match self.form {
                            Form::Key(_) => "Save key",
                            Form::Workspace => "Create workspace",
                            Form::Chat if self.file.is_none() => "Ask",
                            Form::Chat if !self.pdf_selected() => "Ask about document",
                            _ => "Find",
                        },
                        Submit,
                        cx,
                    )),
            );
        let mut root = row()
            .size_full()
            .gap_0()
            .bg(rgb(PAPER))
            .text_color(rgb(INK))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(body);
        if self.sidebar {
            let mut navigation = row()
                .child(self.button("−", Narrow, cx))
                .child(self.button("+", Wide, cx));
            if self.preview.is_some() && self.page > 1 {
                navigation = navigation.child(self.button("Previous", Previous, cx));
            }
            if self.preview.as_ref().is_some_and(|p| self.page < p.count) {
                navigation = navigation.child(self.button("Next", Next, cx));
            }
            let mut side = column()
                .w(px(self.width))
                .h_full()
                .p_3()
                .child(navigation.child(self.button("Close", Close, cx)));
            if let (Some(remote), Some(folder)) = (&self.remote, &self.folder) {
                let label = format!(
                    "Save a local copy · {}",
                    folder.join(remote.name()).display()
                );
                side = side.child(self.button(label, RemoteCopy, cx));
            }
            if let Some(view) = &self.archive {
                let text = view.text.clone();
                let selected = view.selected_label();
                let more = view.multiple_citations();
                let mut buttons = row()
                    .flex_wrap()
                    .child(self.button("Previous message", ArchivePrev, cx))
                    .child(self.button("Next message", ArchiveNext, cx));
                if more {
                    buttons = buttons.child(self.button("Next citation", NextCitation, cx));
                }
                if let Some(label) = selected {
                    buttons = buttons.child(self.button(label, ArchivePage, cx));
                }
                let mut message = div().id("archive").overflow_y_scroll().child(text);
                if self.file.is_some() {
                    message = message.max_h(px(145.));
                }
                side = side.child(buttons).child(message);
            }
            if let Some(text) = &self.text_preview {
                side = side.child(
                    div()
                        .id("text-preview")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(text.clone()),
                );
            }
            if let Some(p) = &self.preview {
                side = side
                    .child(
                        div()
                            .text_sm()
                            .child(format!("Page {} of {} · {}", self.page, p.count, p.caption)),
                    )
                    .child(
                        div().id("page").flex_1().overflow_y_scroll().child(
                            img(p.image.clone())
                                .w_full()
                                .h(px((self.width - 24.) * p.aspect)),
                        ),
                    );
            }
            root = root.child(side);
        }
        root
    }
}

#[cfg(test)]
fn test_dir() -> std::io::Result<tempfile::TempDir> {
    // macOS normally puts TMPDIR under /var, a symlink to /private/var.
    tempfile::tempdir_in(std::env::temp_dir().canonicalize()?)
}

fn main() {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    if arguments
        .first()
        .is_some_and(|cmd| cmd.ends_with("-legacy"))
    {
        if let Err(error) = legacy::run(&arguments) {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return;
    }
    let start = Instant::now();
    let mut args = std::env::args().skip(1);
    let bench = args.next().as_deref() == Some("--benchmark");
    let path = args.next().map(PathBuf::from);
    let page = args.next().and_then(|n| n.parse().ok()).unwrap_or(1);
    Application::new().run(move |cx| {
        let bounds = Bounds::centered(None, size(px(1080.), px(700.)), cx);
        cx.on_window_closed(|cx| cx.quit()).detach();
        cx.open_window(
            WindowOptions {
                titlebar: Some(TitlebarOptions {
                    title: Some("Atlas".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    let mut app = Desktop::new(window, cx, bench);
                    if bench {
                        window.on_next_frame(move |_, _| {
                            eprintln!("first_frame_ms={}", start.elapsed().as_millis())
                        });
                        app.message("Stream fixture", String::new());
                        // Exercise the same key handler during streaming. The callback
                        // measures dispatch to next frame, not physical display latency.
                        cx.spawn_in(window, async move |this, cx| {
                            for key in ["pageup", "pagedown", "tab", "shift-tab"]
                                .into_iter()
                                .cycle()
                                .take(80)
                            {
                                Timer::after(Duration::from_millis(60)).await;
                                let event = KeyDownEvent {
                                    keystroke: Keystroke::parse(key).expect("benchmark key"),
                                    is_held: false,
                                };
                                if cx
                                    .update(|window, cx| {
                                        let _ = this.update(cx, |s, cx| s.key(&event, window, cx));
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        })
                        .detach();
                        cx.spawn(async move |this, cx| {
                            for _ in 0..250 {
                                Timer::after(Duration::from_millis(32)).await;
                                if this
                                    .update(cx, |s, cx| {
                                        s.history[10000].1.push_str("Rechecking evidence. ");
                                        s.list.splice(10000..10001, 1);
                                        cx.notify();
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        })
                        .detach();
                        if let Some(path) = path {
                            let job = cx.background_spawn(async move {
                                Source::select(
                                    path.parent().map(PathBuf::from).unwrap_or_default(),
                                    &path,
                                    &Cancel::default(),
                                )
                            });
                            cx.spawn(async move |this, cx| {
                                let result = job.await;
                                let _ = this.update(cx, |s, cx| match result {
                                    Ok(file) => {
                                        s.file = Some(file);
                                        s.page = page;
                                        s.query = "eastern plots".into();
                                        s.load(false, cx);
                                    }
                                    Err(e) => eprintln!("{e}"),
                                });
                            })
                            .detach();
                        }
                    }
                    app
                })
            },
        )
        .expect("Open the Atlas window");
        cx.activate(true);
    });
}
