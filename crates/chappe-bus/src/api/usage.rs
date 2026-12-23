//! Usage statistics: the host daemons report counters, every session reads them.

use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, Query, State};

use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use super::{ApiError, Authenticated, HostAuth, internal};
use crate::usage::facade::{ReviewReport, StatsReport};
use crate::usage::ingest::Report;
use crate::usage::report::{self, By};
use crate::web::Shared;

/// A report of usage is many rows of counters, more than the other requests.
const MAX_USAGE_REPORT: usize = 2 * 1024 * 1024;

pub(super) fn routes() -> Router<Shared> {
    let taken = post(report).layer(DefaultBodyLimit::max(MAX_USAGE_REPORT));
    Router::new()
        .route("/v1/host/usage", taken)
        .route("/v1/host/usage/settings", post(settings))
        .route("/v1/usage", get(usage))
        .route("/v1/stats", get(stats))
        .route("/v1/review", get(review))
}

#[derive(Serialize)]
struct Settings {
    enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    salt: Option<String>,
}

/// Whether the daemon should read the logs, and the salt of the account hashes.
async fn settings(
    State(state): State<Shared>,
    HostAuth(_): HostAuth,
) -> Result<Json<Settings>, ApiError> {
    let enabled = state.store.usage_enabled();
    let salt = match enabled {
        true => Some(state.store.usage_salt().map_err(|e| internal(&e))?),
        false => None,
    };
    Ok(Json(Settings { enabled, salt }))
}

#[derive(Serialize)]
struct Taken {
    rows: usize,
}

async fn report(
    State(state): State<Shared>,
    HostAuth(host): HostAuth,
    body: Result<Json<Report>, JsonRejection>,
) -> Result<Json<Taken>, ApiError> {
    if !state.store.usage_enabled() {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "usage statistics are off (CHAPPE_USAGE)".into(),
        ));
    }
    let Json(report) = body.map_err(|e| {
        // The message of the rejection may quote the body; say only that it is not a report.
        ApiError(e.status(), "not a usage report".into())
    })?;
    let rows = state
        .store
        .ingest_usage(&host.machine, &report, crate::store::now())
        .map_err(|e| internal(&e))?
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    Ok(Json(Taken { rows }))
}

#[derive(Deserialize)]
struct UsageQuery {
    by: Option<String>,
    since: Option<String>,
    project: Option<String>,
    session: Option<String>,
}

/// `24h`, `7d`, `4w` in seconds.
fn window(text: &str) -> Option<i64> {
    let (number, unit) = text.split_at_checked(text.len().checked_sub(1)?)?;
    let unit = match unit {
        "h" => 3600,
        "d" => 86_400,
        "w" => 7 * 86_400,
        _ => return None,
    };
    let secs = number.parse::<i64>().ok()?.checked_mul(unit)?;
    (1..=3650 * 86_400).contains(&secs).then_some(secs)
}

impl UsageQuery {
    fn parse(self) -> Result<report::Query, ApiError> {
        let bad = |what: &str| ApiError(StatusCode::BAD_REQUEST, what.to_string());
        let by = match &self.by {
            None => By::Session,
            Some(by) => By::parse(by).ok_or_else(|| {
                bad("by: account, tool, machine, project, session, subagent, model or day")
            })?,
        };
        let secs = window(self.since.as_deref().unwrap_or("7d"))
            .ok_or_else(|| bad("since: a number of hours, days or weeks, like 24h, 7d or 4w"))?;
        let now = crate::store::now();
        let since = now - secs;
        Ok(report::Query {
            by,
            since: since - since % 3600,
            now,
            project: self.project,
            session: self.session,
        })
    }
}

async fn usage(
    State(state): State<Shared>,
    _: Authenticated,
    Query(q): Query<UsageQuery>,
) -> Result<Json<report::Report>, ApiError> {
    let report = state.store.usage_report(&q.parse()?);
    Ok(Json(report.map_err(|e| internal(&e))?))
}

async fn stats(
    State(state): State<Shared>,
    _: Authenticated,
    Query(q): Query<UsageQuery>,
) -> Result<Json<StatsReport>, ApiError> {
    let report = state.store.stats_report(&q.parse()?);
    Ok(Json(report.map_err(|e| internal(&e))?))
}

async fn review(
    State(state): State<Shared>,
    _: Authenticated,
    Query(q): Query<UsageQuery>,
) -> Result<Json<ReviewReport>, ApiError> {
    let q = q.parse()?;
    let report = state.store.review_report(q.since, q.now);
    Ok(Json(report.map_err(|e| internal(&e))?))
}
