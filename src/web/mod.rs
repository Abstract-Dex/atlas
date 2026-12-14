//! The HTTP surface: the console pages, the OpenAI-compatible API and the health endpoint.
//!
//! The console is server-rendered with Askama templates and HTMX, so there is
//! no frontend build; static assets are served from the assets directory.

mod api;
mod auth;
mod chat;
mod documents;
mod knowledge;
mod usage;
mod viewer;
mod workspaces;

use askama::Template;
use axum::{
    Router,
    extract::State,
    http::StatusCode,
    response::{Html, IntoResponse, Response},
    routing::get,
};
use tower_http::{services::ServeDir, trace::TraceLayer};

use crate::app::App;
use workspaces::InWorkspace;

/// Builds the router for `atlas serve`.
pub fn router(app: App) -> Router {
    Router::new()
        .route("/", get(console))
        .route("/healthz", get(health))
        .merge(api::routes())
        .merge(auth::routes())
        .merge(workspaces::routes())
        .merge(chat::routes())
        .merge(documents::routes())
        .merge(knowledge::routes())
        .merge(usage::routes())
        .merge(viewer::routes())
        .nest_service("/assets", ServeDir::new(&app.config.assets_dir))
        .layer(TraceLayer::new_for_http())
        .with_state(app)
}

#[derive(Template)]
#[template(path = "console.html")]
struct Console {
    shell: InWorkspace,
}

async fn console(shell: InWorkspace) -> Result<Html<String>, WebError> {
    Ok(Html(Console { shell }.render()?))
}

/// Healthy once Postgres answers; the other services were checked at boot.
async fn health(State(app): State<App>) -> Result<&'static str, WebError> {
    sqlx::query("SELECT 1").execute(&app.db).await?;
    Ok("ok")
}

/// Any unexpected failure while handling a request; logged, and shown as a 500.
#[derive(Debug)]
pub struct WebError(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for WebError {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl IntoResponse for WebError {
    fn into_response(self) -> Response {
        tracing::error!(error = format!("{:#}", self.0), "request failed");
        (StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong").into_response()
    }
}
