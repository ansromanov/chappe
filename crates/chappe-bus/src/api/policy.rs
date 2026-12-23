//! The effective coordination policy, and the effective values of one repository (#313:
//! `chappe config show` and `chappe doctor`).

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use super::Authenticated;
use crate::web::{Shared, server_error};

#[derive(Deserialize)]
pub(super) struct PolicyQuery {
    project: Option<String>,
}

#[derive(Serialize)]
pub(super) struct PolicyRow {
    name: &'static str,
    value: i64,
    source: String,
}

/// The effective policy, for a project or for all of them.
pub(super) async fn view(
    State(state): State<Shared>,
    _: Authenticated,
    Query(q): Query<PolicyQuery>,
) -> Json<Vec<PolicyRow>> {
    let policy = state.store.policy();
    Json(
        crate::policy::SETTINGS
            .iter()
            .map(|s| {
                let project = q.project.as_deref().filter(|_| s.per_project);
                let (value, source) = policy.lookup(project, s.name);
                PolicyRow {
                    name: s.name,
                    value,
                    source: source.label(),
                }
            })
            .collect(),
    )
}

#[derive(Deserialize)]
pub(super) struct RepoQuery {
    repo: String,
}

pub(super) async fn repository(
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
