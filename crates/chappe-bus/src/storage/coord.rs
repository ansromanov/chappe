//! The coordination area (#307): leases on resources, the sessions waiting for one, quiet
//! requests, watched pull requests and the lines told once. The decisions stay in
//! `coord.rs` and `coord/`; this is only what they read and write.

use crate::store::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Use,
    Exclusive,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Use => "use",
            Mode::Exclusive => "exclusive",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        [Mode::Use, Mode::Exclusive]
            .into_iter()
            .find(|m| m.as_str() == s)
    }
}

/// A lease. `scope` is the project of the resource, empty for a machine (`host:<name>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BusLease {
    pub scope: String,
    pub resource: String,
    pub holder: String,
    pub mode: Mode,
    pub since: i64,
    pub until: i64,
}

/// A session queued for a resource: the lease it wants and until when it waits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeaseWait {
    pub scope: String,
    pub resource: String,
    pub holder: String,
    pub mode: Mode,
    /// How long the lease is to be held, once granted.
    pub secs: i64,
    pub since: i64,
    pub give_up: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quiet {
    pub id: i64,
    /// The machine, without the `host:` prefix.
    pub host: String,
    pub asker: String,
    pub why: String,
    pub at: i64,
    pub by_at: i64,
    pub reported_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuietMember {
    pub handle: String,
    pub ready: bool,
    pub busy_until: Option<i64>,
}

/// The last thing the webhooks said of a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullSeen {
    /// `owner/name`, lowercase.
    pub repo: String,
    pub number: i64,
    pub branch: String,
    /// `open`, `red`, `merged` or `closed`.
    pub state: String,
    pub at: i64,
}

/// How many deliveries of a webhook the service used and how many it ignored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebhookUse {
    pub forge: String,
    pub repo: String,
    pub used: i64,
    pub ignored: i64,
}

/// A method called outside [`crate::store::Store::atomic`] is its own transaction.
pub trait CoordStore {
    /// Every lease, in force or not, by resource and holder.
    fn bus_leases(&self) -> Result<Vec<BusLease>>;
    /// Stores the lease, replacing the one its holder has on the resource.
    fn put_lease(&self, lease: &BusLease) -> Result<()>;
    fn drop_lease(&self, scope: &str, resource: &str, holder: &str) -> Result<bool>;
    /// Every wait, oldest first.
    fn lease_waits(&self) -> Result<Vec<LeaseWait>>;
    /// Stores the wait; a holder that waits already keeps its place.
    fn put_wait(&self, wait: &LeaseWait) -> Result<()>;
    fn drop_wait(&self, scope: &str, resource: &str, holder: &str) -> Result<()>;
    /// The quiets whose deadline is after `since`, oldest first.
    fn quiets(&self, since: i64) -> Result<Vec<Quiet>>;
    /// Stores a new quiet (its `id` and `reported_at` are ignored) and returns its number.
    fn add_quiet(&self, quiet: &Quiet) -> Result<i64>;
    fn report_quiet(&self, id: i64, at: i64) -> Result<()>;
    /// The members of the quiet, by handle.
    fn quiet_members(&self, id: i64) -> Result<Vec<QuietMember>>;
    fn put_quiet_member(&self, id: i64, member: &QuietMember) -> Result<()>;
    fn pull_seen(&self, repo: &str, number: i64) -> Result<Option<PullSeen>>;
    /// The pull requests of `branch` in `repo`, by number.
    fn pulls_on(&self, repo: &str, branch: &str) -> Result<Vec<PullSeen>>;
    fn put_pull_seen(&self, pull: &PullSeen) -> Result<()>;
    /// The sessions watching the pull request, by handle.
    fn watchers(&self, repo: &str, number: i64) -> Result<Vec<String>>;
    fn add_watch(&self, repo: &str, number: i64, handle: &str, at: i64) -> Result<()>;
    fn drop_watches(&self, repo: &str, number: i64) -> Result<()>;
    /// Notes `key`; says whether it is new.
    fn mark_told(&self, key: &str, at: i64) -> Result<bool>;
    fn forget_told(&self, key: &str) -> Result<()>;
    /// Forgets quiets, waits, watches, pull requests and told keys older than `before`.
    fn purge_coord(&self, before: i64) -> Result<()>;
    /// The webhooks of the deliveries after `since`, by repository.
    fn webhook_uses(&self, since: i64) -> Result<Vec<WebhookUse>>;
    /// The repositories with a file, by forge and name.
    fn repo_files(&self) -> Result<Vec<RepoFileRow>>;
    fn put_repo_file(&self, row: &RepoFileRow) -> Result<()>;
    fn drop_repo_file(&self, forge: &str, repo: &str) -> Result<()>;
}

/// The `.chappe.yaml` of a repository as the service took it from the default branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoFileRow {
    pub forge: String,
    /// `owner/name`, in lower case.
    pub repo: String,
    /// The name of the file.
    pub file: String,
    /// The text of the last version that was accepted; `None` when none was yet.
    pub good: Option<String>,
    /// Why the current version is refused.
    pub error: Option<String>,
    pub at: i64,
}

/// The methods of [`CoordStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &[
    "bus_leases",
    "put_lease",
    "drop_lease",
    "lease_waits",
    "put_wait",
    "drop_wait",
    "quiets",
    "add_quiet",
    "report_quiet",
    "quiet_members",
    "put_quiet_member",
    "pull_seen",
    "pulls_on",
    "put_pull_seen",
    "watchers",
    "add_watch",
    "drop_watches",
    "mark_told",
    "forget_told",
    "purge_coord",
    "webhook_uses",
    "repo_files",
    "put_repo_file",
    "drop_repo_file",
];
