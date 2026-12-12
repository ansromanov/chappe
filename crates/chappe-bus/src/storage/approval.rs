//! The approval area: the requests of agents for the owner to allow one action. The
//! decisions (the budget, what an expired request tells the agent) stay in
//! `messaging/approvals.rs`; this is only what they read and write.

use crate::messaging::{Approval, ApprovalState};
use crate::store::Result;

/// A new request, stored under the id of its card (a message).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewApproval<'a> {
    pub id: i64,
    pub handle: &'a str,
    pub project: &'a str,
    pub action: &'a str,
    pub target: &'a str,
    pub head: Option<&'a str>,
    pub created_at: i64,
    pub expires_at: i64,
}

/// What the budget of a session's requests counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ApprovalCounts {
    /// Requests that wait for a decision.
    pub pending: i64,
    /// Requests made after the `since` asked about.
    pub lately: i64,
}

/// Approval requests. A method called outside [`crate::store::Store::atomic`] is its own
/// transaction.
pub trait ApprovalStore {
    /// The pending requests whose time has come by `now`, oldest first.
    fn due_approvals(&self, now: i64) -> Result<Vec<Approval>>;
    /// Sets the state of request `id`, decided at `now`.
    fn set_approval_state(&self, id: i64, state: ApprovalState, now: i64) -> Result<()>;
    /// The pending requests of the session, and those it made after `since`.
    fn approval_counts(&self, handle: &str, since: i64) -> Result<ApprovalCounts>;
    /// Stores a request.
    fn add_approval(&self, new: &NewApproval<'_>) -> Result<()>;
    /// The request of the card `id`.
    fn approval(&self, id: i64) -> Result<Option<Approval>>;
    /// The requests that wait for a decision, oldest first.
    fn pending_approvals(&self) -> Result<Vec<Approval>>;
}

/// The methods of [`ApprovalStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &[
    "due_approvals",
    "set_approval_state",
    "approval_counts",
    "add_approval",
    "approval",
    "pending_approvals",
];
