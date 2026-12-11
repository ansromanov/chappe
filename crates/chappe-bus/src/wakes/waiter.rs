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
use crate::messaging::{close_unanswered, take_notes};

/// A waiter that asked within this long is alive (it asks at least every 25 s);
/// after that an ask is handed to the host daemon.
pub const WAITER_ALIVE: i64 = 45;

/// Which call of a waiter this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitCall {
    /// The first call of a waiter: the session's turn has just ended.
    Start,
    /// A later request of the same waiter: it is still alive.
    Poll,
    /// Another look within the same request: nothing is written about the waiter.
    Again,
}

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
            "SELECT waiter_seen, idle_since, last_seen FROM sessions WHERE handle = ?1 AND left_at IS NULL",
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
    /// The hook has printed what the waiter handed over: now it is delivered.
    /// Returns how many messages that settled; an unknown or repeated id counts none.
    pub fn ack_handed(
        &self,
        agent: &Agent,
        handle: &str,
        message_ids: &[i64],
        now: i64,
    ) -> Result<usize, SessionError> {
        let conn = self.conn();
        if crate::registry::owned(&conn, agent, handle)?.ended(now) {
            return Err(SessionError::Gone);
        }
        let mut settled = 0;
        for id in message_ids {
            settled += conn.execute(
                "UPDATE deliveries SET state = 'delivered', delivered_at = ?3
                 WHERE message_id = ?1 AND handle = ?2 AND state = 'handed'",
                params![id, handle, now],
            )?;
        }
        Ok(settled)
    }

    /// One question of the waiter of `handle`: is there something to wake the
    /// session with? See [`WaitCall`]. The messages are handed over (delivered once
    /// the hook acknowledges them, see [`Store::ack_handed`]) and the wake is counted.
    pub fn wait_for_wake(
        &self,
        agent: &Agent,
        handle: &str,
        call: WaitCall,
        now: i64,
    ) -> Result<Option<Woken>, SessionError> {
        let conn = self.conn();
        let me = crate::registry::owned(&conn, agent, handle)?;
        if me.ended(now) {
            return Err(SessionError::Gone);
        }
        if call == WaitCall::Start {
            conn.execute(
                "UPDATE sessions SET last_seen = ?2, idle_since = ?2, waiter_seen = ?2, process_gone_at = NULL
                 WHERE handle = ?1",
                params![handle, now],
            )?;
        } else if call == WaitCall::Poll {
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
        // A wake the host is carrying out right now is left to it; one it was
        // asked for and has not taken yet, the waiter does.
        let wake: Option<(i64, String)> = conn
            .query_row(
                "SELECT id, state FROM wakes WHERE handle = ?1 AND state IN ('pending', 'claimed') ORDER BY id LIMIT 1",
                [handle],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match wake {
            Some((_, state)) if state == "claimed" => return Ok(None),
            Some((id, _)) => {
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
        close_unanswered(&conn, handle, now)?;
        let notes = take_notes(&conn, handle, now)?;
        let mut waiting = queued_for(&conn, handle)?;
        let mut topics = Vec::new();
        for item in &mut waiting {
            item.rendered = render(item);
            conn.execute(
                "UPDATE deliveries SET state = 'handed', handed_at = ?3 WHERE message_id = ?1 AND handle = ?2",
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
            text: notes
                .iter()
                .map(String::as_str)
                .chain(waiting.iter().map(|i| i.rendered.as_str()))
                .collect::<Vec<_>>()
                .join(SEPARATOR),
            message_ids: waiting.iter().map(|i| i.id).collect(),
            topics,
        }))
    }
}

#[cfg(test)]
mod tests;
