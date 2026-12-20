//! Message retention (#238): which messages are old enough to go. Before a batch is deleted
//! the storage folds it into the rollup tables (`message_rollup`, `latency_rollup`), so the
//! totals of `/metrics` and the windows of `/stats` read the same afterwards.
//!
//! The decision is a pure function over rows the storage read; the deleting is one
//! transaction of the storage (`RetentionStore::prune_messages`).

use std::collections::{HashMap, HashSet};

use crate::store::{Result, Store};

/// How long messages are kept by default: `CHAPPE_RETENTION` unset.
pub const DEFAULT_KEEP_SECS: i64 = 48 * 3600;

/// How many messages go in one statement.
pub(crate) const BATCH: usize = 500;

/// A message older than the cutoff, with what decides whether it may go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PruneRow {
    pub id: i64,
    pub created_at: i64,
    /// Someone still waits on it: an ask nobody answered whose time is not up, or an approval
    /// card that is pending.
    pub open: bool,
    /// A message that stays refers to it (an answer or a reply newer than the cutoff).
    pub pinned: bool,
    /// The ask this message answers.
    pub answers: Option<i64>,
    /// The first message of the thread this message replies to.
    pub reply_to: Option<i64>,
}

/// The ids of the rows to delete, highest first (an answer or a reply goes before the message
/// it points at). A row goes when it is older than `cutoff`, nobody waits on it, no message
/// that stays refers to it, and what it refers to is not deleted before it.
pub fn expired(rows: &[PruneRow], cutoff: i64) -> Vec<i64> {
    let by_id: HashMap<i64, &PruneRow> = rows.iter().map(|r| (r.id, r)).collect();
    let mut kept: HashSet<i64> = rows
        .iter()
        .filter(|r| r.created_at >= cutoff || r.open || r.pinned)
        .map(|r| r.id)
        .collect();
    // What a kept message refers to stays too; follow the references until nothing is added.
    let mut pending: Vec<i64> = kept.iter().copied().collect();
    while let Some(id) = pending.pop() {
        let Some(row) = by_id.get(&id) else { continue };
        for target in [row.answers, row.reply_to].into_iter().flatten() {
            if by_id.contains_key(&target) && kept.insert(target) {
                pending.push(target);
            }
        }
    }
    let mut ids: Vec<i64> = rows
        .iter()
        .map(|r| r.id)
        .filter(|id| !kept.contains(id))
        .collect();
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids
}

impl Store {
    /// Deletes the messages older than `keep` seconds, after folding them into the rollup;
    /// says how many went. `keep` of 0 or less is off. One transaction.
    pub fn prune_messages(&self, now: i64, keep: i64) -> Result<usize> {
        if keep <= 0 {
            return Ok(0);
        }
        self.prune_before(now, now.saturating_sub(keep))
    }

    /// Deletes every message that nobody waits on, whatever its age, the same way.
    pub fn prune_all_messages(&self, now: i64) -> Result<usize> {
        self.prune_before(now, i64::MAX)
    }

    fn prune_before(&self, now: i64, cutoff: i64) -> Result<usize> {
        self.atomic(|tx| {
            let ids = expired(&tx.prune_rows(cutoff, now)?, cutoff);
            tx.prune_messages(&ids, now)
        })
    }
}

pub const USAGE: &str = "chappe-bus prune [--all]\n    delete the messages older than CHAPPE_RETENTION (default 48h); with --all, every message\n    nobody waits on, whatever its age. What /stats and /metrics count stays counted. It works\n    on the database of CHAPPE_DB, also while the service runs.";

/// The `prune` command: what to delete, and what to print. `keep` is the configured retention,
/// `now` the time of the run.
pub fn run(
    args: &[&str],
    store: &Store,
    keep: i64,
    now: i64,
) -> std::result::Result<String, String> {
    let gone = match args {
        ["--all"] => store.prune_all_messages(now),
        [] if keep <= 0 => {
            return Ok("retention is off (CHAPPE_RETENTION=0): nothing deleted; --all deletes every message\n".into());
        }
        [] => store.prune_messages(now, keep),
        _ => return Err(format!("unknown argument\n{USAGE}")),
    }
    .map_err(|e| e.to_string())?;
    Ok(format!("deleted {gone} message(s)\n"))
}

#[cfg(test)]
mod tests;
