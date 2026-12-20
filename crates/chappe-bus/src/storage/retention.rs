//! The retention area: which messages are old, and folding them into the rollup before they
//! are deleted (#238). The decision (what may go) is a pure function in `retention.rs`; this
//! is only what it reads and writes.

use crate::retention::PruneRow;
use crate::store::Result;

/// Messages and what stats read of them. A method called outside
/// [`crate::store::Store::atomic`] is its own transaction.
pub trait RetentionStore {
    /// A batch of the messages created before `before`, each with what decides whether it may
    /// go, as of `now`: the `limit` newest with an id below `below`, and the asks that the
    /// answers among them answer (so a pair is never split between two batches). A message
    /// counts as `pinned` when any message outside the batch refers to it.
    fn prune_rows(&self, before: i64, now: i64, below: i64, limit: usize) -> Result<Vec<PruneRow>>;
    /// Folds messages `ids` into the rollup (what [`crate::storage::StatsStore`] counts of
    /// them stays counted), then deletes them with their deliveries, thread rows, approvals,
    /// offers, steward notices and closed-ask marks. `ids` go highest first, so a message that
    /// points at another is deleted before it. Says how many messages went.
    fn prune_messages(&self, ids: &[i64], now: i64) -> Result<usize>;
}

/// The methods of [`RetentionStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &["prune_rows", "prune_messages"];
