//! Creating and switching workspaces, and the workspace Settings page.
//!
//! `InWorkspace` is the guard on every workspace page: it resolves the
//! session's current workspace, so handlers scope every query by its id.

use askama::Template;
use axum::{
    Form, Router,
    extract::{FromRequestParts, State},
    http::{StatusCode, request::Parts},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use serde::Deserialize;
use uuid::Uuid;

use super::{WebError, auth::SignedIn};
use crate::{
    app::App,
    users::{self, User},
    workspaces::{self, Workspace},
};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/workspaces/new", get(new_page))
        .route("/workspaces", post(create))
        .route("/workspaces/switch", post(switch))
        .route("/settings", get(settings))
        .route("/settings/openrouter-key", post(replace_key))
}

/// The signed-in user inside their current workspace; without one, they are sent to create it.
pub struct InWorkspace {
    pub user: User,
    pub workspace: Workspace,
    pub workspaces: Vec<Workspace>,
}

impl FromRequestParts<App> for InWorkspace {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Response> {
        let signed_in = SignedIn::from_request_parts(parts, app).await?;
        let workspaces = workspaces::list(&app.db, signed_in.user.id).await.map_err(|e| WebError::from(e).into_response())?;
        let current = workspaces.iter().find(|w| Some(w.id) == signed_in.workspace_id).or(workspaces.first());
        match current {
            Some(workspace) => Ok(Self { workspace: workspace.clone(), user: signed_in.user, workspaces }),
            None => Err(Redirect::to("/workspaces/new").into_response()),
        }
    }
}

#[derive(Template)]
#[template(path = "workspace_new.html")]
struct NewPage {
    error: Option<&'static str>,
    first: bool,
}

#[derive(Template)]
#[template(path = "settings.html")]
struct SettingsPage {
    shell: InWorkspace,
    key_hint: String,
    error: Option<&'static str>,
}

#[derive(Deserialize)]
struct NewWorkspace {
    name: String,
    openrouter_key: String,
}

#[derive(Deserialize)]
struct Switch {
    id: Uuid,
}

#[derive(Deserialize)]
struct NewKey {
    openrouter_key: String,
}

const KEY_REJECTED: &str = "OpenRouter rejected this key. Check it and paste it again.";

async fn new_page(State(app): State<App>, signed_in: SignedIn) -> Result<Html<String>, WebError> {
    let first = workspaces::list(&app.db, signed_in.user.id).await?.is_empty();
    Ok(Html(NewPage { error: None, first }.render()?))
}

async fn create(State(app): State<App>, signed_in: SignedIn, Form(form): Form<NewWorkspace>) -> Result<Response, WebError> {
    let name = form.name.trim();
    let key = form.openrouter_key.trim();
    let error = if name.is_empty() {
        Some("Give the workspace a name.")
    } else if !app.openrouter.key_is_valid(key).await? {
        Some(KEY_REJECTED)
    } else {
        None
    };
    if let Some(error) = error {
        let first = workspaces::list(&app.db, signed_in.user.id).await?.is_empty();
        let page = Html(NewPage { error: Some(error), first }.render()?);
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
    }
    let workspace = workspaces::create(&app.db, &app.config.app_key, signed_in.user.id, name, key).await?;
    users::set_session_workspace(&app.db, &signed_in.token, workspace.id).await?;
    Ok(Redirect::to("/").into_response())
}

async fn switch(State(app): State<App>, signed_in: SignedIn, Form(form): Form<Switch>) -> Result<Response, WebError> {
    let owned = workspaces::list(&app.db, signed_in.user.id).await?.iter().any(|w| w.id == form.id);
    if !owned {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    users::set_session_workspace(&app.db, &signed_in.token, form.id).await?;
    Ok(Redirect::to("/").into_response())
}

async fn settings(State(app): State<App>, shell: InWorkspace) -> Result<Html<String>, WebError> {
    settings_page(&app, shell, None).await
}

async fn replace_key(State(app): State<App>, shell: InWorkspace, Form(form): Form<NewKey>) -> Result<Response, WebError> {
    let key = form.openrouter_key.trim();
    if !app.openrouter.key_is_valid(key).await? {
        let page = settings_page(&app, shell, Some(KEY_REJECTED)).await?;
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
    }
    workspaces::set_openrouter_key(&app.db, &app.config.app_key, shell.workspace.id, key).await?;
    Ok(Redirect::to("/settings").into_response())
}

async fn settings_page(app: &App, shell: InWorkspace, error: Option<&'static str>) -> Result<Html<String>, WebError> {
    let key = workspaces::openrouter_key(&app.db, &app.config.app_key, shell.workspace.id).await?;
    let key_hint = format!("…{}", &key[key.len().saturating_sub(4)..]);
    Ok(Html(SettingsPage { shell, key_hint, error }.render()?))
}
