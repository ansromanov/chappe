//! Introducing colliding sessions when a pull request is merged. The service does not know
//! whether two open pull requests now conflict, but it knows which sessions edited the same
//! path of one repository (see `collision.rs`). When one of them merges, the other is likely to
//! need a rebase: both get one notice from the service in one thread and settle who goes first.
//!
//! Only a merge into the default branch introduces (the event names both; when either is
//! unknown, nothing is done). The candidates are sessions that hold their branch (alive, or
//! the dormant claim of [`crate::dormant`]) and whose pull request, as the webhooks noted it,
//! is not closed. One introduction per pair and merged head, kept in the `introductions`
//! table and forgotten with the collisions after a day.

use super::*;
use crate::dormant::claim_on;
use crate::message::{CHAPPE, MAX_TEXT_CHARS};
use crate::policy::Policy;
use crate::storage::ToldCollision;

/// Paths named in a notice.
pub const MAX_PATHS: usize = 5;
/// A collision told this long ago still counts.
const WINDOW_SECS: i64 = DAY;
const MAX_PATH_CHARS: usize = 60;

/// The merged pull request and the session that merged it (the one on its branch).
#[derive(Clone, Copy, Debug)]
pub struct Merge<'a> {
    /// `owner/name` as the forge names it.
    pub repo: &'a str,
    pub number: Option<i64>,
    pub branch: &'a str,
    /// What tells one merge from another: the head commit, else the number.
    pub key: &'a str,
    pub by: &'a Session,
}

/// A notice to write: the sessions it goes to, and its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Introduction {
    /// The other side of the collision.
    pub other: String,
    /// Who gets the notice: both, or only the other when the merging session has ended.
    pub to: Vec<String>,
    pub text: String,
}

/// Whether `told` (`host/owner/name`, as the hooks name it) is the repository `forge` names.
fn same_repo(told: &str, forge: &str) -> bool {
    let (told, forge) = (told.to_ascii_lowercase(), forge.to_ascii_lowercase());
    told == forge || told.ends_with(&format!("/{forge}"))
}

fn short(path: &str) -> String {
    if path.chars().count() <= MAX_PATH_CHARS {
        return path.to_string();
    }
    let cut: String = path.chars().take(MAX_PATH_CHARS - 1).collect();
    format!("{cut}…")
}

fn text(merge: &Merge<'_>, other: &Session, paths: &[String]) -> String {
    let pull = merge
        .number
        .map_or(String::new(), |n| format!(", pull request #{n}"));
    let listed: Vec<String> = paths.iter().take(MAX_PATHS).map(|p| short(p)).collect();
    let more = paths.len().saturating_sub(MAX_PATHS);
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    let other_branch = other
        .branch
        .as_deref()
        .map_or(String::new(), |b| format!(", branch {b}"));
    let text = format!(
        "{} merged branch {}{pull} of {}. {} ({}{other_branch}) edited the same paths: {}{more}. \
         Agree in this thread who rebases first.",
        session_label(merge.by),
        merge.branch,
        merge.repo,
        session_label(other),
        other.handle,
        listed.join(", "),
    );
    text.chars().take(MAX_TEXT_CHARS).collect()
}

/// The introductions a merge earns: for each of `sessions` (candidates, see
/// [`is_candidate`]; other than the merging one, not a steward) with a collision of the last
/// day with the merging session in the repository, one, unless the pair is among `told` (the
/// handles already introduced for this merge). `collisions` are those of the merging session,
/// as stored.
pub fn introductions(
    merge: &Merge<'_>,
    sessions: &[Session],
    collisions: &[ToldCollision],
    told: &[String],
    now: i64,
) -> Vec<Introduction> {
    let me = merge.by.handle.as_str();
    let pair_of = |c: &ToldCollision| -> Option<String> {
        let other = if c.a == me { &c.b } else { &c.a };
        (c.a == me || c.b == me).then(|| other.clone())
    };
    let ours = collisions.iter().filter(|c| same_repo(&c.repo, merge.repo));
    let mut out: Vec<Introduction> = Vec::new();
    for other in sessions {
        let Some(branch) = other.branch.as_deref() else {
            continue;
        };
        if other.handle == me
            || other.steward
            || other.project != merge.by.project
            || branch == merge.branch
            || told.contains(&other.handle)
        {
            continue;
        }
        let mut paths: Vec<String> = ours
            .clone()
            .filter(|c| c.at > now - WINDOW_SECS)
            .filter(|c| pair_of(c).as_deref() == Some(other.handle.as_str()))
            .map(|c| c.path.clone())
            .collect();
        paths.sort();
        paths.dedup();
        if paths.is_empty() {
            continue;
        }
        let mut to = vec![other.handle.clone()];
        if !merge.by.ended(now) && !merge.by.steward {
            to.insert(0, me.to_string());
        }
        out.push(Introduction {
            other: other.handle.clone(),
            to,
            text: text(merge, other, &paths),
        });
    }
    out.sort_by(|a, b| a.other.cmp(&b.other));
    out
}

