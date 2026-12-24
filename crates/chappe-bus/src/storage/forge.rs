//! The forge area: the ledger of webhook deliveries, leases on resources, claims of issues,
//! the counted activity (merged pull requests, claimed issues), the state of each default
//! branch and the digests written. The decisions (what a comment means, when a lease is
//! announced, when `main` turned red or green, what a digest says) stay in `forge.rs` and
//! `forge/lease.rs`; this is only what they read and write. The lines of the `events`
//! topic are messages: they are written with `MessageStore`.

use std::collections::HashMap;

use crate::dormant::BranchPull;
use crate::forge::{Claim, Lease, LeaseKind};
use crate::store::Result;

/// What is old enough to forget: deliveries seen before `deliveries`, leases that ran out
/// and claims made before `leases`, activity counted before `activity`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForgeHorizon {
    pub deliveries: i64,
    pub leases: i64,
    pub activity: i64,
}

/// What the forge's activity counts: a merged pull request or a claimed issue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ForgeActivity {
    Merged,
    Claimed,
}

impl ForgeActivity {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ForgeActivity::Merged => "merged",
            ForgeActivity::Claimed => "claimed",
        }
    }
}

/// A lease record as it is stored, from the comment `comment_id` of the issue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewLease<'a> {
    pub repo: &'a str,
    pub issue: i64,
    pub comment_id: i64,
    pub title: &'a str,
    pub kind: LeaseKind,
    pub agent: &'a str,
    pub action: Option<&'a str>,
    pub result: Option<&'a str>,
    pub starts: Option<i64>,
    pub until: i64,
    pub created_at: i64,
}

/// What announcing a lease record needs to know.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeaseFacts {
    /// A record of this comment is stored already (it was announced).
    pub seen: bool,
    /// What the agent held in the issue before this record: its latest earlier record.
    pub before: Option<LeaseKind>,
}

/// A claim of an issue as it is stored, from the comment `comment_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewClaim<'a> {
    pub repo: &'a str,
    pub issue: i64,
    pub comment_id: i64,
    pub title: &'a str,
    pub agent: Option<&'a str>,
    pub worktree: Option<&'a str>,
    pub branch: Option<&'a str>,
    pub at: i64,
}

/// A day of a project that has activity and no digest yet, with what the digest sums up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DueDigest {
    pub project: String,
    /// Days since 1970-01-01.
    pub day: i64,
    /// The references of the merged pull requests, by number.
    pub merged: Vec<String>,
    pub claimed: usize,
}

/// The forge's ledgers. A method called outside [`crate::store::Store::atomic`] is its own
/// transaction.
pub trait ForgeStore {
    /// Forgets the deliveries, leases, claims and activity older than `horizon` says.
    fn forget_forge_before(&self, horizon: &ForgeHorizon) -> Result<()>;
    /// Notes delivery `id`; says whether it is new (forges redeliver).
    fn note_delivery(&self, id: &str, at: i64) -> Result<bool>;
    /// Forgets the lease and the claim read from comment `comment_id` of `repo`.
    fn forget_comment(&self, repo: &str, comment_id: i64) -> Result<()>;
    /// Stores a claim; an edited comment replaces its title, agent, worktree and branch.
    fn record_claim(&self, claim: &NewClaim<'_>) -> Result<()>;
    /// Releases the held claims of the issue: those of `agent`, or of nobody named; all of
    /// them when `agent` is `None`.
    fn release_claims(&self, repo: &str, issue: i64, agent: Option<&str>) -> Result<()>;
    /// Counts `reference` once as `kind` of `project` at `at`; counted before, it stays.
    fn count_activity(
        &self,
        kind: ForgeActivity,
        repo: &str,
        reference: &str,
        project: &str,
        at: i64,
    ) -> Result<()>;
    /// What announcing the record of comment `comment_id` by `agent` needs to know.
    fn lease_facts(
        &self,
        repo: &str,
        issue: i64,
        agent: &str,
        comment_id: i64,
    ) -> Result<LeaseFacts>;
    /// Stores a lease record; an edited comment replaces all but its issue and creation.
    fn record_lease(&self, lease: &NewLease<'_>) -> Result<()>;
    /// The held claims of `branch` in `repo` are merged; says how many there were.
    fn mark_branch_merged(&self, repo: &str, branch: &str) -> Result<usize>;
    /// Notes that the pull request of `branch` in `project` is open or closed (merged
    /// included); what the checks said stays.
    fn note_branch_pull(&self, project: &str, branch: &str, open: bool, at: i64) -> Result<()>;
    /// Notes that the last run of `branch` passed or failed; nothing for a branch without a
    /// noted pull request.
    fn note_branch_checks(&self, project: &str, branch: &str, green: bool) -> Result<()>;
    /// The pull request of `branch` in `project`, if a webhook noted one.
    fn branch_pull(&self, project: &str, branch: &str) -> Result<Option<BranchPull>>;
    /// The workflows of `repo` whose last run on the default branch failed, by name.
    fn red_workflows(&self, repo: &str) -> Result<Vec<String>>;
    /// The last run of `workflow` on the default branch of `repo` failed (`red`) or passed.
    fn set_main_state(&self, repo: &str, workflow: &str, red: bool, since: i64) -> Result<()>;
    /// The leases in force at `now`: the last record of an agent in an issue, unless it is
    /// a release or ran out; by `until`, repository and issue.
    fn leases_in_force(&self, now: i64) -> Result<Vec<Lease>>;
    /// The claims that are held or whose pull request was merged, oldest first.
    fn open_claims(&self) -> Result<Vec<Claim>>;
    /// The days from `from_day` to before `today` that have activity and no digest, by day
    /// and project.
    fn due_digests(&self, today: i64, from_day: i64) -> Result<Vec<DueDigest>>;
    /// The digest of the day of `project` is written. The day must not have one yet.
    fn record_digest(&self, project: &str, day: i64) -> Result<()>;
    /// Merged pull requests and wakes (by the session's project) after `since`, by project.
    fn activity_counts(&self, since: i64) -> Result<HashMap<String, (i64, i64)>>;
    /// Keeps a webhook delivery: what came and how it ended, never what it said. Forgets
    /// the deliveries kept more than a month before `now`, but the newest of each repository.
    fn log_webhook(
        &self,
        forge: &str,
        repo: &str,
        event: &str,
        outcome: &str,
        now: i64,
    ) -> Result<()>;
    /// When the last delivery of the repository (`owner/name`, lowercase) came, whatever
    /// its case in the log; `None` when none ever did.
    fn webhook_last(&self, repo: &str) -> Result<Option<i64>>;
}

/// The methods of [`ForgeStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &[
    "forget_forge_before",
    "note_delivery",
    "forget_comment",
    "record_claim",
    "release_claims",
    "count_activity",
    "lease_facts",
    "record_lease",
    "mark_branch_merged",
    "note_branch_pull",
    "note_branch_checks",
    "branch_pull",
    "red_workflows",
    "set_main_state",
    "leases_in_force",
    "open_claims",
    "due_digests",
    "record_digest",
    "activity_counts",
    "log_webhook",
    "webhook_last",
];
