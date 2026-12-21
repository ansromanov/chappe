//! The SQL of the pull area on PostgreSQL. [`on_both!`] exposes it as [`PullStore`] for
//! `Postgres` and `PostgresTx`.

use postgres::{Client, Row};

use super::{OnClient, on_both};
use crate::storage::StewardNotice;
use crate::storage::pull::{NewOffer, Offer, PullStore, PullTake};
use crate::store::Result;

/// The columns [`row`] reads, in its order: the offer, then its take.
const COLUMNS: &str = "o.message_id, o.agent, o.pull, o.head, o.reason, o.project, o.topic,
    o.sender, o.text, o.at, o.fell_back_at, o.taken_by, o.taken_at,
    (SELECT m.meant_for FROM messages m WHERE m.id = o.message_id)";

/// The offers, each with its take on its own row.
const FROM: &str = "pull_offers o";

fn row(r: &Row) -> Result<Offer> {
    let taker: Option<String> = r.try_get(11)?;
    let taken_at: Option<i64> = r.try_get(12)?;
    Ok(Offer {
        message_id: r.try_get(0)?,
        agent: r.try_get(1)?,
        pull: r.try_get(2)?,
        head: r.try_get(3)?,
        reason: r.try_get(4)?,
        project: r.try_get(5)?,
        topic: r.try_get(6)?,
        sender: r.try_get(7)?,
        text: r.try_get(8)?,
        at: r.try_get(9)?,
        fell_back_at: r.try_get(10)?,
        take: taker
            .zip(taken_at)
            .map(|(handle, at)| PullTake { handle, at }),
        meant_for: r.try_get(13)?,
    })
}

/// The owned key of a steward's notice, to take to the connection thread.
struct Key([String; 4]);

impl From<&StewardNotice<'_>> for Key {
    fn from(n: &StewardNotice<'_>) -> Self {
        Key([n.agent, n.pull, n.head, n.reason].map(str::to_string))
    }
}

/// The owned form of a [`NewOffer`].
struct OwnedOffer {
    message_id: i64,
    key: Key,
    /// Project, topic, sender, text.
    place: [String; 4],
    at: i64,
}

impl From<&NewOffer<'_>> for OwnedOffer {
    fn from(n: &NewOffer<'_>) -> Self {
        OwnedOffer {
            message_id: n.message_id,
            key: Key::from(&n.notice),
            place: [n.project, n.topic, n.sender, n.text].map(str::to_string),
            at: n.at,
        }
    }
}

fn add_offer(c: &mut Client, n: &OwnedOffer) -> Result<()> {
    let [agent, pull, head, reason] = &n.key.0;
    let [project, topic, sender, text] = &n.place;
    c.execute(
        "INSERT INTO pull_offers (message_id, agent, pull, head, reason, project, topic, sender,
                                  text, at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        &[
            &n.message_id,
            agent,
            pull,
            head,
            reason,
            project,
            topic,
            sender,
            text,
            &n.at,
        ],
    )?;
    Ok(())
}

fn open_offers(c: &mut Client) -> Result<Vec<Offer>> {
    c.query(
        &format!(
            "SELECT {COLUMNS} FROM {FROM}
             WHERE o.fell_back_at IS NULL ORDER BY o.message_id"
        ),
        &[],
    )?
    .iter()
    .map(row)
    .collect()
}

fn offers_of(c: &mut Client, pull: &str, handle: &str) -> Result<Vec<(Offer, bool)>> {
    c.query(
        &format!(
            "SELECT {COLUMNS}, EXISTS (SELECT 1 FROM deliveries d
                                       WHERE d.message_id = o.message_id AND d.handle = $2)
             FROM {FROM} WHERE o.pull = $1 ORDER BY o.message_id"
        ),
        &[&pull, &handle],
    )?
    .iter()
    .map(|r| Ok((row(r)?, r.try_get(14)?)))
    .collect()
}

/// One statement on the offer's row: it wins only while the row is neither taken nor fallen
/// back. Under READ COMMITTED a racing update of the same row waits for this one and then
/// finds its condition false, so exactly one wins.
pub(in crate::storage) fn take_offer(
    c: &mut Client,
    message_id: i64,
    handle: &str,
    now: i64,
) -> Result<bool> {
    let n = c.execute(
        "UPDATE pull_offers SET taken_by = $2, taken_at = $3
         WHERE message_id = $1 AND taken_by IS NULL AND fell_back_at IS NULL",
        &[&message_id, &handle, &now],
    )?;
    Ok(n == 1)
}

fn withdraw_offer(c: &mut Client, message_id: i64, keep: Option<&str>) -> Result<usize> {
    let n = c.execute(
        "UPDATE deliveries SET state = 'expired'
         WHERE message_id = $1 AND handle IS DISTINCT FROM $2::TEXT AND state = 'queued'",
        &[&message_id, &keep],
    )?;
    Ok(n as usize)
}

/// One statement on the offer's row: unclaimed (`taker` none) only while nobody took it,
/// for a silent taker only while that session still holds it; never twice.
pub(in crate::storage) fn mark_fell_back(
    c: &mut Client,
    message_id: i64,
    taker: Option<&str>,
    now: i64,
) -> Result<bool> {
    let n = c.execute(
        "UPDATE pull_offers SET fell_back_at = $2
         WHERE message_id = $1 AND fell_back_at IS NULL
           AND taken_by IS NOT DISTINCT FROM $3::TEXT",
        &[&message_id, &now, &taker],
    )?;
    Ok(n == 1)
}

on_both! {
    impl PullStore {
        fn add_offer(&self, new: &NewOffer<'_>) -> Result<()> {
            let new = OwnedOffer::from(new);
            self.on(move |c| add_offer(c, &new))
        }
        fn open_offers(&self) -> Result<Vec<Offer>> {
            self.on(open_offers)
        }
        fn offers_of(&self, pull: &str, handle: &str) -> Result<Vec<(Offer, bool)>> {
            let (pull, handle) = (pull.to_owned(), handle.to_owned());
            self.on(move |c| offers_of(c, &pull, &handle))
        }
        fn take_offer(&self, message_id: i64, handle: &str, now: i64) -> Result<bool> {
            let handle = handle.to_owned();
            self.on(move |c| take_offer(c, message_id, &handle, now))
        }
        fn withdraw_offer(&self, message_id: i64, keep: Option<&str>) -> Result<usize> {
            let keep = keep.map(str::to_owned);
            self.on(move |c| withdraw_offer(c, message_id, keep.as_deref()))
        }
        fn mark_fell_back(&self, message_id: i64, taker: Option<&str>, now: i64) -> Result<bool> {
            let taker = taker.map(str::to_owned);
            self.on(move |c| mark_fell_back(c, message_id, taker.as_deref(), now))
        }
    }
}
