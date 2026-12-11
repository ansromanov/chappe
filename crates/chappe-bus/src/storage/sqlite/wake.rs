//! The SQL of the wake area: wakes, hosts, the waiter columns of sessions and their
//! processes. Each function runs on a connection or an open transaction; one blanket
//! impl over [`OnConn`] exposes them as [`WakeStore`] for both `Sqlite` and `SqliteTx`.

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::OnConn;
use crate::message::Kind;
use crate::storage::{
    ProcessRecord, QueuedMessage, StoredWake, WaiterSeen, WakeState, WakeStore, WakeUpdate,
};
use crate::store::Result;

/// Wake log entries are kept this long.
const KEEP_LOGS_SECS: i64 = crate::stats::KEEP_LOGS_SECS;

fn host_seen(conn: &Connection, machine: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO hosts (machine, last_poll) VALUES (?1, ?2)
         ON CONFLICT (machine) DO UPDATE SET last_poll = excluded.last_poll",
        params![machine, now],
    )?;
    Ok(())
}

fn host_last_poll(conn: &Connection, machine: &str) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT last_poll FROM hosts WHERE machine = ?1",
        [machine],
        |r| r.get(0),
    )
    .optional()
}

fn waiter(conn: &Connection, handle: &str) -> rusqlite::Result<Option<WaiterSeen>> {
    conn.query_row(
        "SELECT waiter_seen, idle_since, last_seen FROM sessions WHERE handle = ?1 AND left_at IS NULL",
        [handle],
        |r| {
            Ok(WaiterSeen {
                waiter_seen: r.get(0)?,
                idle_since: r.get(1)?,
                last_seen: r.get(2)?,
            })
        },
    )
    .optional()
}

fn waiter_started(conn: &Connection, handle: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET last_seen = ?2, idle_since = ?2, waiter_seen = ?2, process_gone_at = NULL
         WHERE handle = ?1",
        params![handle, now],
    )?;
    Ok(())
}

fn waiter_polled(conn: &Connection, handle: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET waiter_seen = ?2 WHERE handle = ?1",
        params![handle, now],
    )?;
    Ok(())
}

fn end_idle(conn: &Connection, handle: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET idle_since = NULL WHERE handle = ?1",
        [handle],
    )?;
    Ok(())
}

fn process_records(
    conn: &Connection,
    machine: &str,
    tool: &str,
    seen_after: i64,
) -> rusqlite::Result<Vec<ProcessRecord>> {
    let mut stmt = conn.prepare(
        "SELECT handle, session_id, process_gone_at FROM sessions
         WHERE machine = ?1 AND tool = ?2 AND left_at IS NULL AND session_id IS NOT NULL
           AND last_seen > ?3 AND steward = 0",
    )?;
    stmt.query_map(params![machine, tool, seen_after], |r| {
        Ok(ProcessRecord {
            handle: r.get(0)?,
            session_id: r.get(1)?,
            process_gone_at: r.get(2)?,
        })
    })?
    .collect()
}

fn set_process_gone(conn: &Connection, handle: &str, at: Option<i64>) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET process_gone_at = ?2 WHERE handle = ?1",
        params![handle, at],
    )?;
    Ok(())
}

const WAKE_COLUMNS: &str = "w.id, w.handle, w.state, w.attempts";

fn row_to_wake(r: &Row<'_>) -> rusqlite::Result<StoredWake> {
    let state: String = r.get(2)?;
    Ok(StoredWake {
        id: r.get(0)?,
        handle: r.get(1)?,
        state: WakeState::parse(&state).ok_or(rusqlite::Error::InvalidColumnType(
            2,
            "state".into(),
            rusqlite::types::Type::Text,
        ))?,
        attempts: r.get(3)?,
    })
}

fn open_wake(conn: &Connection, handle: &str) -> rusqlite::Result<Option<StoredWake>> {
    conn.query_row(
        &format!(
            "SELECT {WAKE_COLUMNS} FROM wakes w
             WHERE w.handle = ?1 AND w.state IN ('pending', 'claimed') ORDER BY w.id LIMIT 1"
        ),
        [handle],
        row_to_wake,
    )
    .optional()
}

fn wakes_since(conn: &Connection, handle: &str, since: i64) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM wakes WHERE handle = ?1 AND created_at > ?2 AND state IN ('pending', 'claimed', 'done')",
        params![handle, since],
        |r| r.get(0),
    )
}

fn add_wake(
    conn: &Connection,
    handle: &str,
    state: WakeState,
    note: Option<&str>,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO wakes (handle, created_at, not_before, state, note) VALUES (?1, ?2, ?2, ?3, ?4)",
        params![handle, now, state.as_str(), note],
    )?;
    Ok(())
}

fn stale_wakes(conn: &Connection, created_by: i64) -> rusqlite::Result<Vec<StoredWake>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {WAKE_COLUMNS} FROM wakes w
         WHERE w.state IN ('pending', 'claimed') AND w.created_at <= ?1 ORDER BY w.id"
    ))?;
    stmt.query_map([created_by], row_to_wake)?.collect()
}

