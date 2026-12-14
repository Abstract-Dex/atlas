//! The HTTP surface: the console pages and the health endpoint.
//!
//! The console is server-rendered with Askama templates and HTMX, so there is
//! no frontend build; static assets are served from the assets directory.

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

/// Builds the router for `atlas serve`.
pub fn router(app: App) -> Router {
    Router::new()
        .route("/", get(console))
        .route("/healthz", get(health))
        .nest_service("/assets", ServeDir::new(&app.config.assets_dir))
        .layer(TraceLayer::new_for_http())
        .with_state(app)
}

#[derive(Template)]
#[template(path = "console.html")]
struct Console;

async fn console() -> Result<Html<String>, WebError> {
    Ok(Html(Console.render()?))
}

/// Healthy once Postgres answers; the other services were checked at boot.
async fn health(State(app): State<App>) -> Result<&'static str, WebError> {
    sqlx::query("SELECT 1").execute(&app.db).await?;
    Ok("ok")
}

/// Any failure while handling a request; logged, and shown as a 500.
#[derive(Debug, thiserror::Error)]
pub enum WebError {
    #[error(transparent)]
    Template(#[from] askama::Error),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

impl IntoResponse for WebError {
    fn into_response(self) -> Response {
        tracing::error!(error = %self, "request failed");
        (StatusCode::INTERNAL_SERVER_ERROR, "Something went wrong").into_response()
    }
}
