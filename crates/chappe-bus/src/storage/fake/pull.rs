//! [`PullStore`] over the fake's collections, for both the store and its transaction.

use super::{Fake, FakeTx};
use crate::storage::pull::{NewOffer, Offer, PullStore, PullTake};
use crate::store::Result;

/// An offer as the backends read it: with the branch its message was meant for.
fn with_meant_for(st: &super::State, o: &Offer) -> Offer {
    Offer {
        meant_for: st
            .messages
            .get(&o.message_id)
            .and_then(|m| m.meant_for.clone()),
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
                            meant_for: None,
                        },
                    )
                });
                Ok(())
            }

            fn open_offers(&self) -> Result<Vec<Offer>> {
                Ok(self.with(|st| {
                    st.pull_offers
                        .values()
                        .filter(|o| o.fell_back_at.is_none())
                        .map(|o| with_meant_for(st, o))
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
                            (with_meant_for(st, o), queued)
                        })
                        .collect()
                }))
            }

            fn take_offer(&self, message_id: i64, handle: &str, now: i64) -> Result<bool> {
                Ok(self.with(|st| match st.pull_offers.get_mut(&message_id) {
                    Some(o) if o.take.is_none() && o.fell_back_at.is_none() => {
                        o.take = Some(PullTake {
                            handle: handle.to_string(),
                            at: now,
                        });
                        true
                    }
                    _ => false,
                }))
            }

            fn withdraw_offer(&self, message_id: i64, keep: Option<&str>) -> Result<usize> {
                Ok(self.with(|st| {
                    let mut n = 0;
                    for d in &mut st.deliveries {
                        if d.message_id == message_id
                            && keep != Some(d.handle.as_str())
                            && d.state == "queued"
                        {
                            d.state = "expired";
                            n += 1;
                        }
                    }
                    n
                }))
            }

            fn mark_fell_back(
                &self,
                message_id: i64,
                taker: Option<&str>,
                now: i64,
            ) -> Result<bool> {
                Ok(self.with(|st| match st.pull_offers.get_mut(&message_id) {
                    Some(o)
                        if o.fell_back_at.is_none()
                            && o.take.as_ref().map(|t| t.handle.as_str()) == taker =>
                    {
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
