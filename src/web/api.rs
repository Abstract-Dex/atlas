//! The OpenAI-compatible API: `/v1/chat/completions`, and API-key access to `/v1/search`.
//!
//! A request runs the same Harness as the console (ADR 0003) in the key's
//! workspace. Earlier messages in the request are stored as the
//! conversation's history, so memory works as it does in the console; system
//! messages are ignored. `model` is `auto`, which routes as usual, or a pool
//! model id, which pins every call in the turn. Only the writer's tokens are
//! streamed, in OpenAI's chunk format, and the final chunk carries a
//! `citations` array; the full trace is stored with the turn. Tokens already
//! sent cannot be taken back, so if the writer retries because of invalid
//! citations, the stream sends the corrected answer after a short note.

use std::convert::Infallible;

use axum::{
    Json, Router,
    extract::{FromRequestParts, State},
    http::{StatusCode, header::AUTHORIZATION, request::Parts},
    response::{
        IntoResponse, Response,
        sse::{Event, Sse},
    },
    routing::post,
};
use futures::{StreamExt, channel::mpsc};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{WebError, workspaces::InWorkspace};
use crate::{
    api_keys,
    app::App,
    conversations::{self, Owner, Turn},
    documents, evidence, harness, monthly_cap,
    pool::Pool,
};

/// Shown in the stream before an answer the writer had to write again.
const REVISED: &str = "\n\n(Revised: the answer above cited evidence it did not have. Corrected answer:)\n\n";

pub fn routes() -> Router<App> {
    Router::new().route("/v1/chat/completions", post(completions))
}

/// An error in OpenAI's shape.
fn error(status: StatusCode, message: &str) -> Response {
    let kind = if status.is_client_error() { "invalid_request_error" } else { "server_error" };
    (status, Json(json!({ "error": { "message": message, "type": kind } }))).into_response()
}

/// The caller of an API route: an API key's workspace, or, without an `Authorization` header,
/// the signed-in user's current workspace.
pub struct Caller(pub Owner);

impl FromRequestParts<App> for Caller {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Response> {
        let Some(header) = parts.headers.get(AUTHORIZATION) else {
            let shell = InWorkspace::from_request_parts(parts, app).await?;
            return Ok(Self(shell.owner()));
        };
        let key = header.to_str().ok().and_then(|h| h.strip_prefix("Bearer ")).unwrap_or_default().trim();
        match api_keys::authenticate(&app.db, key).await {
            Ok(Some(owner)) => Ok(Self(owner)),
            Ok(None) => Err(error(StatusCode::UNAUTHORIZED, "Invalid or revoked API key.")),
            Err(failure) => Err(WebError::from(failure).into_response()),
        }
    }
}

#[derive(Deserialize)]
struct ChatRequest {
    #[serde(default = "auto")]
    model: String,
    messages: Vec<ChatMessage>,
    #[serde(default)]
    stream: bool,
}

fn auto() -> String {
    "auto".into()
}

#[derive(Deserialize)]
struct ChatMessage {
    role: String,
    #[serde(default)]
    content: Value,
}

impl ChatMessage {
    /// The message's text: a string, or the text parts of a list.
    fn text(&self) -> String {
        match &self.content {
            Value::String(text) => text.clone(),
            Value::Array(parts) => parts.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
            _ => String::new(),
        }
    }
}

async fn completions(State(app): State<App>, Caller(owner): Caller, Json(request): Json<ChatRequest>) -> Result<Response, WebError> {
    let said: Vec<&ChatMessage> = request.messages.iter().filter(|m| m.role == "user" || m.role == "assistant").collect();
    let Some((last, earlier)) = said.split_last().filter(|(last, _)| last.role == "user" && !last.text().trim().is_empty()) else {
        return Ok(error(StatusCode::BAD_REQUEST, "The last message must be a user message with text."));
    };
    let pinned = match request.model.as_str() {
        "auto" => None,
        id => match Pool::load(&app.db, owner.workspace_id).await?.pinnable(id) {
            Ok(model) => Some(model.model.id.clone()),
            Err(refused) => return Ok(error(StatusCode::BAD_REQUEST, &refused.to_string())),
        },
    };
    let question = last.text();
    let conversation = conversations::create(&app.db, owner, &question, None).await?;
    for pair in earlier.windows(2).filter(|w| w[0].role == "user" && w[1].role == "assistant") {
        conversations::record(&app.db, owner.workspace_id, conversation, &pair[0].text(), &pair[1].text()).await?;
    }
    let turn_id = conversations::ask(&app.db, owner.workspace_id, conversation, &question, pinned.as_deref()).await?;
    let Some(turn) = conversations::claim(&app.db, owner, turn_id).await? else {
        return Ok(error(StatusCode::INTERNAL_SERVER_ERROR, "The turn could not be started."));
    };
    let reply = Reply { id: format!("chatcmpl-{turn_id}"), created: chrono::Utc::now().timestamp(), model: request.model };
    if request.stream { Ok(stream(app, turn, reply)) } else { whole(app, turn, owner, reply).await }
}

