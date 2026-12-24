//! Leases, quiet requests and watched pull requests (#307).

use axum::extract::rejection::JsonRejection;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use super::{ApiError, Authenticated};
use crate::coord::{LeaseRequest, Lent, Watched};
use crate::message::format_hm;
use crate::policy::duration;
use crate::registry::Session;
use crate::storage::{BusLease, Mode};
use crate::store::now;
use crate::web::Shared;

pub(super) fn routes() -> Router<Shared> {
    Router::new()
        .route("/v1/leases", get(list).post(take))
        .route("/v1/leases/release", post(release))
        .route("/v1/quiet", post(quiet))
        .route("/v1/quiet/answer", post(quiet_answer))
        .route("/v1/watch", post(watch))
}

/// The lines of the briefing of a new session: the leases of others, and why it may have
/// been restarted.
pub(super) fn brief(out: &mut String, me: &Session, held: &[BusLease], restart: Option<String>) {
    for l in held.iter().filter(|l| l.holder != me.handle) {
        out.push_str(&format!(
            "Resource \"{}\" leased ({}): {}, until {} UTC.\n",
            l.resource,
            l.mode.as_str(),
            l.holder,
            format_hm(l.until),
        ));
    }
    if let Some(line) = restart {
        out.push_str(&line);
        out.push('\n');
    }
}

/// What the client prints.
#[derive(Serialize)]
struct Said {
    /// Whether the request got what it asked for.
    ok: bool,
    text: String,
}

fn said(ok: bool, text: String) -> Json<Said> {
    Json(Said { ok, text })
}

type Body<T> = Result<Json<T>, JsonRejection>;

fn read<T>(body: Body<T>) -> Result<T, ApiError> {
    body.map(|Json(v)| v)
        .map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.body_text()))
}

/// `30m`, `2h`.
fn secs(name: &str, text: &str) -> Result<i64, ApiError> {
    duration(text).ok_or_else(|| {
        ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("{name}: a time like 30m or 2h"),
        )
    })
}

