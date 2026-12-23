//! The effective coordination policy.

use axum::Json;
use axum::extract::{Query, State};
use serde::{Deserialize, Serialize};

use super::Authenticated;
use crate::web::Shared;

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
