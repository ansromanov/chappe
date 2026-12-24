//! The usage area: the counters the host daemons report, and the facts `chappe review` reads.
//! Only numbers and short identifiers are kept, never a text. What the numbers mean and how
//! they are grouped is in `usage/`.

use crate::store::Result;

/// The counters of one session, subagent type and model in one hour (or, older than the
/// hourly retention, one day).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UsageRow {
    pub machine: String,
    pub tool: String,
    /// The id the tool gives the session.
    pub session: String,
    /// The type of the subagent; empty for the session itself.
    pub subagent: String,
    pub model: String,
    /// The start of the hour or day, Unix seconds.
    pub at: i64,
    /// The salted hash of the account; empty when not known.
    pub account: String,
    pub project: String,
    /// The handle of the session on the bus; empty for one that never registered.
    pub handle: String,
    pub input: i64,
    pub cache_read: i64,
    /// All tokens written to the cache.
    pub cache_write: i64,
    /// Of `cache_write`, what is kept for an hour.
    pub cache_write_1h: i64,
    pub output: i64,
    pub calls: i64,
    /// `SendMessage` calls.
    pub direct: i64,
    /// Of `direct`, what stayed inside the session: to or from its subagents.
    pub direct_sub: i64,
}

/// Messages a session sent through chappe in one hour or day.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BusRow {
    pub machine: String,
    pub tool: String,
    /// The tool's session id, or the handle when the session gave none.
    pub session: String,
    pub project: String,
    pub handle: String,
    pub at: i64,
    pub n: i64,
}

/// The last value of a limit window of an account in one hour.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LimitRow {
    pub account: String,
    pub tool: String,
    /// `five_hour` or `seven_day`.
    pub window: String,
    pub at: i64,
    /// Used share of the window, in thousandths.
    pub used_permille: i64,
    pub resets_at: i64,
    pub observed_at: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountRow {
    pub account: String,
    pub tool: String,
    pub plan: String,
    pub seen_at: i64,
}

/// A log format the daemon of a machine did not know.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FormatRow {
    pub machine: String,
    pub tool: String,
    pub version: String,
    pub seen_at: i64,
}

/// The asks of one project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AskOutcome {
    pub project: String,
    pub asks: i64,
    pub answered: i64,
    /// Unanswered ones whose time passed.
    pub expired: i64,
    /// Answered ones whose first answer came after the deadline.
    pub late: i64,
}

/// Wakes that failed, counted by machine, tool and reason. The reason stays in the service.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FailedWakes {
    pub machine: String,
    pub tool: String,
    pub reason: String,
    pub n: i64,
}

/// A method called outside [`crate::store::Store::atomic`] is its own transaction.
pub trait UsageStore {
    /// Stores counters. A row that is there keeps, per counter, the larger value, so the same
    /// report twice changes nothing; the handle and the project of a registered session are
    /// filled in from the sessions, except that a subagent keeps the project it reported.
    fn put_usage(&self, rows: &[UsageRow]) -> Result<()>;
    /// The rows at or after `since`, in no particular order.
    fn usage_since(&self, since: i64) -> Result<Vec<UsageRow>>;
    /// The messages sent through chappe at or after `since`.
    fn bus_since(&self, since: i64) -> Result<Vec<BusRow>>;
    /// Adds the hourly rows before `before` (the start of a day) into one row per day.
    fn roll_up_usage(&self, before: i64) -> Result<()>;
    /// Keeps the newest value of each account, window and hour.
    fn put_limits(&self, rows: &[LimitRow]) -> Result<()>;
    fn limits_since(&self, since: i64) -> Result<Vec<LimitRow>>;
    fn prune_limits(&self, before: i64) -> Result<()>;
    fn put_accounts(&self, rows: &[AccountRow]) -> Result<()>;
    fn accounts(&self) -> Result<Vec<AccountRow>>;
    fn put_formats(&self, rows: &[FormatRow]) -> Result<()>;
    fn formats_since(&self, since: i64) -> Result<Vec<FormatRow>>;
    /// The salt of the account hashes: `candidate` is stored when there is none yet.
    fn usage_salt(&self, candidate: &str) -> Result<String>;
    /// The asks sent at or after `since`, by project.
    fn ask_outcomes(&self, since: i64, now: i64) -> Result<Vec<AskOutcome>>;
    /// Refused messages at or after `since`, by project and reason.
    fn refusals_since(&self, since: i64) -> Result<Vec<(String, String, i64)>>;
    /// Wakes asked for at or after `since` that failed.
    fn failed_wakes_since(&self, since: i64) -> Result<Vec<FailedWakes>>;
}

/// The methods of [`UsageStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &[
    "put_usage",
    "usage_since",
    "bus_since",
    "roll_up_usage",
    "put_limits",
    "limits_since",
    "prune_limits",
    "put_accounts",
    "accounts",
    "put_formats",
    "formats_since",
    "usage_salt",
    "ask_outcomes",
    "refusals_since",
    "failed_wakes_since",
];