fn refresh(state: &Shared) -> Result<(), ApiError> {
    for page in state.store.sweep_coordination(now())? {
        state.notify(page);
    }
    state.notify("board".into());
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Take {
    handle: String,
    resource: String,
    mode: String,
    #[serde(rename = "for")]
    held_for: String,
    wait: Option<String>,
}

async fn take(
    State(state): State<Shared>,
    Authenticated(agent): Authenticated,
    body: Body<Take>,
) -> Result<Json<Said>, ApiError> {
    let req = read(body)?;
    let mode = Mode::parse(&req.mode).ok_or_else(|| {
        ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "mode: use or exclusive".into(),
        )
    })?;
    let request = LeaseRequest {
        resource: &req.resource,
        mode,
        secs: secs("--for", &req.held_for)?,
        wait_secs: req.wait.map(|w| secs("--wait", &w)).transpose()?,
    };
    let lent = state.store.lease(&agent, &req.handle, request, now())?;
    refresh(&state)?;
    Ok(match lent {
        Lent::Granted { until } => said(
            true,
            format!(
                "{} is yours ({}) until {} UTC",
                req.resource,
                mode.as_str(),
                format_hm(until)
            ),
        ),
        Lent::Refused { why } => said(
            false,
            format!("refused: {why}. `--wait 30m` queues for it."),
        ),
        Lent::Queued { why } => said(
            true,
            format!("queued: {why}. You are told (and woken) when it is yours."),
        ),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    handle: String,
    resource: String,
}

async fn release(
    State(state): State<Shared>,
    Authenticated(agent): Authenticated,
    body: Body<Release>,
) -> Result<Json<Said>, ApiError> {
    let req = read(body)?;
    let held = state
        .store
        .release(&agent, &req.handle, &req.resource, now())?;
    refresh(&state)?;
    Ok(match held {
        true => said(true, format!("{} released", req.resource)),
        false => said(false, format!("you held no lease on {}", req.resource)),
    })
}

#[derive(Deserialize)]
struct ListQuery {
    project: Option<String>,
}

async fn list(
    State(state): State<Shared>,
    Authenticated(_): Authenticated,
    Query(q): Query<ListQuery>,
) -> Result<Json<Said>, ApiError> {
    let project = q.project.as_deref();
    let mut lines: Vec<String> = state
        .store
        .bus_leases_of(project, now())?
        .iter()
        .map(|l| {
            format!(
                "{}  {}  {}  until {} UTC{}",
                l.resource,
                l.mode.as_str(),
                l.holder,
                format_hm(l.until),
                scope_note(&l.scope)
            )
        })
        .collect();
    lines.extend(state.store.lease_queue(project, now())?.iter().map(|w| {
        format!(
            "{}  {} waits ({}){}",
            w.resource,
            w.holder,
            w.mode.as_str(),
            scope_note(&w.scope)
        )
    }));
    if lines.is_empty() {
        lines.push("no leases".into());
    }
    if let Some(project) = project {
        let declared = state.store.policy().resources(project).join(", ");
        if !declared.is_empty() {
            lines.push(format!(
                "resources of {project}: {declared}; and host:<name>"
            ));
        }
    }
    Ok(said(true, lines.join("\n")))
}

fn scope_note(scope: &str) -> String {
    match scope {
        "" => String::new(),
        p => format!("  [{p}]"),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Quiet {
    handle: String,
    host: String,
    by: String,
    why: String,
}

async fn quiet(
    State(state): State<Shared>,
    Authenticated(agent): Authenticated,
    body: Body<Quiet>,
) -> Result<Json<Said>, ApiError> {
    let req = read(body)?;
    let by = secs("--by", &req.by)?;
    let asked = state
        .store
        .quiet(&agent, &req.handle, &req.host, by, &req.why, now())?;
    refresh(&state)?;
    let text = match asked.asked.len() {
        0 => format!("quiet #{}: nobody else is there, all ready", asked.id),
        n => format!(
            "quiet #{}: asked {n} session(s): {}. You are told once: when all are ready, or at {} UTC who is not.",
            asked.id,
            asked.asked.join(", "),
            format_hm(asked.by_at)
        ),
    };
    Ok(said(true, text))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    handle: String,
    id: Option<i64>,
    /// Absent: ready.
    busy_for: Option<String>,
}

async fn quiet_answer(
    State(state): State<Shared>,
    Authenticated(agent): Authenticated,
    body: Body<Answer>,
) -> Result<Json<Said>, ApiError> {
    let req = read(body)?;
    let busy = req.busy_for.map(|t| secs("--for", &t)).transpose()?;
    let ids = state
        .store
        .quiet_answer(&agent, &req.handle, req.id, busy, now())?;
    refresh(&state)?;
    let ids: Vec<String> = ids.iter().map(|i| format!("#{i}")).collect();
    let how = match busy {
        Some(secs) => format!("busy until {}", format_hm(now() + secs)),
        None => "ready".into(),
    };
    Ok(said(true, format!("quiet {}: {how}", ids.join(", "))))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Watch {
    handle: String,
    pull: String,
}

/// `3d`, `5h`, `12m`: how long ago something was.
fn ago(secs: i64) -> String {
    match secs {
        s if s >= 86_400 => format!("{}d", s / 86_400),
        s if s >= 3600 => format!("{}h", s / 3600),
        s => format!("{}m", s / 60),
    }
}

async fn watch(
    State(state): State<Shared>,
    Authenticated(agent): Authenticated,
    body: Body<Watch>,
) -> Result<Json<Said>, ApiError> {
    let req = read(body)?;
    let text = match state.store.watch(&agent, &req.handle, &req.pull, now())? {
        Watched::Already(state) => format!("{} is {state} already; nothing to wait for", req.pull),
        Watched::Waiting { quiet_since: None } => format!(
            "watching {}: you are told once, when it is merged, closed or red",
            req.pull
        ),
        Watched::Waiting {
            quiet_since: Some(last),
        } => format!(
            "watching {}: you are told once, when it is merged, closed or red. Note: the last webhook of its repository came {} ago, so nothing may come",
            req.pull,
            ago(now() - last)
        ),
    };
    Ok(said(true, text))
}
