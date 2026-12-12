//! Taking a steward's notice offered to the project's developers: `POST /v1/pulls/take`.

use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use serde::Serialize;

use super::{ApiError, Authenticated};
use crate::messaging::{TakeError, TakeRequest};
use crate::store::now;
use crate::web::Shared;

#[derive(Serialize)]
pub(super) struct TakenView {
    /// The message that carried the notice.
    id: i64,
    pull: String,
    head: String,
    reason: String,
    project: String,
    topic: String,
}

impl From<TakeError> for ApiError {
    fn from(e: TakeError) -> Self {
        match e {
            TakeError::Invalid(why) => ApiError(StatusCode::UNPROCESSABLE_ENTITY, why),
            TakeError::NotFound(why) => ApiError(StatusCode::NOT_FOUND, why),
            TakeError::NotYours(why) => ApiError(StatusCode::FORBIDDEN, why),
            TakeError::Taken(why) => ApiError(StatusCode::CONFLICT, why),
            TakeError::Session(e) => e.into(),
            TakeError::Store(e) => e.into(),
        }
    }
}

/// The first session to take a notice offered to it owns it; the others get `409`.
pub(super) async fn take_pull(
    State(state): State<Shared>,
    Authenticated(agent): Authenticated,
    body: Result<Json<TakeRequest>, JsonRejection>,
) -> Result<Json<TakenView>, ApiError> {
    let Json(req) = body.map_err(|e| ApiError(StatusCode::UNPROCESSABLE_ENTITY, e.body_text()))?;
    let t = state.store.take_pull(&agent, &req, now())?;
    for topic in &t.swept {
        state.notify(topic.clone());
    }
    Ok(Json(TakenView {
        id: t.id,
        pull: t.pull,
        head: t.head,
        reason: t.reason,
        project: t.project,
        topic: t.topic,
    }))
}
