//! Onboarding, sign-in and sign-out, and the `SignedIn` guard on console pages.
//!
//! Until the user exists every console page leads to onboarding; afterwards
//! onboarding is gone and every console page needs a session cookie.

use askama::Template;
use axum::{
    Form, Router,
    extract::{FromRequestParts, State},
    http::{StatusCode, request::Parts},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use axum_extra::extract::{
    CookieJar,
    cookie::{Cookie, SameSite},
};
use serde::Deserialize;

use super::WebError;
use crate::{
    app::App,
    users::{self, User},
};

const SESSION_COOKIE: &str = "atlas_session";
const MIN_PASSWORD: usize = 8;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/onboarding", get(onboarding_page).post(onboard))
        .route("/signin", get(signin_page).post(sign_in))
        .route("/signout", post(sign_out))
}

/// The signed-in user and their session; any other request is redirected to sign-in or onboarding.
pub struct SignedIn {
    pub user: User,
    pub token: String,
    pub workspace_id: Option<uuid::Uuid>,
}

impl FromRequestParts<App> for SignedIn {
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Response> {
        let jar = CookieJar::from_headers(&parts.headers);
        if let Some(cookie) = jar.get(SESSION_COOKIE) {
            match users::session(&app.db, cookie.value()).await {
                Ok(Some(session)) => {
                    let token = cookie.value().to_string();
                    return Ok(Self { user: session.user, token, workspace_id: session.workspace_id });
                }
                Ok(None) => {}
                Err(error) => return Err(WebError::from(error).into_response()),
            }
        }
        match users::exists(&app.db).await {
            Ok(true) => Err(Redirect::to("/signin").into_response()),
            Ok(false) => Err(Redirect::to("/onboarding").into_response()),
            Err(error) => Err(WebError::from(error).into_response()),
        }
    }
}

#[derive(Template)]
#[template(path = "onboarding.html")]
struct OnboardingPage {
    error: Option<&'static str>,
}

#[derive(Template)]
#[template(path = "signin.html")]
struct SigninPage {
    error: Option<&'static str>,
}

#[derive(Deserialize)]
struct Credentials {
    name: String,
    password: String,
}

async fn onboarding_page(State(app): State<App>) -> Result<Response, WebError> {
    if users::exists(&app.db).await? {
        return Ok(Redirect::to("/signin").into_response());
    }
    Ok(Html(OnboardingPage { error: None }.render()?).into_response())
}

async fn onboard(State(app): State<App>, jar: CookieJar, Form(form): Form<Credentials>) -> Result<Response, WebError> {
    let name = form.name.trim();
    let error = if name.is_empty() {
        Some("Enter a name.")
    } else if form.password.chars().count() < MIN_PASSWORD {
        Some("Use a password of at least 8 characters.")
    } else {
        None
    };
    if let Some(error) = error {
        let page = Html(OnboardingPage { error: Some(error) }.render()?);
        return Ok((StatusCode::UNPROCESSABLE_ENTITY, page).into_response());
    }
    match users::create(&app.db, name, &form.password).await? {
        Some(user) => signed_in(&app, jar, &user).await,
        None => Ok(Redirect::to("/signin").into_response()),
    }
}

async fn signin_page(State(app): State<App>) -> Result<Response, WebError> {
    if !users::exists(&app.db).await? {
        return Ok(Redirect::to("/onboarding").into_response());
    }
    Ok(Html(SigninPage { error: None }.render()?).into_response())
}

async fn sign_in(State(app): State<App>, jar: CookieJar, Form(form): Form<Credentials>) -> Result<Response, WebError> {
    match users::verify(&app.db, form.name.trim(), &form.password).await? {
        Some(user) => signed_in(&app, jar, &user).await,
        None => {
            let page = Html(SigninPage { error: Some("Wrong name or password.") }.render()?);
            Ok((StatusCode::UNAUTHORIZED, page).into_response())
        }
    }
}

async fn sign_out(State(app): State<App>, jar: CookieJar) -> Result<Response, WebError> {
    if let Some(cookie) = jar.get(SESSION_COOKIE) {
        users::end_session(&app.db, cookie.value()).await?;
    }
    let jar = jar.remove(Cookie::build(SESSION_COOKIE).path("/"));
    Ok((jar, Redirect::to("/signin")).into_response())
}

async fn signed_in(app: &App, jar: CookieJar, user: &User) -> Result<Response, WebError> {
    let token = users::start_session(&app.db, user).await?;
    let cookie = Cookie::build((SESSION_COOKIE, token)).path("/").http_only(true).same_site(SameSite::Lax);
    Ok((jar.add(cookie), Redirect::to("/")).into_response())
}
