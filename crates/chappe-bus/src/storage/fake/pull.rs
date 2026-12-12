//! [`PullStore`] over the fake's collections, for both the store and its transaction.

use super::{Fake, FakeTx, State};
use crate::storage::StewardNotice;
use crate::storage::pull::{NewOffer, Offer, PullStore, PullTake};
use crate::store::Result;

/// The key of a steward's notice as the fake keeps it.
pub(super) type Key = (String, String, String, String);

fn key(n: &StewardNotice<'_>) -> Key {
    (
        n.agent.to_string(),
        n.pull.to_string(),
        n.head.to_string(),
        n.reason.to_string(),
    )
}

/// The stored offer with its take, as the join of the real tables gives it.
fn with_take(st: &State, o: &Offer) -> Offer {
    Offer {
        take: st.pull_takes.get(&key(&o.notice())).cloned(),
        ..o.clone()
    }
}

macro_rules! pull_over_state {
    ($ty:ty) => {
        impl PullStore for $ty {
            fn add_offer(&self, n: &NewOffer<'_>) -> Result<()> {
                self.with(|st| {
                    st.pull_offers.insert(
                        n.message_id,
                        Offer {
                            message_id: n.message_id,
                            agent: n.notice.agent.to_string(),
                            pull: n.notice.pull.to_string(),
                            head: n.notice.head.to_string(),
                            reason: n.notice.reason.to_string(),
                            project: n.project.to_string(),
                            topic: n.topic.to_string(),
                            sender: n.sender.to_string(),
                            text: n.text.to_string(),
                            at: n.at,
                            fell_back_at: None,
                            take: None,
                        },
                    )
                });
                Ok(())
            }

            fn open_offers(&self, since: i64) -> Result<Vec<Offer>> {
                Ok(self.with(|st| {
                    st.pull_offers
                        .values()
                        .filter(|o| o.fell_back_at.is_none() && o.at > since)
                        .map(|o| with_take(st, o))
                        .collect()
                }))
            }

            fn offers_of(&self, pull: &str, handle: &str) -> Result<Vec<(Offer, bool)>> {
                Ok(self.with(|st| {
                    st.pull_offers
                        .values()
                        .filter(|o| o.pull == pull)
                        .map(|o| {
                            let queued = st
                                .deliveries
                                .iter()
                                .any(|d| d.message_id == o.message_id && d.handle == handle);
                            (with_take(st, o), queued)
                        })
                        .collect()
                }))
            }

            fn take_offer(
                &self,
                notice: &StewardNotice<'_>,
                handle: &str,
                now: i64,
            ) -> Result<PullTake> {
                Ok(self.with(|st| {
                    st.pull_takes
                        .entry(key(notice))
                        .or_insert_with(|| PullTake {
                            handle: handle.to_string(),
                            at: now,
                        })
                        .clone()
                }))
            }

            fn withdraw_offer(&self, message_id: i64, keep: &str) -> Result<usize> {
                Ok(self.with(|st| {
                    let mut n = 0;
                    for d in &mut st.deliveries {
                        if d.message_id == message_id && d.handle != keep && d.state == "queued" {
                            d.state = "expired";
                            n += 1;
                        }
                    }
                    n
                }))
            }

            fn mark_fell_back(&self, message_id: i64, now: i64) -> Result<bool> {
                Ok(self.with(|st| match st.pull_offers.get_mut(&message_id) {
                    Some(o) if o.fell_back_at.is_none() => {
                        o.fell_back_at = Some(now);
                        true
                    }
                    _ => false,
                }))
            }
        }
    };
}

pull_over_state!(Fake);
pull_over_state!(FakeTx);
