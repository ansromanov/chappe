//! Approval requests: an agent asks the owner to allow one sensitive action. The card is a
//! message of kind `approve`; the owner decides on its thread page. The answer reaches the agent
//! as a message of the owner in the thread of the card. An approval is a signal, not a credential:
//! chappe executes nothing. It names one action, one target and one commit, and is used once.

use super::compose::Fields;
use super::*;

/// The closed list of actions an agent can ask about.
pub const APPROVE_ACTIONS: [&str; 8] = [
    "merge",
    "release",
    "deploy",
    "delete",
    "settings",
    "spend",
    "force-push",
    "other",
];
/// How long a request lives when `--by` is not given.
pub const APPROVE_DEFAULT_SECS: i64 = 3600;
/// Pending requests of one session at a time, and requests in an hour.
pub const MAX_PENDING_APPROVALS: i64 = 2;
pub const MAX_APPROVALS_PER_HOUR: i64 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalState {
    Pending,
    Approved,
    Denied,
    Expired,
}

impl ApprovalState {
    pub fn as_str(self) -> &'static str {
        match self {
            ApprovalState::Pending => "pending",
            ApprovalState::Approved => "approved",
            ApprovalState::Denied => "denied",
            ApprovalState::Expired => "expired",
        }
    }

    fn parse(s: &str) -> ApprovalState {
        match s {
            "approved" => ApprovalState::Approved,
            "denied" => ApprovalState::Denied,
            "expired" => ApprovalState::Expired,
            _ => ApprovalState::Pending,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Approval {
    /// The id of the card (a message).
    pub id: i64,
    pub handle: String,
    pub project: String,
    pub action: String,
    pub target: String,
    /// The commit the approval is bound to, when the agent gave one.
    pub head: Option<String>,
    pub state: ApprovalState,
    pub created_at: i64,
    pub expires_at: i64,
}

impl Approval {
    /// What the approval is for, on one line.
    pub fn summary(&self) -> String {
        match &self.head {
            Some(h) => format!("{} {} at {h}", self.action, self.target),
            None => format!("{} {}", self.action, self.target),
        }
    }
}

const COLUMNS: &str = "id, handle, project, action, target, ref, state, created_at, expires_at";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Approval> {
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

/// The budget of a session: two pending requests, six in an hour.
pub(super) fn check_budget(
    conn: &Connection,
    handle: &str,
    now: i64,
) -> rusqlite::Result<Option<(&'static str, String)>> {
    let pending: i64 = conn.query_row(
        "SELECT COUNT(*) FROM approvals WHERE handle = ?1 AND state = 'pending'",
        [handle],
        |r| r.get(0),
    )?;
    if pending >= MAX_PENDING_APPROVALS {
        return Ok(Some((
            "approvals-pending",
            format!(
                "budget: {MAX_PENDING_APPROVALS} approval requests may wait at once; wait for a decision"
            ),
        )));
    }
    let hour: i64 = conn.query_row(
        "SELECT COUNT(*) FROM approvals WHERE handle = ?1 AND created_at > ?2",
        params![handle, now - HOUR],
        |r| r.get(0),
    )?;
    if hour >= MAX_APPROVALS_PER_HOUR {
        return Ok(Some((
            "approvals-hour",
            format!("budget: {MAX_APPROVALS_PER_HOUR} approval requests per hour per session"),
        )));
    }
    Ok(None)
}

/// Writes the request of the card `id`.
pub(super) fn record(
    conn: &Connection,
    me: &Session,
    f: &Fields,
    id: i64,
    expires_at: i64,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO approvals (id, handle, project, action, target, ref, created_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            id,
            me.handle,
            me.project,
            f.action.as_deref().unwrap_or_default(),
            f.target.as_deref().unwrap_or_default(),
            f.head,
            now,
            expires_at
        ],
    )?;
    Ok(())
}

/// The message of the owner that tells the agent how its request ended.
fn answer_text(a: &Approval, state: ApprovalState) -> String {
    let verdict = match state {
        ApprovalState::Approved => "APPROVED",
        ApprovalState::Denied => "DENIED",
        _ => "EXPIRED, which counts as denied",
    };
    let mut text = format!(
        "Your approval request #{}: {verdict}. It was for {}.",
        a.id,
        a.summary()
    );
    if state == ApprovalState::Approved {
        text.push_str(
            " This holds for that action, target and commit only, once; if the commit changed, ask again.",
        );
    }
    text
}

/// Writes the answer into the thread of the card and queues it for the agent. Returns the id,
/// or none when the card is gone.
fn tell_agent(
    conn: &Connection,
    a: &Approval,
    state: ApprovalState,
    now: i64,
) -> rusqlite::Result<Option<i64>> {
    let topic: Option<String> = conn
        .query_row("SELECT topic FROM messages WHERE id = ?1", [a.id], |r| {
            r.get(0)
        })
        .optional()?;
    let Some(topic) = topic else {
        return Ok(None);
    };
    conn.execute(
        "INSERT INTO messages (project, topic, sender, kind, text, created_at, target, to_handle, reply_to)
         VALUES (?1, ?2, ?3, 'announce', ?4, ?5, ?6, ?6, ?7)",
        params![a.project, topic, OWNER, answer_text(a, state), now, a.handle, a.id],
    )?;
    let id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO deliveries (message_id, handle, state) VALUES (?1, ?2, 'queued')",
        params![id, a.handle],
    )?;
    Ok(Some(id))
}

/// Requests whose time has passed are denied, and the agents are told.
pub(crate) fn expire_approvals(conn: &Connection, now: i64) -> rusqlite::Result<()> {
    let due: Vec<Approval> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM approvals WHERE state = 'pending' AND expires_at <= ?1"
        ))?;
        stmt.query_map([now], row)?
            .collect::<std::result::Result<Vec<_>, _>>()?
    };
    for a in due {
        conn.execute(
            "UPDATE approvals SET state = 'expired', decided_at = ?2 WHERE id = ?1",
            params![a.id, now],
        )?;
        tell_agent(conn, &a, ApprovalState::Expired, now)?;
    }
    Ok(())
}

