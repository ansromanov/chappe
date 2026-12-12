//! The pull area: a steward's notice offered to a project's developers because nobody works
//! on its branch, who took it, and whether the owner got it after all. The decisions (who is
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
}

impl Offer {
    /// The key of the steward's notice it carries.
    pub fn notice(&self) -> StewardNotice<'_> {
        StewardNotice {
            agent: &self.agent,
            pull: &self.pull,
            head: &self.head,
            reason: &self.reason,
        }
    }
}

/// Offered notices. A method called outside [`crate::store::Store::atomic`] is its own
/// transaction.
pub trait PullStore {
    /// Stores a notice offered to developers.
    fn add_offer(&self, new: &NewOffer<'_>) -> Result<()>;
    /// The offers sent after `since` that have not fallen back to the owner, oldest first.
    fn open_offers(&self, since: i64) -> Result<Vec<Offer>>;
    /// The offers about `pull`, oldest first, each with whether it was queued for `handle`.
    fn offers_of(&self, pull: &str, handle: &str) -> Result<Vec<(Offer, bool)>>;
    /// `handle` takes the notice, unless somebody has: one insert, the first wins. Returns
    /// who holds it now.
    fn take_offer(&self, notice: &StewardNotice<'_>, handle: &str, now: i64) -> Result<PullTake>;
    /// Drops message `message_id` from the queues of the sessions other than `keep` that have
    /// not read it yet; says how many.
    fn withdraw_offer(&self, message_id: i64, keep: &str) -> Result<usize>;
    /// Marks the offer as fallen back to the owner, unless it has; says whether it did now.
    fn mark_fell_back(&self, message_id: i64, now: i64) -> Result<bool>;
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
