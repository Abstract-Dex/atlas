//! The Chat tab: conversations, questions, and replies streamed over SSE.
//!
//! Asking a question stores it with a pending reply and returns the
//! conversation page, which opens the turn's stream. The first stream to
//! claim the turn runs the Harness; a finished turn replays its answer.
//! "Ask about this document" starts a conversation scoped to one document,
//! and a scoped conversation names its documents in its header.

use std::convert::Infallible;

use askama::Template;
use axum::{
    Form, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{
        Html, IntoResponse, Redirect, Response,
        sse::{Event, Sse},
    },
    routing::{get, post},
};
use futures::{Stream, StreamExt, stream};
use serde::Deserialize;
use uuid::Uuid;

use super::{WebError, workspaces::InWorkspace};
use crate::{
    app::App,
    conversations::{self, Conversation, Message, Owner},
    documents,
    evidence::{self, Evidence},
    harness,
    ledger::{self, TurnLabel},
    trace::{self, Step},
};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/chat", get(index).post(start))
        .route("/chat/{id}", get(show))
        .route("/chat/{id}/messages", post(ask))
        .route("/chat/turns/{id}/stream", get(stream_turn))
        .route("/documents/{id}/ask", post(ask_about))
}

impl InWorkspace {
    fn owner(&self) -> Owner {
        Owner { workspace_id: self.workspace.id, user_id: self.user.id }
    }
}

#[derive(Template)]
#[template(path = "chat.html")]
struct ChatPage {
    shell: InWorkspace,
    conversations: Vec<Conversation>,
    current: Option<Conversation>,
    /// The current conversation's Scope: each document's id and filename; empty for the whole workspace.
    scope: Vec<(Uuid, String)>,
    /// Each message, with its rendered reply (or a failed turn's trace) when it has ended.
    messages: Vec<(Message, Option<String>)>,
}

/// A finished reply: its trace, the answer with citation links, the evidence it cites, any warning, and its label.
#[derive(Template)]
#[template(path = "reply_body.html")]
struct ReplyBody {
    trace: Vec<Step>,
    answer: String,
    cited: Vec<Evidence>,
    warning: Option<String>,
    label: Option<TurnLabel>,
}

/// A failed turn's trace.
#[derive(Template)]
#[template(path = "trace.html")]
struct TraceList {
    trace: Vec<Step>,
}

/// One trace step, sent live as it begins and again as it ends.
#[derive(Template)]
#[template(path = "trace_step.html")]
struct StepFragment<'a> {
    step: &'a Step,
}

impl ReplyBody {
    async fn load(app: &App, workspace_id: Uuid, message: &Message) -> anyhow::Result<Self> {
        let evidence = evidence::load(&app.db, workspace_id, message.id).await?;
        Ok(Self {
            trace: trace::load(&app.db, workspace_id, message.id).await?,
            cited: harness::cited(&message.content, &evidence),
            answer: harness::render(&message.content, &evidence),
            warning: message.warning.clone(),
            label: ledger::turn_label(&app.db, workspace_id, message.id).await?,
        })
    }
}

#[derive(Deserialize)]
struct Question {
    question: String,
}

async fn index(State(app): State<App>, shell: InWorkspace) -> Result<Html<String>, WebError> {
    let conversations = conversations::list(&app.db, shell.owner()).await?;
    Ok(Html(ChatPage { shell, conversations, current: None, scope: vec![], messages: vec![] }.render()?))
}

async fn start(State(app): State<App>, shell: InWorkspace, Form(form): Form<Question>) -> Result<Response, WebError> {
    let question = form.question.trim();
    if question.is_empty() {
        return Ok(Redirect::to("/chat").into_response());
    }
    let id = conversations::create(&app.db, shell.owner(), question, None).await?;
    conversations::ask(&app.db, shell.workspace.id, id, question).await?;
    Ok(Redirect::to(&format!("/chat/{id}")).into_response())
}

