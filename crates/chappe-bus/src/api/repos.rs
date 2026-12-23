//! The effective values of a repository (#313): `chappe config show` and `chappe doctor`.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;

use super::Authenticated;
use crate::web::{Shared, server_error};

#[derive(Deserialize)]
struct RepoQuery {
    repo: String,
}

pub(super) fn routes() -> Router<Shared> {
    Router::new().route("/v1/repository", get(view))
}

async fn view(
    State(state): State<Shared>,
    _: Authenticated,
    Query(q): Query<RepoQuery>,
) -> Response {
    let named = q.repo.len() <= 200
        && q.repo
            .split_once('/')
            .is_some_and(|(owner, name)| !owner.is_empty() && !name.is_empty());
    if !named {
        return (StatusCode::BAD_REQUEST, "repo: OWNER/NAME").into_response();
    }
    match state.store.repository_view(&q.repo) {
        Ok(view) => Json(view).into_response(),
        Err(e) => server_error(e),
    }
}
