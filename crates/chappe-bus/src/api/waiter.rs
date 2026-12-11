//! The waiter of an idle session: `POST /v1/wait` and its acknowledgement.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};

use super::{ApiError, Authenticated};
use crate::store::now;
use crate::wakes::WaitCall;
use crate::web::Shared;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct WaitRequest {
    handle: String,
    /// The first call of a waiter: the session's turn has just ended.
    #[serde(default)]
    start: bool,
    /// Seconds to wait for something to wake the session (at most 25).
    wait_secs: Option<u64>,
}

#[derive(Serialize)]
pub(super) struct WaitView {
    /// The messages to wake the session with; none when nothing came in time.
    text: Option<String>,
    message_ids: Vec<i64>,
}

/// The waiting read of the waiter of a session (`chappe hook claude Wait`).
pub(super) async fn wait_for_wake(
    State(state): State<Shared>,
    Authenticated(agent): Authenticated,
    body: Result<Json<WaitRequest>, JsonRejection>,
) -> Result<Json<WaitView>, ApiError> {
    let Json(req) = body.map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.body_text()))?;
    let wait = req.wait_secs.unwrap_or(0).min(25);
    let mut call = if req.start {
        WaitCall::Start
    } else {
        WaitCall::Poll
    };
    let mut waited = 0;
    loop {
        if let Some(woken) = state
            .store
            .wait_for_wake(&agent, &req.handle, call, now())?
        {
            for topic in woken.topics {
                state.notify(topic);
            }
            return Ok(Json(WaitView {
                text: Some(woken.text),
                message_ids: woken.message_ids,
            }));
        }
        if waited >= wait || *state.shutdown.borrow() {
            return Ok(Json(WaitView {
                text: None,
                message_ids: vec![],
            }));
        }
        call = WaitCall::Again;
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        waited += 1;
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AckRequest {
    handle: String,
    message_ids: Vec<i64>,
}

/// The hook of a waiter has printed what `/v1/wait` handed over: it is delivered now.
pub(super) async fn ack_wake(
    State(state): State<Shared>,
    Authenticated(agent): Authenticated,
    body: Result<Json<AckRequest>, JsonRejection>,
) -> Result<StatusCode, ApiError> {
    let Json(req) = body.map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.body_text()))?;
    state
        .store
        .ack_handed(&agent, &req.handle, &req.message_ids, now())?;
    Ok(StatusCode::NO_CONTENT)
}
