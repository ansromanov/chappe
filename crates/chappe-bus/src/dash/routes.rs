//! The addresses of the new pages and the owner's actions on them.

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};

use super::model::{delivery, last_said, live, needs, pulse, split_active};
use super::view::{
    Frame, OtherLogs, SessionFilter, live_page, metrics_page, now_page, sessions_page,
};
use crate::pages::same_origin;
use crate::store::{Result, now};
use crate::web::{Shared, server_error};

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/", get(now_view))
        .route("/live", get(live_view))
        .route("/sessions", get(sessions_view))
        .route("/stats", get(metrics_view))
        .route("/sessions/{handle}/end", post(end_session))
        .route("/leases/release", post(release_lease))
        .route("/m/{id}/redeliver", post(redeliver))
        .route("/read-all", post(read_all))
        .route(
            "/dash.css",
            get(|| async {
                asset(
                    "text/css; charset=utf-8",
                    include_str!("../static/dash.css"),
                )
            }),
        )
        .route(
            "/dash.js",
            get(|| async {
                asset(
                    "text/javascript; charset=utf-8",
                    include_str!("../static/dash.js"),
                )
            }),
        )
}

fn asset(content_type: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, content_type)], body).into_response()
}

fn frame(state: &Shared, headers: &HeaderMap) -> Result<Frame> {
    let accept = headers
        .get(header::ACCEPT_LANGUAGE)
        .and_then(|h| h.to_str().ok());
    Ok(Frame {
        ru: crate::i18n::russian(state.store.language(), accept),
        refresh: state.store.thresholds().refresh,
        unseen: state.store.waiting_count(now())?,
    })
}

fn page(render: impl FnOnce() -> Result<String>) -> Response {
    match render() {
        Ok(html) => Html(html).into_response(),
        Err(e) => server_error(e),
    }
}

async fn now_view(State(state): State<Shared>, headers: HeaderMap) -> Response {
    page(|| {
        let f = frame(&state, &headers)?;
        let facts = state.store.dash_facts(now())?;
        let th = state.store.thresholds();
        let (active, quiet) = split_active(pulse(&facts, &th), facts.now, &th);
        Ok(now_page(f, &needs(&facts, &th), &active, &quiet, facts.now))
    })
}

async fn live_view(State(state): State<Shared>, headers: HeaderMap) -> Response {
    page(|| {
        let f = frame(&state, &headers)?;
        let facts = state.store.dash_facts(now())?;
        let th = state.store.thresholds();
        Ok(live_page(
            f,
            &live(&facts, &th),
            last_said(&facts),
            th.live_max_age,
            facts.now,
        ))
    })
}

async fn sessions_view(
    State(state): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let filter = SessionFilter {
        project: q.get("project").filter(|v| !v.is_empty()).cloned(),
        machine: q.get("machine").filter(|v| !v.is_empty()).cloned(),
    };
    page(|| {
        let f = frame(&state, &headers)?;
        let at = now();
        let facts = state.store.dash_facts(at)?;
        let th = state.store.thresholds();
        let forge = state.store.leases(at)?;
        Ok(sessions_page(f, &facts, &th, &forge, &filter))
    })
}

async fn metrics_view(
    State(state): State<Shared>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    page(|| {
        let f = frame(&state, &headers)?;
        let at = now();
        let mut th = state.store.thresholds();
        // `?period=` picks one of the offered periods; anything else is the configured one.
        let asked = q.get("period");
        if let Some((_, secs)) = th.periods().into_iter().find(|p| Some(&p.0) == asked) {
            th.stats_window = secs;
        }
        let facts = state.store.dash_facts_with(at, &th)?;
        let usage = state.store.dash_usage(at, &th)?;
        let (period, mut webhooks, _) = state.store.activity_since(th.window_start(at) - 1, at)?;
        // A delivery refused before its body was read names no repository.
        webhooks.retain(|w| w.repo != "?");
        let other = OtherLogs {
            refusals: &period.rejections,
            webhooks: &webhooks,
            wakes: &facts.wakes,
        };
        Ok(metrics_page(
            f,
            &usage,
            &delivery(&facts, &th),
            &other,
            &th,
            at,
        ))
    })
}

/// The page an action returns to; only the ones that have actions.
fn back(form: &HashMap<String, String>) -> Redirect {
    match form.get("back").map(String::as_str) {
        Some("/sessions") => Redirect::to("/sessions"),
        _ => Redirect::to("/"),
    }
}

fn foreign() -> Response {
    (StatusCode::FORBIDDEN, "foreign origin").into_response()
}

async fn end_session(
    State(state): State<Shared>,
    Path(handle): Path<String>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !same_origin(&headers) {
        return foreign();
    }
    match state.store.owner_end(&handle, now()) {
        Ok(_) => {
            state.notify("board".into());
            back(&form).into_response()
        }
        Err(e) => server_error(e),
    }
}

async fn release_lease(
    State(state): State<Shared>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !same_origin(&headers) {
        return foreign();
    }
    let field = |k: &str| form.get(k).map_or("", String::as_str);
    match state
        .store
        .owner_release(field("scope"), field("resource"), field("holder"), now())
    {
        Ok(_) => {
            state.notify("board".into());
            back(&form).into_response()
        }
        Err(e) => server_error(e),
    }
}

async fn redeliver(
    State(state): State<Shared>,
    Path(id): Path<i64>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !same_origin(&headers) {
        return foreign();
    }
    match state.store.owner_redeliver(id, now()) {
        Ok(_) => {
            state.notify("board".into());
            back(&form).into_response()
        }
        Err(e) => server_error(e),
    }
}

async fn read_all(
    State(state): State<Shared>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Response {
    if !same_origin(&headers) {
        return foreign();
    }
    let done = state.store.mark_all_read().and_then(|()| {
        let at = now();
        let items = state.store.notifications(at)?;
        state.store.mark_notifications_seen(&items, at)?;
        state.store.dismiss_waiting(at)
    });
    match done {
        Ok(()) => {
            state.notify("nav".into());
            back(&form).into_response()
        }
        Err(e) => server_error(e),
    }
}
