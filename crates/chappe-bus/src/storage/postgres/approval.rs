//! The SQL of the approval area on PostgreSQL. [`on_both!`] exposes it as [`ApprovalStore`]
//! for `Postgres` and `PostgresTx`.

use postgres::{Client, Row};

use super::{OnClient, on_both};
use crate::messaging::{Approval, ApprovalState};
use crate::storage::{ApprovalCounts, ApprovalStore, NewApproval};
use crate::store::Result;

/// The columns [`row`] reads, in its order.
const COLUMNS: &str = "id, handle, project, action, target, ref, state, created_at, expires_at";

fn row(r: &Row) -> Result<Approval> {
    Ok(Approval {
        id: r.try_get(0)?,
        handle: r.try_get(1)?,
        project: r.try_get(2)?,
        action: r.try_get(3)?,
        target: r.try_get(4)?,
        head: r.try_get(5)?,
        state: ApprovalState::parse(r.try_get::<_, &str>(6)?),
        created_at: r.try_get(7)?,
        expires_at: r.try_get(8)?,
    })
}

fn due_approvals(c: &mut Client, now: i64) -> Result<Vec<Approval>> {
    c.query(
        &format!(
            "SELECT {COLUMNS} FROM approvals WHERE state = 'pending' AND expires_at <= $1 ORDER BY id"
        ),
        &[&now],
    )?
    .iter()
    .map(row)
    .collect()
}

fn set_approval_state(c: &mut Client, id: i64, state: ApprovalState, now: i64) -> Result<()> {
    c.execute(
        "UPDATE approvals SET state = $2, decided_at = $3 WHERE id = $1",
        &[&id, &state.as_str(), &now],
    )?;
    Ok(())
}

fn approval_counts(c: &mut Client, handle: &str, since: i64) -> Result<ApprovalCounts> {
    let r = c.query_one(
        "SELECT COUNT(*) FILTER (WHERE state = 'pending'), COUNT(*) FILTER (WHERE created_at > $2)
         FROM approvals WHERE handle = $1",
        &[&handle, &since],
    )?;
    Ok(ApprovalCounts {
        pending: r.try_get(0)?,
        lately: r.try_get(1)?,
    })
}

/// The owned form of a [`NewApproval`], to take to the connection thread.
struct OwnedApproval {
    id: i64,
    handle: String,
    project: String,
    action: String,
    target: String,
    head: Option<String>,
    created_at: i64,
    expires_at: i64,
}

impl From<&NewApproval<'_>> for OwnedApproval {
    fn from(n: &NewApproval<'_>) -> Self {
        OwnedApproval {
            id: n.id,
            handle: n.handle.into(),
            project: n.project.into(),
            action: n.action.into(),
            target: n.target.into(),
            head: n.head.map(str::to_string),
            created_at: n.created_at,
            expires_at: n.expires_at,
        }
    }
}

fn add_approval(c: &mut Client, n: &OwnedApproval) -> Result<()> {
    c.execute(
        "INSERT INTO approvals (id, handle, project, action, target, ref, created_at, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        &[
            &n.id,
            &n.handle,
            &n.project,
            &n.action,
            &n.target,
            &n.head,
            &n.created_at,
            &n.expires_at,
        ],
    )?;
    Ok(())
}

fn approval(c: &mut Client, id: i64) -> Result<Option<Approval>> {
    c.query_opt(
        &format!("SELECT {COLUMNS} FROM approvals WHERE id = $1"),
        &[&id],
    )?
    .as_ref()
    .map(row)
    .transpose()
}

fn pending_approvals(c: &mut Client) -> Result<Vec<Approval>> {
    c.query(
        &format!("SELECT {COLUMNS} FROM approvals WHERE state = 'pending' ORDER BY id"),
        &[],
    )?
    .iter()
    .map(row)
    .collect()
}

on_both! {
    impl ApprovalStore {
        fn due_approvals(&self, now: i64) -> Result<Vec<Approval>> {
            self.on(move |c| due_approvals(c, now))
        }
        fn set_approval_state(&self, id: i64, state: ApprovalState, now: i64) -> Result<()> {
            self.on(move |c| set_approval_state(c, id, state, now))
        }
        fn approval_counts(&self, handle: &str, since: i64) -> Result<ApprovalCounts> {
            let handle = handle.to_owned();
            self.on(move |c| approval_counts(c, &handle, since))
        }
        fn add_approval(&self, new: &NewApproval<'_>) -> Result<()> {
            let new = OwnedApproval::from(new);
            self.on(move |c| add_approval(c, &new))
        }
        fn approval(&self, id: i64) -> Result<Option<Approval>> {
            self.on(move |c| approval(c, id))
        }
        fn pending_approvals(&self) -> Result<Vec<Approval>> {
            self.on(pending_approvals)
        }
    }
}
