//! The SQL of the pull area. One blanket impl over [`OnConn`] exposes it as [`PullStore`]
//! for both `Sqlite` and `SqliteTx`.

use rusqlite::{Connection, Row, params};

use super::OnConn;
use crate::storage::StewardNotice;
use crate::storage::pull::{NewOffer, Offer, PullStore, PullTake};
use crate::store::Result;

/// The columns [`row`] reads, in its order: the offer, then its take.
const COLUMNS: &str = "o.message_id, o.agent, o.pull, o.head, o.reason, o.project, o.topic,
    o.sender, o.text, o.at, o.fell_back_at, t.handle, t.at";

/// The offers with their takes.
const FROM: &str = "pull_offers o LEFT JOIN pull_takes t
    ON t.agent = o.agent AND t.pull = o.pull AND t.head = o.head AND t.reason = o.reason";

fn row(r: &Row<'_>) -> rusqlite::Result<Offer> {
    let taker: Option<String> = r.get(11)?;
    let taken_at: Option<i64> = r.get(12)?;
    Ok(Offer {
        message_id: r.get(0)?,
        agent: r.get(1)?,
        pull: r.get(2)?,
        head: r.get(3)?,
        reason: r.get(4)?,
        project: r.get(5)?,
        topic: r.get(6)?,
        sender: r.get(7)?,
        text: r.get(8)?,
        at: r.get(9)?,
        fell_back_at: r.get(10)?,
        take: taker
            .zip(taken_at)
            .map(|(handle, at)| PullTake { handle, at }),
    })
}

fn add_offer(conn: &Connection, n: &NewOffer<'_>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO pull_offers (message_id, agent, pull, head, reason, project, topic, sender,
                                  text, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            n.message_id,
            n.notice.agent,
            n.notice.pull,
            n.notice.head,
            n.notice.reason,
            n.project,
            n.topic,
            n.sender,
            n.text,
            n.at
        ],
    )?;
    Ok(())
}

fn open_offers(conn: &Connection, since: i64) -> rusqlite::Result<Vec<Offer>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM {FROM}
         WHERE o.fell_back_at IS NULL AND o.at > ?1 ORDER BY o.message_id"
    ))?;
    stmt.query_map([since], row)?.collect()
}

fn offers_of(conn: &Connection, pull: &str, handle: &str) -> rusqlite::Result<Vec<(Offer, bool)>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS}, EXISTS (SELECT 1 FROM deliveries d
                                   WHERE d.message_id = o.message_id AND d.handle = ?2)
         FROM {FROM} WHERE o.pull = ?1 ORDER BY o.message_id"
    ))?;
    stmt.query_map(params![pull, handle], |r| Ok((row(r)?, r.get(13)?)))?
        .collect()
}

fn take_offer(
    conn: &Connection,
    n: &StewardNotice<'_>,
    handle: &str,
    now: i64,
) -> rusqlite::Result<PullTake> {
    conn.execute(
        "INSERT INTO pull_takes (agent, pull, head, reason, handle, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO NOTHING",
        params![n.agent, n.pull, n.head, n.reason, handle, now],
    )?;
    conn.query_row(
        "SELECT handle, at FROM pull_takes
         WHERE agent = ?1 AND pull = ?2 AND head = ?3 AND reason = ?4",
        params![n.agent, n.pull, n.head, n.reason],
        |r| {
            Ok(PullTake {
                handle: r.get(0)?,
                at: r.get(1)?,
            })
        },
    )
}

fn withdraw_offer(conn: &Connection, message_id: i64, keep: &str) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE deliveries SET state = 'expired'
         WHERE message_id = ?1 AND handle <> ?2 AND state = 'queued'",
        params![message_id, keep],
    )
}

fn mark_fell_back(conn: &Connection, message_id: i64, now: i64) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE pull_offers SET fell_back_at = ?2
         WHERE message_id = ?1 AND fell_back_at IS NULL",
        params![message_id, now],
    )?;
    Ok(changed == 1)
}

impl<T: OnConn> PullStore for T {
    fn add_offer(&self, new: &NewOffer<'_>) -> Result<()> {
        self.on(|c| add_offer(c, new))
    }
    fn open_offers(&self, since: i64) -> Result<Vec<Offer>> {
        self.on(|c| open_offers(c, since))
    }
    fn offers_of(&self, pull: &str, handle: &str) -> Result<Vec<(Offer, bool)>> {
        self.on(|c| offers_of(c, pull, handle))
    }
    fn take_offer(&self, notice: &StewardNotice<'_>, handle: &str, now: i64) -> Result<PullTake> {
        self.in_tx(|c| take_offer(c, notice, handle, now))
    }
    fn withdraw_offer(&self, message_id: i64, keep: &str) -> Result<usize> {
        self.on(|c| withdraw_offer(c, message_id, keep))
    }
    fn mark_fell_back(&self, message_id: i64, now: i64) -> Result<bool> {
        self.on(|c| mark_fell_back(c, message_id, now))
    }
}
