//! Creating and switching workspaces, and the workspace Settings page.
//!
//! `InWorkspace` is the guard on every workspace page: it resolves the
//! session's current workspace, so handlers scope every query by its id.

use askama::Template;
use axum::{
    Router,
    extract::{FromRequestParts, Path, State},
    http::{StatusCode, request::Parts},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use axum_extra::extract::Form;
use serde::Deserialize;
use uuid::Uuid;

use super::{WebError, auth::SignedIn};
use crate::{
    api_keys::{self, ApiKey},
    app::App,
    catalog::{self, Model},
    monthly_cap::{self, Spend},
    pool::{self, Pool, Tier},
    routing::RoutingPolicy,
    users::{self, User},
    workspaces::{self, WebAccess, Workspace},
};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/workspaces/new", get(new_page))
        .route("/workspaces", post(create))
        .route("/workspaces/switch", post(switch))
        .route("/settings", get(settings))
        .route("/settings/openrouter-key", post(replace_key))
        .route("/settings/pool", post(save_pool))
        .route("/settings/pool/pin", post(pin))
        .route("/settings/routing-policy", post(set_policy))
        .route("/settings/monthly-cap", post(set_cap))
        .route("/settings/web-access", post(set_web_access))
        .route("/settings/api-keys", post(create_api_key))
        .route("/settings/api-keys/{id}/revoke", post(revoke_api_key))
        .route("/catalog/refresh", post(refresh_catalog))
}

/// A catalog model in the picker, ticked if it is in the pool.
pub struct CatalogRow {
    pub model: Model,
    pub selected: bool,
}

async fn catalog_rows(app: &App, selected: &[String]) -> anyhow::Result<Vec<CatalogRow>> {
    let rows = catalog::list(&app.db).await?;
    Ok(rows.into_iter().map(|model| CatalogRow { selected: selected.contains(&model.id), model }).collect())
}

/// The signed-in user inside their current workspace; without one, they are sent to create it.
pub struct InWorkspace {
    pub user: User,
    pub workspace: Workspace,
    pub workspaces: Vec<Workspace>,
    /// This month's spend against the cap, for the 80% banner.
    pub spend: Spend,
}

impl FromRequestParts<App> for InWorkspace {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Response> {
        let signed_in = SignedIn::from_request_parts(parts, app).await?;
        let workspaces = workspaces::list(&app.db, signed_in.user.id).await.map_err(|e| WebError::from(e).into_response())?;
        let current = workspaces.iter().find(|w| Some(w.id) == signed_in.workspace_id).or(workspaces.first());
        let Some(workspace) = current.cloned() else {
            return Err(Redirect::to("/workspaces/new").into_response());
        };
        let spend = monthly_cap::spend(&app.db, workspace.id).await.map_err(|e| WebError::from(e).into_response())?;
        Ok(Self { workspace, user: signed_in.user, workspaces, spend })
    }
}

#[derive(Template)]
#[template(path = "workspace_new.html")]
struct NewPage {
    error: Option<String>,
    first: bool,
    catalog: Vec<CatalogRow>,
    back: &'static str,
}

#[derive(Template)]
#[template(path = "settings.html")]
struct SettingsPage {
    shell: InWorkspace,
    key_hint: String,
    error: Option<String>,
    pool: Pool,
    catalog: Vec<CatalogRow>,
    tiers: [Tier; 3],
    back: &'static str,
    policy: RoutingPolicy,
    policies: [RoutingPolicy; 3],
    web: WebAccess,
    api_keys: Vec<ApiKey>,
    /// A key just created, shown this once.
    new_key: Option<String>,
}

#[derive(Deserialize)]
struct NewWorkspace {
    name: String,
    openrouter_key: String,
    #[serde(default)]
    models: Vec<String>,
}

#[derive(Deserialize)]
struct PoolForm {
    #[serde(default)]
    models: Vec<String>,
}

#[derive(Deserialize)]
struct PinForm {
    model: String,
    tier: String,
}

#[derive(Deserialize)]
struct CapForm {
    cap: String,
}

#[derive(Deserialize)]
struct KeyName {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct WebAccessForm {
    /// Present, as "on", when the box is ticked.
    web_access: Option<String>,
    #[serde(default)]
    brave_key: String,
}

#[derive(Deserialize)]
struct PolicyForm {
    policy: String,
}

#[derive(Deserialize)]
struct Back {
    back: String,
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
    new_workspace_page(&app, &signed_in, None, &[]).await
}

async fn new_workspace_page(app: &App, signed_in: &SignedIn, error: Option<String>, selected: &[String]) -> Result<Html<String>, WebError> {
    let first = workspaces::list(&app.db, signed_in.user.id).await?.is_empty();
    let catalog = catalog_rows(app, selected).await?;
    Ok(Html(NewPage { error, first, catalog, back: "/workspaces/new" }.render()?))
}

async fn create(State(app): State<App>, signed_in: SignedIn, Form(form): Form<NewWorkspace>) -> Result<Response, WebError> {
    let name = form.name.trim();
    let key = form.openrouter_key.trim();
    let refuse = |error: String| async {
        let page = new_workspace_page(&app, &signed_in, Some(error), &form.models).await?;
        Ok::<_, WebError>((StatusCode::UNPROCESSABLE_ENTITY, page).into_response())
    };
    if name.is_empty() {
        return refuse("Give the workspace a name.".into()).await;
    }
    if !app.openrouter.key_is_valid(key).await? {
        return refuse(KEY_REJECTED.into()).await;
    }
    let mut tx = app.db.begin().await?;
    let workspace = workspaces::create(&mut tx, &app.config.app_key, signed_in.user.id, name, key).await?;
    if let Err(refused) = pool::replace(&mut tx, workspace.id, &form.models).await? {
        drop(tx);
        return refuse(refused.to_string()).await;
    }
    tx.commit().await?;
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
        let page = settings_page(&app, shell, Some(KEY_REJECTED.into())).await?;
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
    }
    workspaces::set_openrouter_key(&app.db, &app.config.app_key, shell.workspace.id, key).await?;
    Ok(Redirect::to("/settings").into_response())
}