fn due_wakes(
    conn: &Connection,
    machine: &str,
    now: i64,
    limit: usize,
) -> rusqlite::Result<Vec<StoredWake>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {WAKE_COLUMNS} FROM wakes w JOIN sessions s ON s.handle = w.handle
         WHERE w.state IN ('pending', 'claimed') AND w.not_before <= ?1 AND s.machine = ?2
         ORDER BY w.id LIMIT ?3"
    ))?;
    stmt.query_map(params![now, machine, limit as i64], row_to_wake)?
        .collect()
}

fn wake(conn: &Connection, id: i64) -> rusqlite::Result<Option<StoredWake>> {
    conn.query_row(
        &format!("SELECT {WAKE_COLUMNS} FROM wakes w WHERE w.id = ?1"),
        [id],
        row_to_wake,
    )
    .optional()
}

fn update_wake(conn: &Connection, id: i64, u: WakeUpdate<'_>) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE wakes SET state = ?2, note = COALESCE(?3, note), attempts = COALESCE(?4, attempts),
             not_before = COALESCE(?5, not_before)
         WHERE id = ?1",
        params![id, u.state.as_str(), u.note, u.attempts, u.not_before],
    )?;
    Ok(())
}

fn log_wake(conn: &Connection, machine: &str, outcome: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM wake_log WHERE at < ?1", [now - KEEP_LOGS_SECS])?;
    conn.execute(
        "INSERT INTO wake_log (at, machine, outcome) VALUES (?1, ?2, ?3)",
        params![now, machine, outcome],
    )?;
    Ok(())
}

const QUEUED_COLUMNS: &str =
    "m.id, m.kind, m.sender, m.sender_name, s.tool, s.machine, m.project, m.topic, m.text,
     m.created_at, m.reply_by,
     m.kind = 'answer' AND EXISTS (SELECT 1 FROM messages q WHERE q.id = m.answers AND q.wait = 1)";

fn row_to_queued(r: &Row<'_>, at: usize) -> rusqlite::Result<QueuedMessage> {
    let kind: String = r.get(at + 1)?;
    let tool: Option<String> = r.get(at + 4)?;
    let machine: Option<String> = r.get(at + 5)?;
    Ok(QueuedMessage {
        id: r.get(at)?,
        kind: Kind::parse(&kind).ok_or(rusqlite::Error::InvalidColumnType(
            at + 1,
            "kind".into(),
            rusqlite::types::Type::Text,
        ))?,
        sender: r.get(at + 2)?,
        sender_name: r.get(at + 3)?,
        agent: tool.zip(machine).map(|(t, m)| format!("{t}@{m}")),
        project: r.get(at + 6)?,
        topic: r.get(at + 7)?,
        text: r.get(at + 8)?,
        created_at: r.get(at + 9)?,
        reply_by: r.get(at + 10)?,
        answers_waiting_ask: r.get(at + 11)?,
    })
}

fn queued(conn: &Connection, handle: &str) -> rusqlite::Result<Vec<QueuedMessage>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {QUEUED_COLUMNS}
         FROM deliveries d JOIN messages m ON m.id = d.message_id LEFT JOIN sessions s ON s.handle = m.sender
         WHERE d.handle = ?1 AND d.state = 'queued' ORDER BY m.id"
    ))?;
    stmt.query_map([handle], |r| row_to_queued(r, 0))?.collect()
}

fn queued_on(conn: &Connection, machine: &str) -> rusqlite::Result<Vec<(String, QueuedMessage)>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT r.handle, {QUEUED_COLUMNS}
         FROM deliveries d JOIN messages m ON m.id = d.message_id
         JOIN sessions r ON r.handle = d.handle
         LEFT JOIN sessions s ON s.handle = m.sender
         WHERE d.state = 'queued' AND r.machine = ?1 AND r.left_at IS NULL
         ORDER BY r.handle, m.id"
    ))?;
    stmt.query_map([machine], |r| Ok((r.get(0)?, row_to_queued(r, 1)?)))?
        .collect()
}

fn leave_note(conn: &Connection, handle: &str, text: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO notes (handle, text, created_at) VALUES (?1, ?2, ?3)",
        params![handle, text, now],
    )?;
    Ok(())
}

fn mark_ask_told(conn: &Connection, message_id: i64, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO ask_closed (message_id, at) VALUES (?1, ?2)",
        params![message_id, now],
    )?;
    Ok(())
}

fn mark_delivered(conn: &Connection, handle: &str, ids: &[i64], now: i64) -> rusqlite::Result<()> {
    for m in ids {
        conn.execute(
            "UPDATE deliveries SET state = 'delivered', delivered_at = ?3
             WHERE message_id = ?1 AND handle = ?2 AND state = 'queued'",
            params![m, handle, now],
        )?;
    }
    Ok(())
}

