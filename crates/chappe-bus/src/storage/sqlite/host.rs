//! The SQL of the host area on SQLite: the reports of the host daemons and the facts of the
//! Hosts page. One blanket impl over [`OnConn`] exposes it as [`HostStore`] for both `Sqlite`
//! and `SqliteTx`.

use rusqlite::{Connection, params};

use super::OnConn;
use crate::storage::{HostPoll, HostStore, LastWake, StoredHostReport, ToolSignal, WakeState};
use crate::store::Result;

fn put_host_report(conn: &Connection, machine: &str, body: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO host_report (machine, reported_at, body) VALUES (?1, ?2, ?3)
         ON CONFLICT (machine) DO UPDATE SET reported_at = excluded.reported_at, body = excluded.body",
        params![machine, now, body],
    )?;
    Ok(())
}

fn host_reports(conn: &Connection) -> rusqlite::Result<Vec<StoredHostReport>> {
    let mut stmt =
        conn.prepare("SELECT machine, reported_at, body FROM host_report ORDER BY machine")?;
    stmt.query_map([], |r| {
        Ok(StoredHostReport {
            machine: r.get(0)?,
            reported_at: r.get(1)?,
            body: r.get(2)?,
        })
    })?
    .collect()
}

fn host_polls(conn: &Connection) -> rusqlite::Result<Vec<HostPoll>> {
    let mut stmt = conn.prepare("SELECT machine, last_poll FROM hosts ORDER BY machine")?;
    stmt.query_map([], |r| {
        Ok(HostPoll {
            machine: r.get(0)?,
            last_poll: r.get(1)?,
        })
    })?
    .collect()
}

fn last_wakes(conn: &Connection) -> rusqlite::Result<Vec<LastWake>> {
    let mut stmt = conn.prepare(
        "SELECT machine, tool, created_at, state, attempts, note FROM (
             SELECT s.machine, s.tool, w.created_at, w.state, w.attempts, w.note,
                    ROW_NUMBER() OVER (PARTITION BY s.machine, s.tool
                                       ORDER BY w.created_at DESC, w.id DESC) AS n
             FROM wakes w JOIN sessions s ON s.handle = w.handle
         ) WHERE n = 1 ORDER BY machine, tool",
    )?;
    stmt.query_map([], |r| {
        let state: String = r.get(3)?;
        Ok(LastWake {
            machine: r.get(0)?,
            tool: r.get(1)?,
            at: r.get(2)?,
            // The table's CHECK allows only the four states.
            state: WakeState::parse(&state).unwrap_or(WakeState::Expired),
            attempts: r.get(4)?,
            note: r.get(5)?,
        })
    })?
    .collect()
}

fn tool_signals(conn: &Connection) -> rusqlite::Result<Vec<ToolSignal>> {
    let mut stmt = conn.prepare(
        "SELECT machine, tool, MAX(last_seen) FROM sessions
         GROUP BY machine, tool ORDER BY machine, tool",
    )?;
    stmt.query_map([], |r| {
        Ok(ToolSignal {
            machine: r.get(0)?,
            tool: r.get(1)?,
            last_seen: r.get(2)?,
        })
    })?
    .collect()
}

impl<T: OnConn> HostStore for T {
    fn put_host_report(&self, machine: &str, body: &str, now: i64) -> Result<()> {
        self.on(|c| put_host_report(c, machine, body, now))
    }
    fn host_reports(&self) -> Result<Vec<StoredHostReport>> {
        self.on(host_reports)
    }
    fn host_polls(&self) -> Result<Vec<HostPoll>> {
        self.on(host_polls)
    }
    fn last_wakes(&self) -> Result<Vec<LastWake>> {
        self.on(last_wakes)
    }
    fn tool_signals(&self) -> Result<Vec<ToolSignal>> {
        self.on(tool_signals)
    }
}