async fn save_pool(State(app): State<App>, shell: InWorkspace, Form(form): Form<PoolForm>) -> Result<Response, WebError> {
    let mut tx = app.db.begin().await?;
    if let Err(refused) = pool::replace(&mut tx, shell.workspace.id, &form.models).await? {
        drop(tx);
        let page = settings_page(&app, shell, Some(refused.to_string())).await?;
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
    }
    tx.commit().await?;
    Ok(Redirect::to("/settings").into_response())
}

async fn pin(State(app): State<App>, shell: InWorkspace, Form(form): Form<PinForm>) -> Result<Redirect, WebError> {
    pool::pin(&app.db, shell.workspace.id, &form.model, Tier::parse(&form.tier)).await?;
    Ok(Redirect::to("/settings"))
}

async fn set_policy(State(app): State<App>, shell: InWorkspace, Form(form): Form<PolicyForm>) -> Result<Response, WebError> {
    let Some(policy) = RoutingPolicy::parse(&form.policy) else {
        return Ok(StatusCode::UNPROCESSABLE_ENTITY.into_response());
    };
    workspaces::set_routing_policy(&app.db, shell.workspace.id, policy).await?;
    Ok(Redirect::to("/settings").into_response())
}

async fn set_cap(State(app): State<App>, shell: InWorkspace, Form(form): Form<CapForm>) -> Result<Response, WebError> {
    let cap = match form.cap.trim().trim_start_matches('$') {
        "" => None,
        text => match text.parse::<rust_decimal::Decimal>() {
            Ok(cap) if cap >= rust_decimal::Decimal::ZERO => Some(cap),
            _ => {
                let page = settings_page(&app, shell, Some("Enter the cap in US dollars, such as 25.".into())).await?;
                return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
            }
        },
    };
    monthly_cap::set(&app.db, shell.workspace.id, cap).await?;
    Ok(Redirect::to("/settings").into_response())
}

/// Turns web access on or off. Turning it on needs a Brave Search key, given now or kept from before.
async fn set_web_access(State(app): State<App>, shell: InWorkspace, Form(form): Form<WebAccessForm>) -> Result<Response, WebError> {
    let enabled = form.web_access.is_some();
    let key = Some(form.brave_key.trim()).filter(|k| !k.is_empty());
    let stored = workspaces::web_access(&app.db, &app.config.app_key, shell.workspace.id).await?;
    if enabled && key.is_none() && stored.key_hint.is_none() {
        let page = settings_page(&app, shell, Some("Enter a Brave Search key to turn on web access.".into())).await?;
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
    }
    workspaces::set_web_access(&app.db, &app.config.app_key, shell.workspace.id, enabled, key).await?;
    Ok(Redirect::to("/settings").into_response())
}

/// Creates an API key for this workspace and shows it, this once.
async fn create_api_key(State(app): State<App>, shell: InWorkspace, Form(form): Form<KeyName>) -> Result<Html<String>, WebError> {
    let name = Some(form.name.trim()).filter(|n| !n.is_empty()).unwrap_or("API key");
    let (_, key) = api_keys::create(&app.db, shell.workspace.id, name).await?;
    let mut page = settings_view(&app, shell, None).await?;
    page.new_key = Some(key);
    Ok(Html(page.render()?))
}

async fn revoke_api_key(State(app): State<App>, shell: InWorkspace, Path(id): Path<Uuid>) -> Result<Redirect, WebError> {
    api_keys::revoke(&app.db, shell.workspace.id, id).await?;
    Ok(Redirect::to("/settings"))
}

/// Refreshes the catalog and returns to the page that asked.
async fn refresh_catalog(State(app): State<App>, _: SignedIn, Form(form): Form<Back>) -> Result<Redirect, WebError> {
    catalog::refresh(&app).await?;
    let back = if form.back == "/workspaces/new" { "/workspaces/new" } else { "/settings" };
    Ok(Redirect::to(back))
}

async fn settings_page(app: &App, shell: InWorkspace, error: Option<String>) -> Result<Html<String>, WebError> {
    Ok(Html(settings_view(app, shell, error).await?.render()?))
}

async fn settings_view(app: &App, shell: InWorkspace, error: Option<String>) -> anyhow::Result<SettingsPage> {
    let key = workspaces::openrouter_key(&app.db, &app.config.app_key, shell.workspace.id).await?;
    let key_hint = format!("…{}", &key[key.len().saturating_sub(4)..]);
    let pool = Pool::load(&app.db, shell.workspace.id).await?;
    let selected: Vec<String> = pool.models.iter().map(|m| m.model.id.clone()).collect();
    let catalog = catalog_rows(app, &selected).await?;
    let policy = workspaces::routing_policy(&app.db, shell.workspace.id).await?;
    let web = workspaces::web_access(&app.db, &app.config.app_key, shell.workspace.id).await?;
    let api_keys = api_keys::list(&app.db, shell.workspace.id).await?;
    Ok(SettingsPage {
        shell,
        key_hint,
        error,
        pool,
        catalog,
        tiers: Tier::ALL,
        back: "/settings",
        policy,
        policies: RoutingPolicy::ALL,
        web,
        api_keys,
        new_key: None,
    })
}
