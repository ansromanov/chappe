//! `POST /v1/subagents`: a hook says that a subagent of a session works or has stopped.

use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;

use super::{ApiError, Authenticated};
use crate::store::now;
use crate::web::Shared;

pub(super) fn routes() -> Router<Shared> {
    Router::new().route("/v1/subagents", post(report_subagent))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubagentReport {
    handle: String,
    agent: String,
    #[serde(default)]
    done: bool,
}

async fn report_subagent(
    State(state): State<Shared>,
    Authenticated(agent): Authenticated,
    body: Result<Json<SubagentReport>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(req) = body.map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.body_text()))?;
    if state
        .store
        .subagent_seen(&agent, &req.handle, &req.agent, req.done, now())?
    {
        state.notify("board".into());
    }
    Ok(StatusCode::NO_CONTENT)
}
