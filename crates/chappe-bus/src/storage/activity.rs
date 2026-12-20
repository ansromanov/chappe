//! The activity area: the latest record of what each session does, and the pairs of
//! sessions told about a collision or introduced after a merge. The decisions (what a record keeps, who collides, when a
//! pair is told again) stay in `activity.rs` and `collision.rs`; this is only what they read
//! and write. A session's record is read with the session (`RegistryStore::session`); the
//! notes of a collision are left with `MessageStore::leave_note`.

use crate::activity::Activity;
use crate::store::Result;

/// What a session reported, as a collision is decided on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReportedEdits {
    pub handle: String,
    /// The top directory of the worktree the paths are relative to.
    pub root: Option<String>,
    pub repo: Option<String>,
    /// The paths edited this turn.
    pub files: Vec<String>,
    pub branch: Option<String>,
}

/// A path two sessions were told about: the repository, the path and the pair in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CollisionKey<'a> {
    pub repo: &'a str,
    pub path: &'a str,
    /// The lesser handle of the pair.
    pub a: &'a str,
    pub b: &'a str,
}

/// A collision told about a path: the repository as the hooks named it, the path, the pair in
/// order and when it was last told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToldCollision {
    pub repo: String,
    pub path: String,
    pub a: String,
    pub b: String,
    pub at: i64,
}

/// Activity records and told collisions. A method called outside
/// [`crate::store::Store::atomic`] is its own transaction.
pub trait ActivityStore {
    /// Replaces the record of session `handle` (nothing when there is no such session).
    fn set_activity(&self, handle: &str, record: &Activity) -> Result<()>;
    /// The sessions of `project` (not stewards) that have not left, were seen after
    /// `live_since` and reported a repository after `active_since`, by handle.
    fn reported_edits(
        &self,
        project: &str,
        live_since: i64,
        active_since: i64,
    ) -> Result<Vec<ReportedEdits>>;
    /// When the pair was last told about the path.
    fn collision_told(&self, key: &CollisionKey<'_>) -> Result<Option<i64>>;
    /// The pair is told about the path at `at`.
    fn record_collision(&self, key: &CollisionKey<'_>, at: i64) -> Result<()>;
    /// The collisions `handle` is a side of, last told at or after `since`, oldest first.
    fn collisions_of(&self, handle: &str, since: i64) -> Result<Vec<ToldCollision>>;
    /// Forgets the collisions told before `before`.
    fn forget_collisions(&self, before: i64) -> Result<()>;
    /// When the pair (in order) was introduced for the merged `head`.
    fn introduction_told(&self, a: &str, b: &str, head: &str) -> Result<Option<i64>>;
    /// The pair (in order) is introduced for the merged `head` at `at`.
    fn record_introduction(&self, a: &str, b: &str, head: &str, at: i64) -> Result<()>;
    /// Forgets the introductions made before `before`.
    fn forget_introductions(&self, before: i64) -> Result<()>;
}

/// The methods of [`ActivityStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &[
    "set_activity",
    "reported_edits",
    "collision_told",
    "record_collision",
    "collisions_of",
    "forget_collisions",
    "introduction_told",
    "record_introduction",
    "forget_introductions",
];
