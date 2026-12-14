//! OpenRouter stubbed at the HTTP boundary: key checks, the catalog, and
//! scripted chat completions, streamed or whole, with usage and cost. The
//! same server plays Brave Search and the web pages its results point at.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};

use crate::support::VALID_KEY;

/// What the stub answers to one chat completion.
#[derive(Clone, Debug)]
pub enum Reply {
    Text(String),
    /// A call of one tool, with its JSON arguments.
    ToolCall(&'static str, Value),
    /// An HTTP error from the provider.
    Error(u16),
}

/// What the stub's Jev answers to one decision request.
#[derive(Clone, Debug)]
pub enum JevReply {
    /// A task type and a difficulty level index from 0 (trivial) to 4 (very hard).
    Answer(&'static str, f64),
    /// Jev fails.
    Error,
}

/// What Jev's routing decision costs in the stub.
pub const JEV_COST: f64 = 0.000002;

/// Tokens and cost every stubbed completion reports.
pub const PROMPT_TOKENS: i64 = 12;
pub const COMPLETION_TOKENS: i64 = 4;
pub const COST: f64 = 0.00042;

#[derive(Default)]
struct Script {
    models: Vec<Value>,
    replies: VecDeque<Reply>,
    requests: Vec<Value>,
    jev: VecDeque<JevReply>,
    jev_requests: Vec<Value>,
    /// The Brave Search keys each search request carried.
    brave_keys: Vec<String>,
    /// Where the stub's web pages are served from.
    pages_url: String,
}

/// A running stub; clones share its state.
#[derive(Clone)]
pub struct OpenRouterStub {
    pub url: String,
    /// Brave Search's API base URL, as Atlas is configured with it.
    pub brave_url: String,
    script: Arc<Mutex<Script>>,
}

impl OpenRouterStub {
    pub async fn spawn() -> Self {
        let fixture: Value = serde_json::from_str(include_str!("../fixtures/openrouter-models.json")).unwrap();
        let script = Arc::new(Mutex::new(Script {
            models: fixture["data"].as_array().unwrap().clone(),
            ..Script::default()
        }));
        let router = Router::new()
            .route("/api/v1/key", get(key))
            .route("/api/v1/models", get(models))
            .route("/api/v1/chat/completions", post(completions))
            .route("/api/alpha/decisions", post(decisions))
            .route("/brave/res/v1/web/search", get(brave_search))
            .route("/pages/{name}", get(page))
            .with_state(script.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        script.lock().unwrap().pages_url = format!("{base}/pages");
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { url: format!("{base}/api/v1"), brave_url: format!("{base}/brave/res/v1"), script }
    }

    /// The URL of one of the stub's web pages.
    #[allow(dead_code)]
    pub fn page_url(&self, name: &str) -> String {
        format!("{}/{name}", self.script.lock().unwrap().pages_url)
    }

    /// The Brave Search key of every search so far.
    #[allow(dead_code)]
    pub fn brave_keys(&self) -> Vec<String> {
        self.script.lock().unwrap().brave_keys.clone()
    }

    /// Adds a model to the catalog the stub serves.
    pub fn add_model(&self, model: Value) {
        self.script.lock().unwrap().models.push(model);
    }

    /// Removes a model from the catalog the stub serves.
    pub fn remove_model(&self, id: &str) {
        self.script.lock().unwrap().models.retain(|m| m["id"] != id);
    }

    /// Gives a model an expiry date.
    pub fn expire_model(&self, id: &str, date: &str) {
        for model in self.script.lock().unwrap().models.iter_mut().filter(|m| m["id"] == id) {
            model["expiration_date"] = date.into();
        }
    }

    /// Queues replies for the next completions; after them, every reply is "The answer."
    pub fn reply(&self, replies: impl IntoIterator<Item = Reply>) {
        self.script.lock().unwrap().replies.extend(replies);
    }

    /// Queues Jev's next answers; after them Jev answers chat at moderate difficulty.
    #[allow(dead_code)]
    pub fn jev(&self, replies: impl IntoIterator<Item = JevReply>) {
        self.script.lock().unwrap().jev.extend(replies);
    }

    /// Every Jev decision request received so far.
    #[allow(dead_code)]
    pub fn jev_requests(&self) -> Vec<Value> {
        self.script.lock().unwrap().jev_requests.clone()
    }

    /// Every chat completion request received so far.
    pub fn requests(&self) -> Vec<Value> {
        self.script.lock().unwrap().requests.clone()
    }
}

type Shared = State<Arc<Mutex<Script>>>;

async fn key(headers: HeaderMap) -> StatusCode {
    let bearer = headers.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default();
    match bearer.strip_prefix("Bearer ") {
        Some(key) if key.starts_with(VALID_KEY) => StatusCode::OK,
        _ => StatusCode::UNAUTHORIZED,
    }
}

async fn models(State(script): Shared) -> Json<Value> {
    Json(json!({ "data": script.lock().unwrap().models }))
}

async fn completions(State(script): Shared, Json(request): Json<Value>) -> Response {
    let reply = {
        let mut script = script.lock().unwrap();
        script.requests.push(request.clone());
        script.replies.pop_front().unwrap_or(Reply::Text("The answer.".into()))
    };
    let model = request["model"].as_str().unwrap_or_default().to_string();
    let usage = json!({
        "prompt_tokens": PROMPT_TOKENS, "completion_tokens": COMPLETION_TOKENS,
        "total_tokens": PROMPT_TOKENS + COMPLETION_TOKENS, "cost": COST
    });
    let text = match reply {
        Reply::Error(status) => {
            let error = json!({ "error": { "code": status, "message": "provider error" } });
            return (StatusCode::from_u16(status).unwrap(), Json(error)).into_response();
        }
        Reply::ToolCall(name, arguments) => return tool_call(&request, &model, name, arguments, usage),
        Reply::Text(text) => text,
    };
    if request["stream"].as_bool() != Some(true) {
        return Json(json!({
            "id": "gen-1", "object": "chat.completion", "created": 1, "model": model,
            "choices": [{ "index": 0, "message": { "role": "assistant", "content": text }, "finish_reason": "stop" }],
            "usage": usage
        }))
        .into_response();
    }
    let chunk = |delta: Value, finish: Value| {
        json!({ "id": "gen-1", "object": "chat.completion.chunk", "created": 1, "model": model,
                "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }] })
    };
    let mut events = vec![chunk(json!({ "role": "assistant", "content": "" }), Value::Null)];
    for word in text.split_inclusive(' ') {
        events.push(chunk(json!({ "content": word }), Value::Null));
    }
    let mut last = chunk(json!({}), json!("stop"));
    last["usage"] = usage;
    events.push(last);
    let mut body: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
    body.push_str("data: [DONE]\n\n");
    ([("content-type", "text/event-stream")], body).into_response()
}

fn tool_call(request: &Value, model: &str, name: &str, arguments: Value, usage: Value) -> Response {
    let call = json!({ "id": "call_1", "type": "function", "function": { "name": name, "arguments": arguments.to_string() } });
    if request["stream"].as_bool() != Some(true) {
        return Json(json!({
            "id": "gen-1", "object": "chat.completion", "created": 1, "model": model,
            "choices": [{ "index": 0, "message": { "role": "assistant", "content": null, "tool_calls": [call] }, "finish_reason": "tool_calls" }],
            "usage": usage
        }))
        .into_response();
    }
    let mut delta = call.clone();
    delta["index"] = json!(0);
    let first = json!({ "id": "gen-1", "object": "chat.completion.chunk", "created": 1, "model": model,
        "choices": [{ "index": 0, "delta": { "role": "assistant", "tool_calls": [delta] }, "finish_reason": null }] });
    let last = json!({ "id": "gen-1", "object": "chat.completion.chunk", "created": 1, "model": model,
        "choices": [{ "index": 0, "delta": {}, "finish_reason": "tool_calls" }], "usage": usage });
    let body = format!("data: {first}\n\ndata: {last}\n\ndata: [DONE]\n\n");
    ([("content-type", "text/event-stream")], body).into_response()
}

async fn decisions(State(script): Shared, Json(request): Json<Value>) -> Response {
    let reply = {
        let mut script = script.lock().unwrap();
        script.jev_requests.push(request.clone());
        script.jev.pop_front().unwrap_or(JevReply::Answer("chat", 2.0))
    };
    let JevReply::Answer(task, level) = reply else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    Json(json!({
        "id": "dec-1", "model": "typesafe/jev-1.14-20261014", "provider": "TypeSafe",
        "answers": {
            "task": { "type": "choice", "choice": task, "probabilities": { task: 0.91 }, "confidence": 0.91 },
            "difficulty": { "type": "score", "score": level, "confidence": 0.8 }
        },
        "usage": { "input_tokens": 120, "output_tokens": 0, "cost": JEV_COST }
    }))
    .into_response()
}

/// Brave Search: two results for any query, pointing at the stub's pages.
async fn brave_search(State(script): Shared, headers: HeaderMap) -> Json<Value> {
    let mut script = script.lock().unwrap();
    let key = headers.get("x-subscription-token").and_then(|v| v.to_str().ok()).unwrap_or_default();
    script.brave_keys.push(key.to_string());
    let pages = &script.pages_url;
    Json(json!({ "web": { "results": [
        { "title": "Harbour opening hours", "url": format!("{pages}/harbour"), "description": "The <strong>harbour</strong> opens at six." },
        { "title": "Tide tables", "url": format!("{pages}/tides"), "description": "High tide is at noon." }
    ] } }))
}

/// A web page, with markup and a script that fetched text must not keep.
async fn page(axum::extract::Path(name): axum::extract::Path<String>) -> Response {
    let html = format!(
        "<html><head><title>{name} page</title><script>var secret = 1;</script></head>\
         <body><h1>The {name}</h1><p>From May, the {name} opens at 05:30 &amp; closes at 22:00.</p></body></html>"
    );
    ([("content-type", "text/html; charset=utf-8")], html).into_response()
}
