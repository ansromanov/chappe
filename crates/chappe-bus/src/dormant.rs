//! The dormant claim on a branch: the session that last worked on it, once it has left or
//! expired.
//!
//! Agents routinely end a turn right after pushing, before the checks finish, so by the time
//! a pull request turns red its session is gone. For a day after that its record keeps the
//! claim: a message to the branch goes to it, and the host of its machine is asked to resume
//! it (`claude --resume <session id>` in its worktree) under the usual wake limits. Nothing is
//! stored for it: the claim is the session's own record, so a session that registers on the
//! branch again takes it over by being the newest one, and the claim expires by the clock.

use crate::registry::{GONE_AFTER_SECS, Session};

/// How long a session that has ended keeps its claim on the branch.
pub const DORMANT_SECS: i64 = 24 * 60 * 60;

/// How far back the records of a branch are looked at: a session that expired by silence
/// ended [`GONE_AFTER_SECS`] after its last signal and keeps the claim [`DORMANT_SECS`] more.
pub const LOOKBACK_SECS: i64 = GONE_AFTER_SECS + DORMANT_SECS;

/// When the session ends or ended: when it left, or a day after its last signal.
pub fn ended_at_of(s: &Session) -> i64 {
    s.left_at.unwrap_or(s.last_seen + GONE_AFTER_SECS)
}

/// Whether the host may resume `s` for a message to its branch at `now`: it ended less than
/// a day ago, and the record says which session to resume and where.
pub fn resumable(s: &Session, now: i64) -> bool {
    !s.steward
        && s.session_id.is_some()
        && s.worktree.is_some()
        && s.ended(now)
        && now < ended_at_of(s) + DORMANT_SECS
}

/// Whether an ended session is to be resumed for what waits in its queue (`queued_at`: when
/// each message was sent): a message came after it ended, while its claim is open. What was
/// waiting when it left does not bring it back.
pub fn claim_waits(s: &Session, queued_at: impl IntoIterator<Item = i64>, now: i64) -> bool {
    resumable(s, now) && queued_at.into_iter().any(|at| at >= ended_at_of(s))
}

/// The session holding the dormant claim, from the records of a branch (any state): the
/// newest session, if it ended within the day and can be resumed. A newer session that is
/// alive, or that cannot be resumed, means there is no claim of an older one.
pub fn claim_of(history: Vec<Session>, now: i64) -> Option<Session> {
    history
        .into_iter()
        .filter(|s| !s.steward)
        .max_by(|a, b| (a.registered_at, &a.handle).cmp(&(b.registered_at, &b.handle)))
        .filter(|s| resumable(s, now))
}

#[cfg(test)]
mod tests;