/// The session on `branch` that merged: the one seen last.
fn merging_session(
    tx: &dyn Tx,
    project: &str,
    branch: &str,
    now: i64,
) -> crate::store::Result<Option<Session>> {
    let mut found = tx.branch_sessions(project, branch, now - DAY)?;
    found.sort_by_key(|s| Reverse(s.last_seen));
    Ok(found.into_iter().next())
}

/// Whether `other` may be introduced: it holds its branch (is alive, or is the dormant claim
/// on it) and the pull request of the branch, when a webhook noted one, is open. Where none is
/// known, the claim alone decides.
fn is_candidate(tx: &dyn Tx, other: &Session, now: i64) -> crate::store::Result<bool> {
    let Some(branch) = other.branch.as_deref() else {
        return Ok(false);
    };
    if tx
        .branch_pull(&other.project, branch)?
        .is_some_and(|p| !p.open)
    {
        return Ok(false);
    }
    if !other.ended(now) {
        return Ok(true);
    }
    let claim = claim_on(tx, &other.project, branch, now)?;
    Ok(claim.is_some_and(|c| c.handle == other.handle))
}

/// Writes the introductions a merged pull request earns, once each, and asks to wake the idle
/// receivers (the wake budget decides). Returns the topics that got a message, as
/// `msg:<project>/<topic>`.
#[allow(
    clippy::too_many_arguments,
    reason = "the facts of one merge, and the policy"
)]
pub(crate) fn introduce_in(
    tx: &dyn Tx,
    repo: &str,
    number: Option<i64>,
    branch: Option<&str>,
    head: Option<&str>,
    project: &str,
    now: i64,
    policy: &Policy,
) -> crate::store::Result<Vec<String>> {
    let key = head
        .map(str::to_ascii_lowercase)
        .or(number.map(|n| n.to_string()));
    let (Some(branch), Some(key)) = (branch, key) else {
        return Ok(vec![]);
    };
    let Some(by) = merging_session(tx, project, branch, now)? else {
        return Ok(vec![]);
    };
    let collisions = tx.collisions_of(&by.handle, now - WINDOW_SECS)?;
    let mut sessions = Vec::new();
    for c in &collisions {
        let other = if c.a == by.handle { &c.b } else { &c.a };
        if sessions.iter().all(|s: &Session| s.handle != *other)
            && let Some(s) = tx.session(other)?
            && is_candidate(tx, &s, now)?
        {
            sessions.push(s);
        }
    }
    let mut told = Vec::new();
    for s in &sessions {
        let (a, b) = crate::collision::pair(&by.handle, &s.handle);
        if tx.introduction_told(a, b, &key)?.is_some() {
            told.push(s.handle.clone());
        }
    }
    let merge = Merge {
        repo,
        number,
        branch,
        key: &key,
        by: &by,
    };
    let mut pages = Vec::new();
    for intro in introductions(&merge, &sessions, &collisions, &told, now) {
        let (a, b) = crate::collision::pair(&by.handle, &intro.other);
        tx.record_introduction(a, b, &key, now)?;
        tx.ensure_project(project)?;
        let max = policy.get(project, crate::policy::MAX_TEXT_CHARS) as usize;
        let text: String = intro.text.chars().take(max).collect();
        let id = tx.add_message(&NewRecord::plain(
            project,
            GENERAL,
            CHAPPE,
            Kind::Notice,
            &text,
            now,
        ))?;
        tx.queue_message(id, &intro.to)?;
        for handle in &intro.to {
            if let Some(receiver) = tx.session(handle)?.filter(|s| !s.ended(now)) {
                decide_wake_in(tx, &receiver, now, false, false, policy)?;
            }
        }
        let page = format!("msg:{project}/{GENERAL}");
        if !pages.contains(&page) {
            pages.push(page);
        }
    }
    Ok(pages)
}

#[cfg(test)]
mod tests;