impl Store {
    pub fn approval(&self, id: i64, now: i64) -> Result<Option<Approval>> {
        let conn = self.conn();
        expire_approvals(&conn, now)?;
        Ok(conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM approvals WHERE id = ?1"),
                [id],
                row,
            )
            .optional()?)
    }

    /// The requests that wait for the owner, oldest first.
    pub fn pending_approvals(&self, now: i64) -> Result<Vec<Approval>> {
        let conn = self.conn();
        expire_approvals(&conn, now)?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM approvals WHERE state = 'pending' ORDER BY id"
        ))?;
        Ok(stmt
            .query_map([], row)?
            .collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// The owner decides. A decision is final: on a request that was decided or has expired this
    /// changes nothing and returns it as it is. The agent gets the answer in the thread of the
    /// card, and an idle one is woken like the receiver of an ask.
    pub fn decide_approval(&self, id: i64, approve: bool, now: i64) -> Result<Option<Approval>> {
        let decided = {
            let conn = self.conn();
            expire_approvals(&conn, now)?;
            let Some(mut a) = conn
                .query_row(
                    &format!("SELECT {COLUMNS} FROM approvals WHERE id = ?1"),
                    [id],
                    row,
                )
                .optional()?
            else {
                return Ok(None);
            };
            if a.state != ApprovalState::Pending {
                return Ok(Some(a));
            }
            a.state = if approve {
                ApprovalState::Approved
            } else {
                ApprovalState::Denied
            };
            conn.execute(
                "UPDATE approvals SET state = ?2, decided_at = ?3 WHERE id = ?1",
                params![id, a.state.as_str(), now],
            )?;
            a
        };
        // The same writer as for a reply: stored, queued, and an idle session is woken. An agent
        // that has left does not stop the decision from standing.
        let topic: Option<String> = self
            .conn()
            .query_row("SELECT topic FROM messages WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(topic) = topic {
            let text = answer_text(&decided, decided.state);
            match self.owner_message(
                &decided.handle,
                &decided.project,
                &topic,
                &text,
                Some(id),
                now,
            ) {
                Ok(_) | Err(SendError::Unavailable(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(Some(decided))
    }
}

#[cfg(test)]
mod tests;
