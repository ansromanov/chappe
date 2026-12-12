//! The SQL of the approval area. One blanket impl over [`OnConn`] exposes it as
//! [`ApprovalStore`] for both `Sqlite` and `SqliteTx`.

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::OnConn;
use crate::messaging::{Approval, ApprovalState};
use crate::storage::{ApprovalCounts, ApprovalStore, NewApproval};
use crate::store::Result;

/// The columns [`row`] reads, in its order.
const COLUMNS: &str = "id, handle, project, action, target, ref, state, created_at, expires_at";

fn row(r: &Row<'_>) -> rusqlite::Result<Approval> {
    Ok(Approval {
        id: r.get(0)?,
        handle: r.get(1)?,
        project: r.get(2)?,
        action: r.get(3)?,
        target: r.get(4)?,
        head: r.get(5)?,
        state: ApprovalState::parse(&r.get::<_, String>(6)?),
        created_at: r.get(7)?,
        expires_at: r.get(8)?,
    })
}

fn due_approvals(conn: &Connection, now: i64) -> rusqlite::Result<Vec<Approval>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM approvals WHERE state = 'pending' AND expires_at <= ?1 ORDER BY id"
    ))?;
    stmt.query_map([now], row)?.collect()
}

fn set_approval_state(
    conn: &Connection,
    id: i64,
    state: ApprovalState,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE approvals SET state = ?2, decided_at = ?3 WHERE id = ?1",
        params![id, state.as_str(), now],
    )?;
    Ok(())
}

fn approval_counts(
    conn: &Connection,
    handle: &str,
    since: i64,
) -> rusqlite::Result<ApprovalCounts> {
    let pending = conn.query_row(
        "SELECT COUNT(*) FROM approvals WHERE handle = ?1 AND state = 'pending'",
        [handle],
        |r| r.get(0),
    )?;
    let lately = conn.query_row(
        "SELECT COUNT(*) FROM approvals WHERE handle = ?1 AND created_at > ?2",
        params![handle, since],
        |r| r.get(0),
    )?;
    Ok(ApprovalCounts { pending, lately })
}

fn add_approval(conn: &Connection, n: &NewApproval<'_>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO approvals (id, handle, project, action, target, ref, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            n.id,
            n.handle,
            n.project,
            n.action,
            n.target,
            n.head,
            n.created_at,
            n.expires_at
        ],
    )?;
    Ok(())
}

fn approval(conn: &Connection, id: i64) -> rusqlite::Result<Option<Approval>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM approvals WHERE id = ?1"),
        [id],
        row,
    )
    .optional()
}

fn pending_approvals(conn: &Connection) -> rusqlite::Result<Vec<Approval>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM approvals WHERE state = 'pending' ORDER BY id"
    ))?;
    stmt.query_map([], row)?.collect()
}

impl<T: OnConn> ApprovalStore for T {
    fn due_approvals(&self, now: i64) -> Result<Vec<Approval>> {
        self.on(|c| due_approvals(c, now))
    }
    fn set_approval_state(&self, id: i64, state: ApprovalState, now: i64) -> Result<()> {
        self.on(|c| set_approval_state(c, id, state, now))
    }
    fn approval_counts(&self, handle: &str, since: i64) -> Result<ApprovalCounts> {
        self.in_tx(|c| approval_counts(c, handle, since))
    }
    fn add_approval(&self, new: &NewApproval<'_>) -> Result<()> {
        self.on(|c| add_approval(c, new))
    }
    fn approval(&self, id: i64) -> Result<Option<Approval>> {
        self.on(|c| approval(c, id))
    }
    fn pending_approvals(&self) -> Result<Vec<Approval>> {
        self.on(pending_approvals)
    }
}
