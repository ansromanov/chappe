//! The task area (ADR 0002): a cache of the facts of issues and pull requests that signed
//! webhooks carried. Nothing else writes it, nothing reads it for a decision, and dropping it
//! loses nothing the next events do not bring back. What the board shows is computed from it
//! in `tasks/board.rs`; this is only what is kept.

use crate::store::Result;
use crate::tasks::facts::{TaskFact, TaskKind};

/// A task as kept: the facts of its last event, when it was first seen and when its last
/// event arrived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredTask {
    pub fact: TaskFact,
    pub first_seen: i64,
    pub updated_at: i64,
}

/// The cache of tasks. A method called outside [`crate::store::Store::atomic`] is its own
/// transaction.
pub trait TaskStore {
    /// Keeps the facts of a task, replacing the ones before; the first sighting stays.
    fn record_task(&self, fact: &TaskFact, at: i64) -> Result<()>;
    /// Forgets a task that left its repository.
    fn forget_task(&self, forge: &str, repo: &str, number: i64, kind: TaskKind) -> Result<()>;
    /// Forgets the closed and merged tasks whose last event came before `before`.
    fn forget_closed_tasks(&self, before: i64) -> Result<()>;
    /// Every task kept, by forge, repository, number and kind.
    fn tasks(&self) -> Result<Vec<StoredTask>>;
}

/// The methods of [`TaskStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &["record_task", "forget_task", "forget_closed_tasks", "tasks"];

/// A list of names as one column: one per line (a name is one line, see `tasks::facts`).
pub(crate) fn join_names(names: &[String]) -> String {
    names.join("\n")
}

pub(crate) fn split_names(column: &str) -> Vec<String> {
    column
        .lines()
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .collect()
}

/// Issue numbers as one column: comma-separated.
pub(crate) fn join_numbers(numbers: &[i64]) -> String {
    numbers
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

pub(crate) fn split_numbers(column: &str) -> Vec<i64> {
    column.split(',').filter_map(|n| n.parse().ok()).collect()
}
