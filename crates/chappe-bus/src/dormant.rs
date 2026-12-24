//! The dormant claim on a branch: the session that last worked on it, once it has left or
//! expired.
//!
//! Agents routinely end a turn right after pushing, before the checks finish, so by the time
//! a pull request turns red its session is gone. For a day after that its record keeps the
//! claim: a message to the branch goes to it, and the host of its machine is asked to resume
//! it (`claude --resume <session id>` in its worktree) under the usual wake limits. The claim
//! is the session's own record, so a session that registers on the branch again takes it over
//! by being the newest one, and it expires by the clock. It also follows the branch's pull
//! request, as the forge's webhooks noted it: it ends when the pull request is merged or
//! closed, and is not kept for a green one ([`keeps_claim`]).

use crate::policy::globals;
use crate::registry::{GONE_AFTER_SECS, Session};
use crate::storage::Tx;

/// How long a session that has ended keeps its claim on the branch.
pub const DORMANT_SECS: i64 = 24 * 60 * 60;

/// How far back the records of a branch are looked at: a session that expired by silence
/// ended [`GONE_AFTER_SECS`] after its last signal and keeps the claim [`DORMANT_SECS`] more.
pub const LOOKBACK_SECS: i64 = GONE_AFTER_SECS + DORMANT_SECS;

/// Whether a branch names a piece of work: the default branches are shared by everybody who
/// has not started one, so being on them makes no session the successor of another.
pub fn names_work(branch: &str) -> bool {
    !matches!(branch, "main" | "master" | "HEAD")
}

/// What the webhooks say about the pull request of a branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BranchPull {
    /// Not merged or closed.
    pub open: bool,
    /// The last run of the branch passed.
    pub green: bool,
}

/// Whether the claim on a branch is kept, given its pull request: only an open one that is
/// not green has work for the session. Where no pull request is known (no webhook, GitLab,
/// a branch not pushed yet) the claim stays as the clock leaves it.
pub fn keeps_claim(pull: Option<BranchPull>) -> bool {
    pull.is_none_or(|p| p.open && !p.green)
}

/// When the session ends or ended: when it left, or a day after its last signal.
pub fn ended_at_of(s: &Session) -> i64 {
    s.left_at.unwrap_or(match s.process_gone_at {
        Some(gone) => gone.max(s.last_seen + globals::process_gone_after()),
        None => s.last_seen + globals::gone_after(),
    })
}

/// Whether the host may resume `s` for a message to its branch at `now`: it ended less than
/// a day ago, and the record says which session to resume and where.
pub fn resumable(s: &Session, now: i64) -> bool {
    !s.steward
        && s.session_id.is_some()
        && s.worktree.is_some()
        && s.ended(now)
        && now < ended_at_of(s) + globals::dormant()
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

/// The dormant claim on `branch` of `project` at `now`, read in `tx`.
pub fn claim_on(
    tx: &dyn Tx,
    project: &str,
    branch: &str,
    now: i64,
) -> crate::store::Result<Option<Session>> {
    let lookback = globals::gone_after() + globals::dormant();
    let history = tx.branch_sessions(project, branch, now - lookback)?;
    let Some(claim) = claim_of(history, now) else {
        return Ok(None);
    };
    Ok(keeps_claim(tx.branch_pull(project, branch)?).then_some(claim))
}

#[cfg(test)]
mod tests;
