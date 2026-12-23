//! Message retention (#238): which messages are old enough to go. Before a batch is deleted
//! the storage folds it into the rollup tables (`message_rollup`, `latency_rollup`), so the
//! totals of `/metrics` and the windows of `/stats` read the same afterwards.
//!
//! The decision is a pure function over rows the storage read; the deleting is one
//! transaction of the storage (`RetentionStore::prune_messages`).

use std::collections::{HashMap, HashSet};

use crate::store::{Result, Store};

/// How long messages are kept by default: `CHAPPE_RETENTION` unset.
pub const DEFAULT_KEEP_SECS: i64 = 14 * 86_400;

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
    /// Not one of the batch's own messages: the ask of an answer in it, pulled along so the pair
    /// stays together. The next batch starts below the batch's own messages, not below this one.
    pub pulled: bool,
}

/// The ids of the rows to delete, highest first (an answer or a reply goes before the message
/// it points at). A row goes when it is older than `cutoff`, nobody waits on it, no message
/// that stays refers to it, and it is not the answer to an ask that stays.
pub fn expired(rows: &[PruneRow], cutoff: i64) -> Vec<i64> {
    let by_id: HashMap<i64, &PruneRow> = rows.iter().map(|r| (r.id, r)).collect();
    // The answers of each ask: an ask that stays keeps them, or it would be counted unanswered.
    let mut answers_of: HashMap<i64, Vec<i64>> = HashMap::new();
    for row in rows {
        if let Some(ask) = row.answers {
            answers_of.entry(ask).or_default().push(row.id);
        }
    }
    let mut kept: HashSet<i64> = rows
        .iter()
        .filter(|r| r.created_at >= cutoff || r.open || r.pinned)
        .map(|r| r.id)
        .collect();
    // What a kept message refers to stays, and what answers a kept ask; follow both ways until
    // nothing is added.
    let mut pending: Vec<i64> = kept.iter().copied().collect();
    while let Some(id) = pending.pop() {
        let Some(row) = by_id.get(&id) else { continue };
        let linked = [row.answers, row.reply_to]
            .into_iter()
            .flatten()
            .chain(answers_of.get(&id).into_iter().flatten().copied());
        for other in linked {
            if by_id.contains_key(&other) && kept.insert(other) {
                pending.push(other);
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

/// How many messages one transaction looks at.
pub(crate) const BATCH_ROWS: usize = 2000;

/// What a prune did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pruned {
    pub deleted: usize,
    /// Older than the cutoff, but kept: somebody waits on it (an ask, an approval, a message not
    /// delivered yet) or a message that stays refers to it.
    pub kept: usize,
}

impl Store {
    /// Deletes the messages older than `keep` seconds, after folding them into the rollup.
    /// `keep` of 0 or less is off.
    pub fn prune_messages(&self, now: i64, keep: i64) -> Result<Pruned> {
        if keep <= 0 {
            return Ok(Pruned::default());
        }
        self.wakes().purge_wakes(now.saturating_sub(keep))?;
        self.prune_before(now, now.saturating_sub(keep), BATCH_ROWS)
    }

    /// Deletes every message that nobody waits on, whatever its age, the same way.
    pub fn prune_all_messages(&self, now: i64) -> Result<Pruned> {
        self.prune_before(now, i64::MAX, BATCH_ROWS)
    }

    /// Newest first, `batch` messages per transaction, so the lock is released between them
    /// and a reply is deleted before the message it points at.
    pub(crate) fn prune_before(&self, now: i64, cutoff: i64, batch: usize) -> Result<Pruned> {
        let mut total = Pruned::default();
        let mut below = i64::MAX;
        loop {
            let step = self.atomic_write(|tx| {
                let rows = tx.prune_rows(cutoff, now, below, batch)?;
                let Some(lowest) = rows.iter().filter(|r| !r.pulled).map(|r| r.id).min() else {
                    return Ok(None);
                };
                let ids = expired(&rows, cutoff);
                let deleted = tx.prune_messages(&ids, now)?;
                let kept = rows
                    .iter()
                    .filter(|r| !r.pulled && !ids.contains(&r.id))
                    .count();
                Ok(Some((lowest, deleted, kept)))
            })?;
            let Some((lowest, deleted, kept)) = step else {
                return Ok(total);
            };
            total.deleted += deleted;
            total.kept += kept;
            below = lowest;
        }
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
    let done = match args {
        ["--all"] => store.prune_all_messages(now),
        [] if keep <= 0 => {
            return Ok("retention is off (CHAPPE_RETENTION=0): nothing deleted; --all deletes every message\n".into());
        }
        [] => store.prune_messages(now, keep),
        _ => return Err(format!("unknown argument\n{USAGE}")),
    }
    .map_err(|e| e.to_string())?;
    let mut out = format!("deleted {} message(s)\n", done.deleted);
    if done.kept > 0 {
        out += &format!(
            "kept {} message(s): an ask or an approval still waits, a message is not delivered yet, or a message that stays refers to them\n",
            done.kept
        );
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
