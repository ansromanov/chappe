//! The registry area: sessions and access tokens. The decisions (who may register what,
//! which handle, what a token list changes, how sessions are listed) stay in
//! `registry.rs` and `store.rs`; this is only what they read and write.

use crate::registry::{Filter, NewSession, Session};
use crate::store::{Agent, Result, TokenEntry};

/// A token as stored: the hash, never the token, and when it was last used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredToken {
    pub name: String,
    pub machine: String,
    pub tool: String,
    pub hash: Vec<u8>,
    pub last_used_at: Option<i64>,
}

/// Sessions and tokens. A method called outside [`crate::store::Store::atomic`] is its
/// own transaction.
pub trait RegistryStore {
    /// One session by its handle, ended or not.
    fn session(&self, handle: &str) -> Result<Option<Session>>;
    /// Sessions that have not left, seen after `now - GONE_AFTER_SECS` (stewards whenever),
    /// not gone for want of a process, matching `filter`. In no particular order.
    fn live_sessions(&self, filter: Filter<'_>, now: i64) -> Result<Vec<Session>>;
    /// The sessions of `branch` in `project` (stewards left out) of any state, seen after
    /// `seen_after`. In no particular order.
    fn branch_sessions(&self, project: &str, branch: &str, seen_after: i64)
    -> Result<Vec<Session>>;
    /// Deletes the records last seen before `seen_before` that left, or (not stewards)
    /// were last seen before `silent_before`.
    fn purge_sessions(&self, seen_before: i64, silent_before: i64) -> Result<()>;
    /// The handle of the session `agent` registered under `session_id` that has not left
    /// and was seen after `seen_after` (a steward whenever).
    fn find_registered(
        &self,
        agent: &Agent,
        new: &NewSession,
        seen_after: i64,
    ) -> Result<Option<String>>;
    /// Adds a session under `handle`, which must be free.
    fn insert_session(
        &self,
        handle: &str,
        agent: &Agent,
        new: &NewSession,
        steward: bool,
        now: i64,
    ) -> Result<()>;
    /// Registers `handle` again with `new`: roles, project, and name given by hand are replaced
    /// only by values given by hand; the process is there again.
    fn update_registered(
        &self,
        handle: &str,
        new: &NewSession,
        steward: bool,
        now: i64,
    ) -> Result<()>;
    /// Ends the live steward sessions of `agent` other than `keep`.
    fn end_other_stewards(&self, agent: &Agent, keep: &str, now: i64) -> Result<()>;
    /// The tools that have a live steward session.
    fn live_steward_tools(&self) -> Result<Vec<String>>;
    /// Ends the live steward sessions of `tool`.
    fn end_stewards_of_tool(&self, tool: &str, now: i64) -> Result<()>;
    /// Sets the name of the session unless it was given by hand.
    fn rename_unless_by_hand(&self, handle: &str, name: &str) -> Result<()>;
    /// Moves the session; absent values keep the old ones. Says whether anything changed.
    fn move_place(
        &self,
        handle: &str,
        worktree: Option<&str>,
        branch: Option<&str>,
    ) -> Result<bool>;
    /// Moves the session to `project` (which exists); nothing else of it changes. Says
    /// whether anything changed.
    fn move_project(&self, handle: &str, project: &str) -> Result<bool>;
    /// A signal from the session: seen now, its process is there, not idle.
    fn touch(&self, handle: &str, now: i64) -> Result<()>;
    /// Ends the session unless it has already ended.
    fn end_session(&self, handle: &str, now: i64) -> Result<()>;
    /// Every stored token.
    fn stored_tokens(&self) -> Result<Vec<StoredToken>>;
    /// Stores `entry` under its name (keeping the last use), first removing any other
    /// name that holds the same hash.
    fn replace_token(&self, entry: &TokenEntry, now: i64) -> Result<()>;
    /// Removes the token and ends the live steward sessions of its machine and tool.
    fn remove_token(&self, name: &str, now: i64) -> Result<()>;
    /// The name and the owner of the token with this hash.
    fn token_owner(&self, hash: &[u8; 32]) -> Result<Option<(String, Agent)>>;
    /// Notes a use of the token, unless the last one is later than `not_after`.
    fn touch_token(&self, name: &str, now: i64, not_after: i64) -> Result<()>;
}

/// The methods of [`RegistryStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &[
    "session",
    "live_sessions",
    "branch_sessions",
    "purge_sessions",
    "find_registered",
    "insert_session",
    "update_registered",
    "end_other_stewards",
    "live_steward_tools",
    "end_stewards_of_tool",
    "rename_unless_by_hand",
    "move_place",
    "move_project",
    "touch",
    "end_session",
    "stored_tokens",
    "replace_token",
    "remove_token",
    "token_owner",
    "touch_token",
];
