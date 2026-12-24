//! The wake area: wakes, the host daemons that carry them out, the waiter of a session
//! and whether its process is there. The decisions (whether to wake, what a waiter or a
//! host is handed, what a reported outcome changes) stay in `wakes.rs` and `wakes/`; this
//! is only what they read and write.
//!
//! What a wake reads from and writes to the queue of a session (its deliveries, the notes
//! for the senders) is in [`super::MessageStore`]; a wake runs both in one `atomic`.

use crate::store::Result;

/// The state of a wake as stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeState {
    /// Asked for, not yet taken by a host.
    Pending,
    /// Taken by a host, which has until `not_before` to report.
    Claimed,
    /// Carried out, or nothing was left to carry.
    Done,
    /// Given up.
    Expired,
}

impl WakeState {
    pub fn as_str(self) -> &'static str {
        match self {
            WakeState::Pending => "pending",
            WakeState::Claimed => "claimed",
            WakeState::Done => "done",
            WakeState::Expired => "expired",
        }
    }

    pub fn parse(s: &str) -> Option<WakeState> {
        [
            WakeState::Pending,
            WakeState::Claimed,
            WakeState::Done,
            WakeState::Expired,
        ]
        .into_iter()
        .find(|w| w.as_str() == s)
    }
}

/// A stored wake, as far as the decisions need it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredWake {
    pub id: i64,
    pub handle: String,
    pub state: WakeState,
    pub attempts: i64,
}

/// A change of a wake: the new state, and the columns it sets (`None` keeps the stored value).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WakeUpdate<'a> {
    pub state: WakeState,
    pub note: Option<&'a str>,
    pub attempts: Option<i64>,
    pub not_before: Option<i64>,
}

/// What the waiter columns of a session that has not left say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaiterSeen {
    /// When its waiter last asked.
    pub waiter_seen: Option<i64>,
    /// When its waiter last found its turn ended.
    pub idle_since: Option<i64>,
    pub last_seen: i64,
}

/// A session the host daemon of its machine reports processes for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessRecord {
    pub handle: String,
    pub session_id: String,
    pub process_gone_at: Option<i64>,
}

/// Wakes, hosts, waiters and processes. A method called outside
/// [`crate::store::Store::atomic`] is its own transaction.
pub trait WakeStore {
    /// Notes that the host daemon of `machine` asked for work now.
    fn host_seen(&self, machine: &str, now: i64) -> Result<()>;
    /// When the host daemon of `machine` last asked for work, if it ever did.
    fn host_last_poll(&self, machine: &str) -> Result<Option<i64>>;
    /// The waiter columns of the session, unless it has left.
    fn waiter(&self, handle: &str) -> Result<Option<WaiterSeen>>;
    /// The first call of a waiter: seen now, idle since now, its process is there.
    fn waiter_started(&self, handle: &str, now: i64) -> Result<()>;
    /// A later call of the same waiter: it is alive.
    fn waiter_polled(&self, handle: &str, now: i64) -> Result<()>;
    /// The waiter handed the session its messages: it is not idle any more.
    fn end_idle(&self, handle: &str) -> Result<()>;
    /// The sessions of `machine` and `tool` that told their session id, are not stewards,
    /// have not left and were seen after `seen_after`.
    fn process_records(
        &self,
        machine: &str,
        tool: &str,
        seen_after: i64,
    ) -> Result<Vec<ProcessRecord>>;
    /// Notes that the host daemon saw a live process of the session now.
    fn set_alive(&self, handle: &str, now: i64) -> Result<()>;
    /// Sets when the process of the session was found missing (`None`: it is there).
    fn set_process_gone(&self, handle: &str, at: Option<i64>) -> Result<()>;
    /// Why the session cannot be woken, if a wake of it failed for good.
    fn wake_blocked(&self, handle: &str) -> Result<Option<String>>;
    /// Marks the session as one that cannot be woken (`None`: it can again).
    fn set_wake_blocked(&self, handle: &str, reason: Option<&str>) -> Result<()>;
    /// When the newest wake of the session was added, in any state.
    fn last_wake_at(&self, handle: &str) -> Result<Option<i64>>;
    /// Deletes the finished wakes (done, expired) added before `before`; says how many.
    fn purge_wakes(&self, before: i64) -> Result<usize>;
    /// The oldest wake of the session that is pending or claimed.
    fn open_wake(&self, handle: &str) -> Result<Option<StoredWake>>;
    /// Wakes of the session created after `since` that are pending, claimed or done.
    fn wakes_since(&self, handle: &str, since: i64) -> Result<i64>;
    /// Adds a wake of the session created now, due now.
    fn add_wake(&self, handle: &str, state: WakeState, note: Option<&str>, now: i64) -> Result<()>;
    /// Pending or claimed wakes created at or before `created_by`, oldest first.
    fn stale_wakes(&self, created_by: i64) -> Result<Vec<StoredWake>>;
    /// Pending or claimed wakes of the sessions of `machine` due by `now`, oldest first,
    /// at most `limit`.
    fn due_wakes(&self, machine: &str, now: i64, limit: usize) -> Result<Vec<StoredWake>>;
    /// One wake by its id.
    fn wake(&self, id: i64) -> Result<Option<StoredWake>>;
    /// Changes the wake.
    fn update_wake(&self, id: i64, update: WakeUpdate<'_>) -> Result<()>;
    /// Keeps the outcome of a wake with the machine that reported it, dropping old entries.
    fn log_wake(&self, machine: &str, outcome: &str, now: i64) -> Result<()>;
}

/// The methods of [`WakeStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &[
    "host_seen",
    "host_last_poll",
    "waiter",
    "waiter_started",
    "waiter_polled",
    "end_idle",
    "process_records",
    "set_alive",
    "set_process_gone",
    "wake_blocked",
    "set_wake_blocked",
    "last_wake_at",
    "purge_wakes",
    "open_wake",
    "wakes_since",
    "add_wake",
    "stale_wakes",
    "due_wakes",
    "wake",
    "update_wake",
    "log_wake",
];
