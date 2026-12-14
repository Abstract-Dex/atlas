//! The viewer: a document's original drawn with PDF.js, with a passage's regions highlighted.
//!
//! It opens at the passage's first page and highlights every region on every
//! page the passage covers. Search hits open it now; citations will too. Both
//! routes serve only documents of the current workspace (ADR 0001).

use askama::Template;
use axum::{
    Router,
    extract::{Path, Query, State},
    http::{StatusCode, header::{CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS}},
    response::{Html, IntoResponse, Response},
    routing::get,
};
use serde::Deserialize;
use uuid::Uuid;

use super::{WebError, workspaces::InWorkspace};
use crate::{
    app::App,
    converter::{Page, Region},
    documents::{self, Document},
};

/// The viewer page and the original PDF it draws.
pub fn routes() -> Router<App> {
    Router::new()
        .route("/documents/{id}/view", get(view))
        .route("/documents/{id}/original", get(original))
}

async fn document(app: &App, shell: &InWorkspace, id: Uuid) -> anyhow::Result<Option<Document>> {
    documents::get(&app.db, shell.workspace.id, id).await
}

async fn original(State(app): State<App>, shell: InWorkspace, Path(id): Path<Uuid>) -> Result<Response, WebError> {
    let Some(document) = document(&app, &shell, id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let pdf = app.storage.get(&document.storage_key).await?;
    Ok(([(CONTENT_TYPE, "application/pdf"), (X_CONTENT_TYPE_OPTIONS, "nosniff")], pdf).into_response())
}

#[derive(Deserialize)]
struct ViewParams {
    /// The passage to highlight.
    passage: Option<Uuid>,
}

#[derive(Template)]
#[template(path = "viewer.html")]
struct Viewer {
    shell: InWorkspace,
    document: Document,
    pages: Vec<Page>,
    highlights: Vec<Region>,
    start_page: i32,
}

async fn view(
    State(app): State<App>,
    shell: InWorkspace,
    Path(id): Path<Uuid>,
    Query(params): Query<ViewParams>,
) -> Result<Response, WebError> {
    let Some(document) = document(&app, &shell, id).await? else {
        return Ok(StatusCode::NOT_FOUND.into_response());
    };
    let highlights = match params.passage {
        Some(passage) => match documents::passage_regions(&app.db, shell.workspace.id, id, passage).await? {
            Some(regions) => regions,
            None => return Ok(StatusCode::NOT_FOUND.into_response()),
        },
        None => Vec::new(),
    };
    let start_page = highlights.first().map_or(1, |r| r.page);
    let pages = documents::pages(&app.db, document.id).await?;
    Ok(Html(Viewer { shell, document, pages, highlights, start_page }.render()?).into_response())
}
