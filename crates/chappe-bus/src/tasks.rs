//! The task board (ADR 0002): a read-only view of the forge's issues and pull requests and of
//! chappe's claims. The facts come only from signed webhooks (`issues` and `pull_request`)
//! and are kept as a cache; what the board shows is decided when it is drawn, by the pure
//! functions of [`board`]. Nothing is written back to the forge and nothing reaches an agent.
//! The page is in `html/tasks.rs`, the JSON at `GET /tasks.json`.

pub mod board;
pub mod facts;

use serde::Serialize;

use crate::forge::project_of;
use crate::registry::Filter;
use crate::storage::Tx;
use crate::store::{Result, Store};
use board::{ProjectTasks, board_in};
use facts::TaskChange;

/// A closed issue or pull request is kept this long after its last event.
const KEEP_CLOSED_SECS: i64 = 7 * 86_400;

/// The JSON of `GET /tasks.json`: its shape is stable (a golden test holds it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TasksView {
    /// When the view was made; every time in it is a Unix time in seconds.
    pub now: i64,
    /// Whether the webhook receivers are on (a webhook secret is set).
    pub receiving: bool,
    /// The first sighting of the oldest task kept: the board knows nothing older (it is not
    /// backfilled from the forge).
    pub seen_since: Option<i64>,
    pub projects: Vec<ProjectTasks>,
}

/// Keeps what a signed delivery says of a task, and forgets closed tasks that are old. A task
/// of a repository that names no project is not kept.
pub(crate) fn keep(tx: &dyn Tx, change: &TaskChange, now: i64) -> Result<()> {
    tx.forget_closed_tasks(now - KEEP_CLOSED_SECS)?;
    if project_of(change.repo()).is_none() {
        return Ok(());
    }
    match change {
        TaskChange::Seen(fact) => tx.record_task(fact, now),
        TaskChange::Gone {
            forge,
            repo,
            number,
            kind,
        } => tx.forget_task(forge, repo, *number, *kind),
    }
}

impl Store {
    /// The task board at `now`: of every project, or of `project` alone.
    pub fn task_board(
        &self,
        now: i64,
        receiving: bool,
        project: Option<&str>,
    ) -> Result<TasksView> {
        let tasks = self.task_area().tasks()?;
        let claims = self.claims()?;
        let sessions = self.registry().live_sessions(Filter::default(), now)?;
        let policy = self.policy();
        let mut projects = board_in(&tasks, &claims, &sessions, now, &|r| policy.project_of(r));
        if let Some(project) = project {
            projects.retain(|p| p.project == project);
        }
        Ok(TasksView {
            now,
            receiving,
            seen_since: tasks.iter().map(|t| t.first_seen).min(),
            projects,
        })
    }
}

#[cfg(test)]
mod golden_tests;
