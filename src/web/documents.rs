//! The Pipeline tab: uploading PDFs and watching each document's stage.
//!
//! The page polls a fragment of document rows every two seconds, so stages
//! move live without a frontend build. Each row shows how captioning went
//! and offers Re-caption and Re-ingest once the document is indexed, and
//! Delete always.

use askama::Template;
use axum::{
    Router,
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use uuid::Uuid;

use super::{WebError, workspaces::InWorkspace};
use crate::{
    app::App,
    documents::{self, Document, MAX_BYTES, Refused},
    jobs, knowledge,
};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/pipeline", get(pipeline))
        .route("/pipeline/rows", get(rows))
        // Leave room for the multipart framing around a 100 MB file.
        .route("/documents", post(upload).layer(DefaultBodyLimit::max(MAX_BYTES + 1024 * 1024)))
        .route("/documents/{id}/retry", post(retry))
        .route("/documents/{id}/recaption", post(recaption))
        .route("/documents/{id}/reingest", post(reingest))
        .route("/documents/{id}/delete", post(delete))
}

#[derive(Template)]
#[template(path = "pipeline.html")]
struct Pipeline {
    shell: InWorkspace,
    rows: Rows,
    error: Option<String>,
}

#[derive(Template)]
#[template(path = "pipeline_rows.html")]
struct Rows {
    documents: Vec<Document>,
    queue_depth: i64,
}

impl Rows {
    async fn load(app: &App, shell: &InWorkspace) -> anyhow::Result<Self> {
        Ok(Self {
            documents: documents::list(&app.db, shell.workspace.id).await?,
            queue_depth: jobs::queue_depth(&app.db, shell.workspace.id).await?,
        })
    }
}

async fn page(app: &App, shell: InWorkspace, error: Option<String>) -> Result<Html<String>, WebError> {
    let rows = Rows::load(app, &shell).await?;
    Ok(Html(Pipeline { shell, rows, error }.render()?))
}

async fn pipeline(State(app): State<App>, shell: InWorkspace) -> Result<Html<String>, WebError> {
    page(&app, shell, None).await
}

async fn rows(State(app): State<App>, shell: InWorkspace) -> Result<Html<String>, WebError> {
    Ok(Html(Rows::load(&app, &shell).await?.render()?))
}

async fn upload(State(app): State<App>, shell: InWorkspace, mut form: Multipart) -> Result<Response, WebError> {
    let refuse = |app: App, shell: InWorkspace, status: StatusCode, message: String| async move {
        Ok::<_, WebError>((status, page(&app, shell, Some(message)).await?).into_response())
    };
    let mut file = None;
    loop {
        match form.next_field().await {
            Ok(Some(field)) if field.name() == Some("file") => {
                let filename = field.file_name().unwrap_or("document.pdf").to_string();
                match field.bytes().await {
                    Ok(bytes) => file = Some((filename, bytes.to_vec())),
                    Err(_) => return refuse(app, shell, StatusCode::PAYLOAD_TOO_LARGE, Refused::TooLarge.to_string()).await,
                }
            }
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(_) => return refuse(app, shell, StatusCode::PAYLOAD_TOO_LARGE, Refused::TooLarge.to_string()).await,
        }
    }
    let Some((filename, bytes)) = file.filter(|(_, bytes)| !bytes.is_empty()) else {
        return refuse(app, shell, StatusCode::UNPROCESSABLE_ENTITY, "Choose a PDF to upload.".into()).await;
    };
    match documents::upload(&app.db, &app.storage, shell.workspace.id, &filename, bytes).await {
        Ok(uploaded) => {
            if !uploaded.existing {
                knowledge::sync_document(&app, uploaded.document_id).await?;
            }
            Ok(Redirect::to(&format!("/pipeline#document-{}", uploaded.document_id)).into_response())
        }
        Err(error) => match error.downcast::<Refused>() {
            Ok(refused) => {
                let status = match refused {
                    Refused::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
                    Refused::NotPdf => StatusCode::UNSUPPORTED_MEDIA_TYPE,
                };
                refuse(app, shell, status, refused.to_string()).await
            }
            Err(error) => Err(error.into()),
        },
    }
}

async fn retry(State(app): State<App>, shell: InWorkspace, Path(id): Path<Uuid>) -> Result<Redirect, WebError> {
    if documents::retry(&app.db, shell.workspace.id, id).await? {
        knowledge::sync_document(&app, id).await?;
    }
    Ok(Redirect::to("/pipeline"))
}

async fn recaption(State(app): State<App>, shell: InWorkspace, Path(id): Path<Uuid>) -> Result<Redirect, WebError> {
    documents::enqueue_for_indexed(&app.db, shell.workspace.id, id, jobs::Kind::Recaption).await?;
    Ok(Redirect::to("/pipeline"))
}

async fn reingest(State(app): State<App>, shell: InWorkspace, Path(id): Path<Uuid>) -> Result<Redirect, WebError> {
    documents::enqueue_for_indexed(&app.db, shell.workspace.id, id, jobs::Kind::Reingest).await?;
    Ok(Redirect::to("/pipeline"))
}

async fn delete(State(app): State<App>, shell: InWorkspace, Path(id): Path<Uuid>) -> Result<Redirect, WebError> {
    if documents::delete(&app.db, shell.workspace.id, id).await? {
        app.search.delete_document(id).await?;
    }
    Ok(Redirect::to("/pipeline"))
}
