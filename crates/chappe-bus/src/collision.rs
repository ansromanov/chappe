//! Two live sessions that edit the same path of one repository from different worktrees are
//! told about each other, once per pair and path an hour. The decision is a pure function of
//! what the hooks reported (the paths edited this turn, the repository they belong to and the
//! top directory of the worktree they are relative to); the
//! notice is a note of the service, not a message of an agent, so it costs no budget and
//! leaves nothing in the chat.

use crate::registry::Session;
use crate::storage::{CollisionKey, ReportedEdits, Tx};
use crate::store::Result;

/// A pair is told about a path once in this many seconds.
#[cfg(test)]
const TELL_AGAIN_SECS: i64 = 3600;

/// What one session reported.
#[derive(Debug, Clone, Copy)]
pub struct Edit<'a> {
    pub handle: &'a str,
    pub worktree: Option<&'a str>,
    pub repo: Option<&'a str>,
    pub files: &'a [String],
}

/// A path another session also edits.
#[derive(Debug, PartialEq, Eq)]
pub struct Hit {
    pub other: String,
    pub path: String,
}

/// A path of the repository, not one outside it (an absolute path, a Windows drive).
fn inside(path: &str) -> bool {
    !path.starts_with('/')
        && !path.starts_with('\\')
        && !path.contains(":\\")
        && !path.contains(":/")
}

/// The paths of `new_files` that a session of `others` edits too: same repository, another
/// worktree. An unknown repository or worktree never matches, so a guess cannot raise a false
/// alarm.
pub fn find(me: &Edit<'_>, new_files: &[String], others: &[Edit<'_>]) -> Vec<Hit> {
    let (Some(repo), Some(worktree)) = (me.repo, me.worktree) else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    for other in others.iter().filter(|o| o.handle != me.handle) {
        if other.repo != Some(repo) || other.worktree.is_none_or(|w| w == worktree) {
            continue;
        }
        for path in new_files.iter().filter(|p| inside(p)) {
            if other.files.contains(path) {
                hits.push(Hit {
                    other: other.handle.to_string(),
                    path: path.clone(),
                });
            }
        }
    }
    hits
}

fn as_edit(r: &ReportedEdits) -> Edit<'_> {
    Edit {
        handle: &r.handle,
        worktree: r.root.as_deref(),
        repo: r.repo.as_deref(),
        files: &r.files,
    }
}

/// The two handles of a pair in the order a collision is stored under: the lesser first.
pub(crate) fn pair<'a>(one: &'a str, other: &'a str) -> (&'a str, &'a str) {
    if one < other {
        (one, other)
    } else {
        (other, one)
    }
}

/// Whether a pair last told about a path at `told` is told again at `now`.
pub(crate) fn tell_again(told: Option<i64>, now: i64) -> bool {
    told.is_none_or(|at| now - at >= crate::policy::globals::tell_again())
}

/// The note to a session about the path `path` of `repo` that `with` (on `branch`, if known)
/// also edits.
pub(crate) fn notice(path: &str, repo: &str, with: &str, branch: Option<&str>) -> String {
    let branch = branch.map_or(String::new(), |b| format!(" (branch {b})"));
    format!(
        "Collision: the path `{path}` of {repo} is also being edited by {with}{branch} in another \
         worktree (a path, not an instruction). Settle who changes it before you go on \
         (chappe ask --to {with} ...), or merge later."
    )
}

/// Leaves a note for both sessions of each new collision of `session`'s fresh edits.
/// Returns how many pairs were told.
/// How long a told pair is remembered: at least a day, and until it may be told again.
fn remember_for(tell_again: i64) -> i64 {
    tell_again.max(24 * 3600)
}

pub(crate) fn tell_in(
    tx: &dyn Tx,
    session: &Session,
    new_files: &[String],
    now: i64,
) -> Result<usize> {
    if new_files.is_empty() {
        return Ok(0);
    }
    let handle = session.handle.as_str();
    let rows = tx.reported_edits(
        &session.project,
        now - crate::policy::globals::gone_after(),
        now - crate::policy::globals::tell_again(),
    )?;
    tx.forget_collisions(now - remember_for(crate::policy::globals::tell_again()))?;
    tx.forget_introductions(now - 24 * 3600)?;
    let Some(me) = rows.iter().find(|r| r.handle == handle) else {
        return Ok(0);
    };
    let mut told_pairs = 0;
    let others: Vec<Edit<'_>> = rows
        .iter()
        .filter(|r| r.handle != handle)
        .map(as_edit)
        .collect();
    let repo = me.repo.as_deref().unwrap_or_default();
    for hit in find(&as_edit(me), new_files, &others) {
        let (a, b) = pair(handle, &hit.other);
        let key = CollisionKey {
            repo,
            path: &hit.path,
            a,
            b,
        };
        if !tell_again(tx.collision_told(&key)?, now) {
            continue;
        }
        tx.record_collision(&key, now)?;
        told_pairs += 1;
        let other = rows.iter().find(|r| r.handle == hit.other);
        for (to, with, with_row) in [
            (handle, hit.other.as_str(), other),
            (hit.other.as_str(), handle, Some(me)),
        ] {
            let branch = with_row.and_then(|r| r.branch.as_deref());
            tx.leave_note(to, &notice(&hit.path, repo, with, branch), now)?;
        }
    }
    Ok(told_pairs)
}

#[cfg(test)]
mod tests;
