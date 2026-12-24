//! The dashboard area: the reads of the owner's new pages and his actions on the queue. The
//! decisions (what needs attention, a project's state, the numbers) are pure functions in
//! `dash/`; this is only what they read and write.

use crate::store::Result;

/// A message with what became of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DashMessage {
    pub id: i64,
    pub project: String,
    pub topic: String,
    /// `announce`, `ask`, `answer`, `notice` or `owner`.
    pub kind: String,
    pub sender: String,
    pub sender_name: Option<String>,
    pub to_handle: Option<String>,
    pub target: Option<String>,
    pub text: String,
    pub created_at: i64,
    pub reply_by: Option<i64>,
    pub answers: Option<i64>,
    /// How many sessions it was queued for.
    pub deliveries: i64,
    /// Of them, how many read it.
    pub delivered: i64,
    /// Of them, how many it expired for unread.
    pub expired: i64,
    /// The first handover to a waiter.
    pub handed_at: Option<i64>,
    /// The first read.
    pub delivered_at: Option<i64>,
    /// The first answer.
    pub answered_at: Option<i64>,
}

/// The last thing the webhooks said of a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DashPull {
    /// `owner/name`, lowercase.
    pub repo: String,
    pub number: i64,
    pub branch: String,
    /// `open`, `red`, `merged` or `closed`.
    pub state: String,
    pub at: i64,
}

/// A method called outside [`crate::store::Store::atomic`] is its own transaction.
pub trait DashStore {
    /// The messages written after `since`, oldest first.
    fn dash_messages(&self, since: i64) -> Result<Vec<DashMessage>>;
    /// How many messages wait in each session's queue, by handle.
    fn dash_queued(&self) -> Result<Vec<(String, i64)>>;
    /// The pull requests seen after `since`, by repository and number.
    fn dash_pulls(&self, since: i64) -> Result<Vec<DashPull>>;
    /// Queues message `id` again for the sessions that have not read it, and says which. A
    /// message the queue would expire at once (its deadline passed, or older than the queue's
    /// lifetime) is left alone.
    fn requeue(&self, id: i64, now: i64) -> Result<Vec<String>>;
    /// The accepted deliveries of pull requests (opened, pushed, checks, merged) after `since`:
    /// repository and time, oldest first.
    fn dash_forge_events(&self, since: i64) -> Result<Vec<(String, i64)>>;
    /// Every session ever registered: handle, name and project, by handle.
    fn dash_names(&self) -> Result<Vec<(String, Option<String>, String)>>;
    /// The wakes by machine and outcome since `since`, counted only from the first wake through a
    /// listener on: what came before it was not recorded completely.
    fn dash_wakes(&self, since: i64) -> Result<Vec<crate::stats::WakeCount>>;
    /// The owner has read every topic.
    fn mark_all_read(&self) -> Result<()>;
}

/// The methods of [`DashStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &[
    "dash_messages",
    "dash_queued",
    "dash_pulls",
    "requeue",
    "mark_all_read",
    "dash_forge_events",
    "dash_names",
    "dash_wakes",
];
