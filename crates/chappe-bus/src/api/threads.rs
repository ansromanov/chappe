//! A session's line in a thread: `POST /v1/threads/reply`.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{ApiError, Authenticated};
use crate::store::now;
use crate::web::Shared;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReplyRequest {
    handle: String,
    /// Any message of the thread.
    thread: i64,
    text: String,
}

#[derive(Serialize)]
pub(super) struct RepliedView {
    id: i64,
    /// The first message of the thread.
    thread: i64,
    project: String,
    topic: String,
    receivers: Vec<String>,
}

/// One line for the other sessions of a thread; nobody is woken.
pub(super) async fn reply(
    State(state): State<Shared>,
    Authenticated(agent): Authenticated,
    body: Result<Json<ReplyRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<RepliedView>), ApiError> {
    let Json(req) = body.map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.body_text()))?;
    let r = state
        .store
        .thread_reply(&agent, &req.handle, req.thread, &req.text, now())?;
    state.notify(format!("msg:{}/{}", r.project, r.topic));
    Ok((
        StatusCode::CREATED,
        Json(RepliedView {
            id: r.id,
            thread: r.thread,
            project: r.project,
            topic: r.topic,
            receivers: r.receivers,
        }),
    ))
}