/// What every chunk or reply of one request repeats.
#[derive(Clone)]
struct Reply {
    id: String,
    created: i64,
    model: String,
}

impl Reply {
    fn chunk(&self, delta: Value, finish: Option<&str>) -> Value {
        json!({ "id": self.id, "object": "chat.completion.chunk", "created": self.created, "model": self.model,
                "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }] })
    }
}

/// Streams the writer's tokens as OpenAI chunks, then a final chunk with the citations, then `[DONE]`.
fn stream(app: App, turn: Turn, reply: Reply) -> Response {
    let (tx, rx) = mpsc::unbounded::<Value>();
    tokio::spawn(async move {
        let send = |value: Value| {
            let _ = tx.unbounded_send(value);
        };
        send(reply.chunk(json!({ "role": "assistant", "content": "" }), None));
        let (workspace_id, turn_id) = (turn.workspace_id, turn.id);
        let mut events = harness::answer(app.clone(), turn);
        let mut restarted = false;
        while let Some(event) = events.next().await {
            match event {
                harness::Event::Token(text) if !restarted => send(reply.chunk(json!({ "content": text }), None)),
                harness::Event::Restart => restarted = true,
                harness::Event::Done => {
                    match answered(&app, workspace_id, turn_id).await {
                        Ok((answer, citations)) => {
                            if restarted {
                                send(reply.chunk(json!({ "content": format!("{REVISED}{answer}") }), None));
                            }
                            let mut last = reply.chunk(json!({}), Some("stop"));
                            last["citations"] = citations;
                            send(last);
                        }
                        Err(failure) => send(json!({ "error": { "message": format!("{failure:#}"), "type": "server_error" } })),
                    }
                    break;
                }
                harness::Event::Failed(message) => {
                    send(json!({ "error": { "message": message, "type": "server_error" } }));
                    break;
                }
                _ => {}
            }
        }
    });
    let events = rx.map(|value| Event::default().data(value.to_string())).chain(futures::stream::once(async { Event::default().data("[DONE]") }));
    Sse::new(events.map(Ok::<_, Infallible>)).into_response()
}

/// Runs the turn to the end and answers with one OpenAI chat completion.
async fn whole(app: App, turn: Turn, owner: Owner, reply: Reply) -> Result<Response, WebError> {
    let turn_id = turn.id;
    let mut events = harness::answer(app.clone(), turn);
    while let Some(event) = events.next().await {
        match event {
            harness::Event::Done => {
                let (answer, citations) = answered(&app, owner.workspace_id, turn_id).await?;
                return Ok(Json(json!({
                    "id": reply.id, "object": "chat.completion", "created": reply.created, "model": reply.model,
                    "choices": [{ "index": 0, "message": { "role": "assistant", "content": answer }, "finish_reason": "stop" }],
                    "citations": citations
                }))
                .into_response());
            }
            harness::Event::Failed(message) => {
                let status = if message == monthly_cap::REACHED { StatusCode::TOO_MANY_REQUESTS } else { StatusCode::INTERNAL_SERVER_ERROR };
                return Ok(error(status, &message));
            }
            _ => {}
        }
    }
    Ok(error(StatusCode::INTERNAL_SERVER_ERROR, "The turn ended without an answer."))
}

/// A finished turn's stored answer and the evidence it cites, as the `citations` array.
async fn answered(app: &App, workspace_id: Uuid, turn_id: Uuid) -> anyhow::Result<(String, Value)> {
    let answer = sqlx::query_scalar!("SELECT content FROM messages WHERE id = $1 AND workspace_id = $2", turn_id, workspace_id)
        .fetch_one(&app.db)
        .await?;
    let items = evidence::load(&app.db, workspace_id, turn_id).await?;
    let mut citations = Vec::new();
    for item in harness::cited(&answer, &items) {
        let regions = match (item.document_id, item.passage_id) {
            (Some(document), Some(passage)) => documents::passage_regions(&app.db, workspace_id, document, passage).await?.unwrap_or_default(),
            _ => Vec::new(),
        };
        citations.push(json!({
            "index": item.number, "kind": item.kind, "title": item.title, "document_id": item.document_id,
            "page": item.page, "regions": regions, "passage_id": item.passage_id, "url": item.url
        }));
    }
    Ok((answer, Value::Array(citations)))
}
