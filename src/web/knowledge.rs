//! The Knowledge tab and `/v1/search`: people's search over a workspace's documents.
//!
//! Without a query the tab browses documents from Meilisearch's document
//! index, filtered by status, tag and upload date, with a count beside each
//! status and tag. With a query it shows hybrid-search passages grouped by
//! document. The page fetches a fragment of results as the user types, so
//! search runs without a frontend build.

use askama::Template;
use axum::{
    Form, Json, Router,
    extract::{Path, Query, State},
    response::{Html, Redirect},
    routing::{get, post},
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{WebError, api::Caller, workspaces::InWorkspace};
use crate::{
    app::App,
    documents,
    knowledge::{self, DocumentMatches},
    meili::{Browse, DocumentFilter, DocumentRecord},
};

/// Documents the tab lists at once, and the most a filtered search looks within.
const BROWSE_LIMIT: usize = 1000;
/// Passages a search returns.
const SEARCH_LIMIT: usize = 30;

/// The Knowledge tab's routes and `/v1/search`.
pub fn routes() -> Router<App> {
    Router::new()
        .route("/knowledge", get(page))
        .route("/knowledge/results", get(fragment))
        .route("/documents/{id}/tags", post(set_tags))
        .route("/v1/search", get(search))
}

/// The search box and filters, as the query string carries them.
#[derive(Debug, Default, Deserialize)]
struct Params {
    #[serde(default)]
    q: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    tag: String,
    /// Days back from now; empty for any time.
    #[serde(default)]
    since: String,
}

impl Params {
    fn filter(&self) -> DocumentFilter {
        let some = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        DocumentFilter {
            status: some(&self.status),
            tag: some(&self.tag),
            since: self.since.parse::<i64>().ok().filter(|days| (1..=36_500).contains(days)).map(|days| Utc::now().timestamp() - days * 86_400),
        }
    }
}

#[derive(Template)]
#[template(path = "knowledge.html")]
struct KnowledgePage {
    shell: InWorkspace,
    query: String,
    results: Results,
}

#[derive(Template)]
#[template(path = "knowledge_results.html")]
struct Results {
    params: Params,
    /// Documents matching every filter.
    browse: Browse,
    /// Status and tag counts within the date filter, so each option stays visible.
    facets: Browse,
    matches: Vec<DocumentMatches>,
}

impl Results {
    async fn load(app: &App, workspace_id: Uuid, params: Params) -> anyhow::Result<Self> {
        let filter = params.filter();
        let browse = app.search.browse(workspace_id, &filter, BROWSE_LIMIT).await?;
        let facets = app.search.browse(workspace_id, &DocumentFilter { since: filter.since, ..Default::default() }, 0).await?;
        let query = params.q.trim();
        let matches = if query.is_empty() {
            Vec::new()
        } else {
            let filtered = filter.status.is_some() || filter.tag.is_some() || filter.since.is_some();
            let within: Vec<Uuid> = browse.documents.iter().map(|d| d.id).collect();
            if filtered && within.is_empty() {
                Vec::new()
            } else {
                knowledge::search_documents(app, workspace_id, query, filtered.then_some(&within[..]), SEARCH_LIMIT).await?
            }
        };
        Ok(Self { params, browse, facets, matches })
    }

    fn since_options(&self) -> [(&'static str, &'static str); 4] {
        [("", "Any time"), ("7", "Last 7 days"), ("30", "Last 30 days"), ("365", "Last year")]
    }

    fn date(&self, seconds: &i64) -> String {
        chrono::DateTime::from_timestamp(*seconds, 0).map_or_else(String::new, |t| t.format("%Y-%m-%d").to_string())
    }
}

async fn page(State(app): State<App>, shell: InWorkspace, Query(params): Query<Params>) -> Result<Html<String>, WebError> {
    let query = params.q.clone();
    let results = Results::load(&app, shell.workspace.id, params).await?;
    Ok(Html(KnowledgePage { shell, query, results }.render()?))
}

async fn fragment(State(app): State<App>, shell: InWorkspace, Query(params): Query<Params>) -> Result<Html<String>, WebError> {
    Ok(Html(Results::load(&app, shell.workspace.id, params).await?.render()?))
}

#[derive(Deserialize)]
struct TagsForm {
    tags: String,
}

async fn set_tags(
    State(app): State<App>,
    shell: InWorkspace,
    Path(id): Path<Uuid>,
    Form(form): Form<TagsForm>,
) -> Result<Redirect, WebError> {
    let tags: Vec<String> = form.tags.split(',').map(str::to_string).collect();
    documents::set_tags(&app.db, shell.workspace.id, id, &tags).await?;
    if let Some(document) = documents::get(&app.db, shell.workspace.id, id).await? {
        app.search.put_document(&DocumentRecord::from(&document)).await?;
    }
    Ok(Redirect::to("/knowledge"))
}

#[derive(Deserialize)]
struct SearchParams {
    q: String,
    limit: Option<usize>,
}

#[derive(Serialize)]
struct SearchResponse {
    query: String,
    documents: Vec<DocumentMatches>,
}

/// Hybrid search over the current workspace's passages, grouped by document.
async fn search(State(app): State<App>, Caller(owner): Caller, Query(params): Query<SearchParams>) -> Result<Json<SearchResponse>, WebError> {
    let limit = params.limit.unwrap_or(SEARCH_LIMIT).clamp(1, 100);
    let documents = knowledge::search_documents(&app, owner.workspace_id, &params.q, None, limit).await?;
    Ok(Json(SearchResponse { query: params.q, documents }))
}