async fn show(State(app): State<App>, shell: InWorkspace, Path(id): Path<Uuid>) -> Result<Response, WebError> {
    let Some(current) = conversations::get(&app.db, shell.owner(), id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let mut messages = Vec::new();
    for message in conversations::messages(&app.db, id).await? {
        let reply = match message.status.as_str() {
            "done" if message.role == "assistant" => Some(ReplyBody::load(&app, shell.workspace.id, &message).await?.render()?),
            "failed" => Some(TraceList { trace: trace::load(&app.db, shell.workspace.id, message.id).await? }.render()?),
            _ => None,
        };
        messages.push((message, reply));
    }
    let mut scope = Vec::new();
    for document_id in current.scope.iter().flatten() {
        if let Some(document) = documents::get(&app.db, shell.workspace.id, *document_id).await? {
            scope.push((document.id, document.filename));
        }
    }
    let conversations = conversations::list(&app.db, shell.owner()).await?;
    Ok(Html(ChatPage { shell, conversations, current: Some(current), scope, messages }.render()?).into_response())
}

/// "Ask about this document": a new conversation scoped to it, ready for the first question.
async fn ask_about(State(app): State<App>, shell: InWorkspace, Path(id): Path<Uuid>) -> Result<Response, WebError> {
    let Some(document) = documents::get(&app.db, shell.workspace.id, id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let title = format!("About {}", document.filename);
    let conversation = conversations::create(&app.db, shell.owner(), &title, Some(&[document.id])).await?;
    Ok(Redirect::to(&format!("/chat/{conversation}")).into_response())
}

async fn ask(
    State(app): State<App>,
    shell: InWorkspace,
    Path(id): Path<Uuid>,
    Form(form): Form<Question>,
) -> Result<Response, WebError> {
    if conversations::get(&app.db, shell.owner(), id).await?.is_none() {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let question = form.question.trim();
    if !question.is_empty() {
        conversations::ask(&app.db, shell.workspace.id, id, question).await?;
    }
    Ok(Redirect::to(&format!("/chat/{id}")).into_response())
}

/// Streams a turn: `token` events with answer fragments, then `done` with the reply label, or `failed`.
async fn stream_turn(State(app): State<App>, shell: InWorkspace, Path(id): Path<Uuid>) -> Result<Response, WebError> {
    let owner = shell.owner();
    if let Some(turn) = conversations::claim(&app.db, owner, id).await? {
        let events = harness::answer(app.clone(), turn).then(move |event| {
            let app = app.clone();
            async move { sse_event(&app, owner, id, event).await }
        });
        return Ok(Sse::new(events.map(Ok::<_, Infallible>)).into_response());
    }
    let Some(message) = conversations::turn(&app.db, owner, id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let replay: Vec<harness::Event> = match message.status.as_str() {
        "done" => vec![harness::Event::Token(message.content), harness::Event::Done],
        "failed" => vec![harness::Event::Failed(message.error.unwrap_or_default())],
        _ => vec![],
    };
    let events = stream::iter(replay).then(move |event| {
        let app = app.clone();
        async move { sse_event(&app, owner, id, event).await }
    });
    Ok(Sse::new(boxed(events).map(Ok::<_, Infallible>)).into_response())
}

fn boxed(events: impl Stream<Item = Event> + Send + 'static) -> impl Stream<Item = Event> + Send + 'static {
    Box::pin(events)
}

async fn sse_event(app: &App, owner: Owner, turn_id: Uuid, event: harness::Event) -> Event {
    match event {
        harness::Event::Token(text) => Event::default().event("token").data(text),
        harness::Event::Restart => Event::default().event("restart").data(""),
        harness::Event::Step(step) => {
            let html = StepFragment { step: &step }.render().unwrap_or_default();
            Event::default().event("step").data(serde_json::json!({ "id": step.id, "html": html }).to_string())
        }
        harness::Event::Done => {
            let html = match conversations::turn(&app.db, owner, turn_id).await {
                Ok(Some(message)) => match ReplyBody::load(app, owner.workspace_id, &message).await {
                    Ok(body) => body.render().unwrap_or_default(),
                    Err(error) => {
                        tracing::error!(error = format!("{error:#}"), "could not render a reply");
                        String::new()
                    }
                },
                _ => String::new(),
            };
            Event::default().event("done").data(html)
        }
        harness::Event::Failed(error) => Event::default().event("failed").data(error),
    }
}
