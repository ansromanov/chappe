//! The notification area: what the owner's list of critical conditions reads, and which of
//! its items the owner has seen. The decisions (which conditions are listed, their keys and
//! texts) stay in `notifications.rs`; this is only what they read and write.

use std::collections::HashSet;

use crate::store::Result;

/// A question of an agent to the owner (`chappe owner`), with the sender as shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerQuestion {
    pub id: i64,
    pub project: String,
    pub topic: String,
    /// The sender's name when it was sent, else its handle.
    pub who: String,
    pub text: String,
    pub at: i64,
}

/// A topic with what the loop guard's pause is keyed and dated by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopicMark {
    pub project: String,
    pub topic: String,
    /// The id of the owner's last message in it, 0 when there is none.
    pub owner_last: i64,
    /// When its last message was written, if it has any.
    pub last_at: Option<i64>,
}

/// An ask that was closed without an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosedAsk {
    pub id: i64,
    /// The sender's name when it was sent, else its handle.
    pub from: String,
    /// The session or the target it was sent to, `?` when neither is known.
    pub to: String,
    pub at: i64,
}

/// A machine whose host daemon last asked for work at `last_poll`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SilentHost {
    pub machine: String,
    pub last_poll: i64,
}

/// What the owner's notifications read and the keys the owner has seen. A method called
/// outside [`crate::store::Store::atomic`] is its own transaction.
pub trait NotificationStore {
    /// The questions to the owner written after `since` that are not approval cards and
    /// after which the owner has not written in their topic, by id.
    fn open_owner_questions(&self, since: i64) -> Result<Vec<OwnerQuestion>>;
    /// Every topic, by project and name.
    fn topic_marks(&self) -> Result<Vec<TopicMark>>;
    /// The asks closed without an answer after `since`, by id.
    fn closed_asks(&self, since: i64) -> Result<Vec<ClosedAsk>>;
    /// The hosts that last asked for work before `quiet_before` while their machine has a
    /// session (not a steward) that has not left and was seen after `live_since`, by machine.
    fn silent_hosts(&self, quiet_before: i64, live_since: i64) -> Result<Vec<SilentHost>>;
    /// The keys of the items the owner has seen.
    fn seen_keys(&self) -> Result<HashSet<String>>;
    /// The owner saw the items `keys` at `at`.
    fn mark_seen(&self, keys: &[&str], at: i64) -> Result<()>;
    /// Forgets the keys last seen before `before`.
    fn forget_seen(&self, before: i64) -> Result<()>;
}

/// The methods of [`NotificationStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &[
    "open_owner_questions",
    "topic_marks",
    "closed_asks",
    "silent_hosts",
    "seen_keys",
    "mark_seen",
    "forget_seen",
];
