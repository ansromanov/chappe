//! A steward's digest: one summary of what it follows, for the owner, not about one pull
//! request. At most one in [`GAP`], whatever the pull requests.

use super::super::route::Address;
use super::super::*;
use super::PullKey;

/// The reason of a digest.
pub(in crate::messaging) const DIGEST: &str = "digest";

/// The shortest time between two digests of one bot.
const GAP: i64 = 20 * HOUR;

/// A digest goes to `owner`, nowhere else.
pub(in crate::messaging) fn address<'a>(to: &str) -> Result<Address<'a>> {
    if to == OWNER {
        Ok(Address::Owner)
    } else {
        invalid("a digest (--reason digest) goes to owner, not to a session, a role or a project")
    }
}

/// Names the key of a digest by its 20-hour window, so that the one-key-per-bot budget
/// table holds it; any other key stays as it is.
pub(in crate::messaging) fn stamp(key: &mut PullKey, now: i64) {
    if key.reason == DIGEST {
        key.head = (now / GAP).to_string();
    }
}

/// Refuses a digest less than [`GAP`] after the last one: that one is in this window or the
/// one before. Else the steward's ordinary ceiling.
pub(in crate::messaging) fn budget_refusal(
    tx: &dyn Tx,
    key: &PullKey,
    bot: &str,
    now: i64,
) -> Result<Option<(&'static str, String)>> {
    let window: i64 = key.head.parse().unwrap_or_default();
    for w in [window, window - 1] {
        let earlier = PullKey {
            head: w.to_string(),
            ..key.clone()
        };
        if let Some(at) = tx.steward_facts(&earlier.notice(bot), now - HOUR)?.told_at
            && now - at < GAP
        {
            return Ok(Some((
                "steward-digest",
                format!(
                    "budget: one digest per {} hours per steward; the last was at {} UTC",
                    GAP / HOUR,
                    format_hm(at)
                ),
            )));
        }
    }
    Ok(super::budget_refusal(
        key,
        tx.steward_facts(&key.notice(bot), now - HOUR)?,
    ))
}
