//! The pull area: a steward's notice offered to a project's developers because nobody works
//! on its branch, who took it (the first, on the offer's own row), and whether the owner got it after all. The decisions (who is
//! offered it, when it falls back to the owner) are pure functions in
//! `messaging/steward/offer.rs`; this is only what they read and write.

use super::StewardNotice;
use crate::store::Result;

/// A notice offered to developers, as it is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewOffer<'a> {
    /// The message that carried it.
    pub message_id: i64,
    /// The key of the steward's notice.
    pub notice: StewardNotice<'a>,
    /// Where the message is and who sent it: the steward's session.
    pub project: &'a str,
    pub topic: &'a str,
    pub sender: &'a str,
    /// The text the owner gets if nobody takes it.
    pub text: &'a str,
    pub at: i64,
}

/// Who took an offered notice, and when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullTake {
    pub handle: String,
    pub at: i64,
}

/// An offered notice with what became of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub message_id: i64,
    pub agent: String,
    pub pull: String,
    pub head: String,
    pub reason: String,
    pub project: String,
    pub topic: String,
    pub sender: String,
    pub text: String,
    pub at: i64,
    /// When the owner got it after all.
    pub fell_back_at: Option<i64>,
    pub take: Option<PullTake>,
    /// The branch the offered notice was meant for, as stored with its message (#228).
    pub meant_for: Option<String>,
}

/// Offered notices. A method called outside [`crate::store::Store::atomic`] is its own
/// transaction.
pub trait PullStore {
    /// Stores a notice offered to developers.
    fn add_offer(&self, new: &NewOffer<'_>) -> Result<()>;
    /// The offers that have not fallen back to the owner, however old, oldest first.
    fn open_offers(&self) -> Result<Vec<Offer>>;
    /// The offers about `pull`, oldest first, each with whether it was queued for `handle`.
    fn offers_of(&self, pull: &str, handle: &str) -> Result<Vec<(Offer, bool)>>;
    /// `handle` takes offer `message_id`: one conditional update of the offer's row, which
    /// wins only while nobody has taken it and it has not fallen back. Says whether it won.
    fn take_offer(&self, message_id: i64, handle: &str, now: i64) -> Result<bool>;
    /// Drops message `message_id` from the queues of the sessions other than `keep` (with
    /// `None`, of every session) that have not read it yet; says how many.
    fn withdraw_offer(&self, message_id: i64, keep: Option<&str>) -> Result<usize>;
    /// Marks the offer as fallen back to the owner: with `taker` `None` only while nobody has
    /// taken it, with `Some(handle)` only while that session holds it; never twice. The same
    /// row as [`PullStore::take_offer`], so of a take and an unclaimed fallback exactly one
    /// wins. Says whether it did now.
    fn mark_fell_back(&self, message_id: i64, taker: Option<&str>, now: i64) -> Result<bool>;
}

/// The methods of [`PullStore`]; the contract suite checks each has a test.
#[cfg(test)]
pub(crate) const METHODS: &[&str] = &[
    "add_offer",
    "open_offers",
    "offers_of",
    "take_offer",
    "withdraw_offer",
    "mark_fell_back",
];
