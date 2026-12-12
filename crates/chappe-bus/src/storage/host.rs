//! The host area: what the host daemon of each machine reports about its own setup, and the
//! facts the Hosts page reads beside it. The decisions (a machine's status, the health of each
//! harness) are pure functions in `hosts/health.rs`; this is only what they read and write.

use super::WakeState;
use crate::store::Result;

/// The last report of a machine's daemon, as stored: JSON the service checked and bounded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredHostReport {
    pub machine: String,
    pub reported_at: i64,
    pub body: String,
}

/// When the daemon of a machine last asked for work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostPoll {
    pub machine: String,
    pub last_poll: i64,
}

/// The newest wake of the sessions of one machine and tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastWake {
    pub machine: String,
    pub tool: String,
    /// When the wake was asked for.
    pub at: i64,
    pub state: WakeState,
    pub attempts: i64,
    pub note: Option<String>,
}

/// The newest signal (register, beat, inbox) of a session of one machine and tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolSignal {
    pub machine: String,
    pub tool: String,
    pub last_seen: i64,
}

/// Host reports and the facts of the Hosts page. A method called outside
/// [`crate::store::Store::atomic`] is its own transaction.
pub trait HostStore {
    /// Keeps the report of the daemon of `machine`, replacing the one before.
    fn put_host_report(&self, machine: &str, body: &str, now: i64) -> Result<()>;
    /// The last report of each machine's daemon, by machine.
    fn host_reports(&self) -> Result<Vec<StoredHostReport>>;
    /// When each machine's daemon last asked for work, by machine.
    fn host_polls(&self) -> Result<Vec<HostPoll>>;
    /// The newest wake of each machine and tool, of the sessions still stored, by machine
    /// and tool.
    fn last_wakes(&self) -> Result<Vec<LastWake>>;
    /// The newest signal of a session of each machine and tool, sessions that left
    /// included, by machine and tool.
    fn tool_signals(&self) -> Result<Vec<ToolSignal>>;
}

/// The methods of [`HostStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &[
    "put_host_report",
    "host_reports",
    "host_polls",
    "last_wakes",
    "tool_signals",
];