fn hand_over(conn: &Connection, handle: &str, ids: &[i64], now: i64) -> rusqlite::Result<()> {
    for id in ids {
        conn.execute(
            "UPDATE deliveries SET state = 'handed', handed_at = ?3 WHERE message_id = ?1 AND handle = ?2",
            params![id, handle, now],
        )?;
    }
    Ok(())
}

fn settle_handed(
    conn: &Connection,
    handle: &str,
    ids: &[i64],
    now: i64,
) -> rusqlite::Result<usize> {
    let mut settled = 0;
    for id in ids {
        settled += conn.execute(
            "UPDATE deliveries SET state = 'delivered', delivered_at = ?3
             WHERE message_id = ?1 AND handle = ?2 AND state = 'handed'",
            params![id, handle, now],
        )?;
    }
    Ok(settled)
}

/// Delegates to the messaging queue (transitional: it moves with the messaging area).
fn take_notes(conn: &Connection, handle: &str, now: i64) -> rusqlite::Result<Vec<String>> {
    crate::messaging::close_unanswered(conn, handle, now)?;
    crate::messaging::take_notes(conn, handle, now)
}

impl<T: OnConn> WakeStore for T {
    fn host_seen(&self, machine: &str, now: i64) -> Result<()> {
        self.on(|c| host_seen(c, machine, now))
    }
    fn host_last_poll(&self, machine: &str) -> Result<Option<i64>> {
        self.on(|c| host_last_poll(c, machine))
    }
    fn waiter(&self, handle: &str) -> Result<Option<WaiterSeen>> {
        self.on(|c| waiter(c, handle))
    }
    fn waiter_started(&self, handle: &str, now: i64) -> Result<()> {
        self.on(|c| waiter_started(c, handle, now))
    }
    fn waiter_polled(&self, handle: &str, now: i64) -> Result<()> {
        self.on(|c| waiter_polled(c, handle, now))
    }
    fn end_idle(&self, handle: &str) -> Result<()> {
        self.on(|c| end_idle(c, handle))
    }
    fn process_records(&self, machine: &str, tool: &str, after: i64) -> Result<Vec<ProcessRecord>> {
        self.on(|c| process_records(c, machine, tool, after))
    }
    fn set_process_gone(&self, handle: &str, at: Option<i64>) -> Result<()> {
        self.on(|c| set_process_gone(c, handle, at))
    }
    fn open_wake(&self, handle: &str) -> Result<Option<StoredWake>> {
        self.on(|c| open_wake(c, handle))
    }
    fn wakes_since(&self, handle: &str, since: i64) -> Result<i64> {
        self.on(|c| wakes_since(c, handle, since))
    }
    fn add_wake(&self, handle: &str, state: WakeState, note: Option<&str>, now: i64) -> Result<()> {
        self.on(|c| add_wake(c, handle, state, note, now))
    }
    fn stale_wakes(&self, created_by: i64) -> Result<Vec<StoredWake>> {
        self.on(|c| stale_wakes(c, created_by))
    }
    fn due_wakes(&self, machine: &str, now: i64, limit: usize) -> Result<Vec<StoredWake>> {
        self.on(|c| due_wakes(c, machine, now, limit))
    }
    fn wake(&self, id: i64) -> Result<Option<StoredWake>> {
        self.on(|c| wake(c, id))
    }
    fn update_wake(&self, id: i64, update: WakeUpdate<'_>) -> Result<()> {
        self.on(|c| update_wake(c, id, update))
    }
    fn log_wake(&self, machine: &str, outcome: &str, now: i64) -> Result<()> {
        self.in_tx(|c| log_wake(c, machine, outcome, now))
    }
    fn queued(&self, handle: &str) -> Result<Vec<QueuedMessage>> {
        self.on(|c| queued(c, handle))
    }
    fn queued_on(&self, machine: &str) -> Result<Vec<(String, QueuedMessage)>> {
        self.on(|c| queued_on(c, machine))
    }
    fn expire_queue(&self, handle: &str, now: i64) -> Result<()> {
        self.in_tx(|c| crate::messaging::expire_queue(c, handle, now))
    }
    fn take_notes(&self, handle: &str, now: i64) -> Result<Vec<String>> {
        self.in_tx(|c| take_notes(c, handle, now))
    }
    fn leave_note(&self, handle: &str, text: &str, now: i64) -> Result<()> {
        self.on(|c| leave_note(c, handle, text, now))
    }
    fn mark_ask_told(&self, message_id: i64, now: i64) -> Result<()> {
        self.on(|c| mark_ask_told(c, message_id, now))
    }
    fn mark_delivered(&self, handle: &str, ids: &[i64], now: i64) -> Result<()> {
        self.in_tx(|c| mark_delivered(c, handle, ids, now))
    }
    fn hand_over(&self, handle: &str, ids: &[i64], now: i64) -> Result<()> {
        self.in_tx(|c| hand_over(c, handle, ids, now))
    }
    fn settle_handed(&self, handle: &str, ids: &[i64], now: i64) -> Result<usize> {
        self.in_tx(|c| settle_handed(c, handle, ids, now))
    }
}
