//! The SQL of the wake area: wakes, hosts, the waiter columns of sessions and their
//! processes. Each function runs on a connection or an open transaction; one blanket
//! impl over [`OnConn`] exposes them as [`WakeStore`] for both `Sqlite` and `SqliteTx`.

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::OnConn;
use crate::storage::{ProcessRecord, StoredWake, WaiterSeen, WakeState, WakeStore, WakeUpdate};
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
        "UPDATE sessions SET last_seen = ?2, idle_since = ?2, waiter_seen = ?2, process_gone_at = NULL, ephemeral = 0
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
           AND (last_seen > ?3 OR alive_at > ?3) AND steward = 0",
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

fn set_alive(conn: &Connection, handle: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET alive_at = ?2 WHERE handle = ?1",
        params![handle, now],
    )?;
    Ok(())
}

fn set_process_gone(conn: &Connection, handle: &str, at: Option<i64>) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET process_gone_at = ?2 WHERE handle = ?1",
        params![handle, at],
    )?;
    Ok(())
}

fn wake_blocked(conn: &Connection, handle: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT wake_blocked FROM sessions WHERE handle = ?1",
        [handle],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()
    .map(Option::flatten)
}

fn set_wake_blocked(conn: &Connection, handle: &str, reason: Option<&str>) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET wake_blocked = ?2 WHERE handle = ?1",
        params![handle, reason],
    )?;
    Ok(())
}

fn last_wake_at(conn: &Connection, handle: &str) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT MAX(created_at) FROM wakes WHERE handle = ?1",
        [handle],
        |r| r.get(0),
    )
}

fn purge_wakes(conn: &Connection, before: i64) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM wakes WHERE created_at < ?1 AND state IN ('done', 'expired')",
        [before],
    )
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
    fn set_alive(&self, handle: &str, now: i64) -> Result<()> {
        self.on(|c| set_alive(c, handle, now))
    }

    fn set_process_gone(&self, handle: &str, at: Option<i64>) -> Result<()> {
        self.on(|c| set_process_gone(c, handle, at))
    }
    fn wake_blocked(&self, handle: &str) -> Result<Option<String>> {
        self.on(|c| wake_blocked(c, handle))
    }
    fn set_wake_blocked(&self, handle: &str, reason: Option<&str>) -> Result<()> {
        self.on(|c| set_wake_blocked(c, handle, reason))
    }
    fn last_wake_at(&self, handle: &str) -> Result<Option<i64>> {
        self.on(|c| last_wake_at(c, handle))
    }
    fn purge_wakes(&self, before: i64) -> Result<usize> {
        self.on(|c| purge_wakes(c, before))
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
}
