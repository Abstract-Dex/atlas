//! The Usage and Routing tabs: dashboards over the current workspace's ledger.
//!
//! Each page shows the figures as tables, which Chart.js then draws; the
//! period is the last 7, 30 or 90 days.

use askama::Template;
use axum::{
    Router,
    extract::{Query, State},
    response::Html,
    routing::get,
};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;

use super::{WebError, workspaces::InWorkspace};
use crate::{
    app::App,
    usage::{self, Routing, Usage},
};

pub fn routes() -> Router<App> {
    Router::new().route("/usage", get(usage_page)).route("/routing", get(routing_page))
}

/// The periods a page offers, in days.
const PERIODS: [i64; 3] = [7, 30, 90];

#[derive(Deserialize)]
struct Period {
    days: Option<i64>,
}

impl Period {
    /// The chosen period, or 30 days.
    fn days(&self) -> i64 {
        self.days.filter(|d| PERIODS.contains(d)).unwrap_or(30)
    }

    fn since(&self) -> DateTime<Utc> {
        Utc::now() - Duration::days(self.days())
    }
}

#[derive(Template)]
#[template(path = "usage.html")]
struct UsagePage {
    shell: InWorkspace,
    days: i64,
    periods: [i64; 3],
    usage: Usage,
    /// The usage per day, model, role and origin, as JSON for the chart over time.
    series: String,
}

#[derive(Template)]
#[template(path = "routing.html")]
struct RoutingPage {
    shell: InWorkspace,
    days: i64,
    periods: [i64; 3],
    routing: Routing,
}

async fn usage_page(State(app): State<App>, shell: InWorkspace, Query(period): Query<Period>) -> Result<Html<String>, WebError> {
    let usage = usage::usage(&app.db, shell.workspace.id, period.since()).await?;
    let series = serde_json::to_string(&usage.days).map_err(anyhow::Error::from)?;
    Ok(Html(UsagePage { shell, days: period.days(), periods: PERIODS, usage, series }.render()?))
}

async fn routing_page(State(app): State<App>, shell: InWorkspace, Query(period): Query<Period>) -> Result<Html<String>, WebError> {
    let routing = usage::routing(&app.db, shell.workspace.id, period.since()).await?;
    Ok(Html(RoutingPage { shell, days: period.days(), periods: PERIODS, routing }.render()?))
}
