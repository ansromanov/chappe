//! The waiter: a hook of the session itself (Claude Code's `asyncRewake`) that
//! starts when a turn ends and asks the service, again and again, whether
//! something should wake the session. It needs no second process and works for a
//! session open in a terminal, where the host daemon must not resume it.
//!
//! The same rules as for the host daemon apply: only an ask (or the answer to an
//! ask sent with `--wait`) wakes, at most [`MAX_WAKES_PER_HOUR`] times an hour,
//! and only a session that is idle. The first call of a waiter marks the session
//! idle (its turn has just ended); a checkpoint of the session (the inbox read by
//! its hooks) moves `last_seen` past that, and the session is working again.

use super::*;

/// A waiter that asked within this long is alive (it asks at least every 25 s).
pub const WAITER_ALIVE: i64 = 90;

/// What the waiter of an idle session hands to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Woken {
    /// The waiting messages, each under its fixed header.
    pub text: String,
    pub message_ids: Vec<i64>,
    /// `msg:<project>/<topic>` of the delivered messages, for the open pages.
    pub topics: Vec<String>,
}

/// For a session whose waiter is alive: whether the session is idle. `None`
/// when it has no live waiter.
pub(crate) fn live_waiter(
    conn: &Connection,
    handle: &str,
    now: i64,
) -> rusqlite::Result<Option<bool>> {
    let row: Option<(Option<i64>, Option<i64>, i64)> = conn
        .query_row(
            "SELECT waiter_seen, idle_since, last_seen FROM sessions WHERE handle = ?1",
            [handle],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    Ok(match row {
        Some((Some(seen), idle_since, last_seen)) if now - seen < WAITER_ALIVE => {
            Some(idle_since.is_some_and(|i| i >= last_seen))
        }
        _ => None,
    })
}

/// Whether something that wakes is waiting for `handle`.
fn wake_worthy(conn: &Connection, handle: &str, now: i64) -> rusqlite::Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM deliveries d JOIN messages m ON m.id = d.message_id
             WHERE d.handle = ?1 AND d.state = 'queued' AND m.created_at > ?2
               AND ((m.kind = 'ask' AND (m.reply_by IS NULL OR m.reply_by > ?3))
                    OR (m.kind = 'answer' AND EXISTS (SELECT 1 FROM messages q WHERE q.id = m.answers AND q.wait = 1)))
             LIMIT 1",
            params![handle, now - 86_400, now],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

impl Store {
    /// One question of the waiter of `handle`: is there something to wake the
    /// session with? `start` is the first question of a waiter, asked when the
    /// session's turn has just ended. The messages handed over are delivered and
    /// the wake is counted.
    pub fn wait_for_wake(
        &self,
        agent: &Agent,
        handle: &str,
        start: bool,
        now: i64,
    ) -> Result<Option<Woken>, SessionError> {
        let conn = self.conn();
        let me = crate::registry::owned(&conn, agent, handle)?;
        if me.ended(now) {
            return Err(SessionError::Gone);
        }
        if start {
            conn.execute(
                "UPDATE sessions SET last_seen = ?2, idle_since = ?2, waiter_seen = ?2, process_gone_at = NULL
                 WHERE handle = ?1",
                params![handle, now],
            )?;
        } else {
            conn.execute(
                "UPDATE sessions SET waiter_seen = ?2 WHERE handle = ?1",
                params![handle, now],
            )?;
        }
        if live_waiter(&conn, handle, now)? != Some(true) {
            return Ok(None);
        }
        expire_wakes(&conn, now)?;
        expire_queue(&conn, handle, now)?;
        if !wake_worthy(&conn, handle, now)? {
            return Ok(None);
        }
        // A wake the host was asked for and has not done yet: the waiter does it.
        let pending: Option<i64> = conn
            .query_row(
                "SELECT id FROM wakes WHERE handle = ?1 AND state IN ('pending', 'claimed') ORDER BY id LIMIT 1",
                [handle],
                |r| r.get(0),
            )
            .optional()?;
        match pending {
            Some(id) => {
                conn.execute(
                    "UPDATE wakes SET state = 'done', note = 'by its waiter' WHERE id = ?1",
                    [id],
                )?;
            }
            None if wakes_lately(&conn, handle, now)? >= MAX_WAKES_PER_HOUR => return Ok(None),
            None => {
                conn.execute(
                    "INSERT INTO wakes (handle, created_at, not_before, state, note)
                     VALUES (?1, ?2, ?2, 'done', 'by its waiter')",
                    params![handle, now],
                )?;
            }
        }
        let mut waiting = queued_for(&conn, handle)?;
        let mut topics = Vec::new();
        for item in &mut waiting {
            item.rendered = render(item);
            conn.execute(
                "UPDATE deliveries SET state = 'delivered', delivered_at = ?3 WHERE message_id = ?1 AND handle = ?2",
                params![item.id, handle, now],
            )?;
            let topic = format!("msg:{}/{}", item.project, item.topic);
            if !topics.contains(&topic) {
                topics.push(topic);
            }
        }
        conn.execute(
            "UPDATE sessions SET idle_since = NULL WHERE handle = ?1",
            [handle],
        )?;
        Ok(Some(Woken {
            text: waiting
                .iter()
                .map(|i| i.rendered.as_str())
                .collect::<Vec<_>>()
                .join(SEPARATOR),
            message_ids: waiting.iter().map(|i| i.id).collect(),
            topics,
        }))
    }
}

#[cfg(test)]
#[path = "waiter_test.rs"]
mod tests;
