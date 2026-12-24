//! The SQL of the forge area. One blanket impl over [`OnConn`] exposes it as
//! [`ForgeStore`] for both `Sqlite` and `SqliteTx`.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};

use super::OnConn;
use crate::dormant::BranchPull;
use crate::forge::{Claim, Lease, LeaseKind};
use crate::storage::{
    DueDigest, ForgeActivity, ForgeHorizon, ForgeStore, LeaseFacts, NewClaim, NewLease,
};
use crate::store::Result;

fn forget_forge_before(conn: &Connection, h: &ForgeHorizon) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM forge_deliveries WHERE at < ?1", [h.deliveries])?;
    conn.execute("DELETE FROM leases WHERE until < ?1", [h.leases])?;
    conn.execute("DELETE FROM claims WHERE at < ?1", [h.leases])?;
    conn.execute("DELETE FROM activity WHERE at < ?1", [h.activity])?;
    conn.execute("DELETE FROM branch_pulls WHERE at < ?1", [h.activity])?;
    Ok(())
}

fn log_webhook(
    conn: &Connection,
    forge: &str,
    repo: &str,
    event: &str,
    outcome: &str,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO webhook_log (at, forge, repo, event, outcome) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![now, forge, repo, event, outcome],
    )?;
    conn.execute(
        "DELETE FROM webhook_log WHERE at < ?1 AND at < (SELECT MAX(w.at) FROM webhook_log AS w WHERE w.repo = webhook_log.repo)",
        [now - crate::stats::KEEP_LOGS_SECS],
    )?;
    Ok(())
}

fn webhook_last(conn: &Connection, repo: &str) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT MAX(at) FROM webhook_log WHERE lower(repo) = ?1",
        [repo],
        |r| r.get(0),
    )
}

fn note_delivery(conn: &Connection, id: &str, at: i64) -> rusqlite::Result<bool> {
    let fresh = conn.execute(
        "INSERT OR IGNORE INTO forge_deliveries (id, at) VALUES (?1, ?2)",
        params![id, at],
    )?;
    Ok(fresh > 0)
}

fn forget_comment(conn: &Connection, repo: &str, comment_id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM leases WHERE repo = ?1 AND comment_id = ?2",
        params![repo, comment_id],
    )?;
    conn.execute(
        "DELETE FROM claims WHERE repo = ?1 AND comment_id = ?2",
        params![repo, comment_id],
    )?;
    Ok(())
}

fn record_claim(conn: &Connection, c: &NewClaim<'_>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO claims (repo, issue, comment_id, title, agent, worktree, branch, state, at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'claimed', ?8)
         ON CONFLICT (repo, comment_id) DO UPDATE SET title = ?4, agent = ?5, worktree = ?6, branch = ?7",
        params![c.repo, c.issue, c.comment_id, c.title, c.agent, c.worktree, c.branch, c.at],
    )?;
    Ok(())
}

fn release_claims(
    conn: &Connection,
    repo: &str,
    issue: i64,
    agent: Option<&str>,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE claims SET state = 'released' WHERE repo = ?1 AND issue = ?2 AND state = 'claimed'
           AND (?3 IS NULL OR agent IS NULL OR agent = ?3)",
        params![repo, issue, agent],
    )?;
    Ok(())
}

fn count_activity(
    conn: &Connection,
    kind: ForgeActivity,
    repo: &str,
    reference: &str,
    project: &str,
    at: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO activity (kind, repo, ref, project, at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![kind.as_str(), repo, reference, project, at],
    )?;
    Ok(())
}

fn lease_facts(
    conn: &Connection,
    repo: &str,
    issue: i64,
    agent: &str,
    comment_id: i64,
) -> rusqlite::Result<LeaseFacts> {
    let seen: Option<String> = conn
        .query_row(
            "SELECT kind FROM leases WHERE repo = ?1 AND comment_id = ?2",
            params![repo, comment_id],
            |r| r.get(0),
        )
        .optional()?;
    let before: Option<String> = conn
        .query_row(
            "SELECT kind FROM leases WHERE repo = ?1 AND issue = ?2 AND agent = ?3 AND comment_id < ?4
             ORDER BY comment_id DESC LIMIT 1",
            params![repo, issue, agent, comment_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(LeaseFacts {
        seen: seen.is_some(),
        before: before.as_deref().and_then(LeaseKind::parse),
    })
}

fn record_lease(conn: &Connection, l: &NewLease<'_>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO leases (repo, issue, comment_id, title, kind, agent, action, result, starts, until, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT (repo, comment_id) DO UPDATE SET
             title = ?4, kind = ?5, agent = ?6, action = ?7, result = ?8, starts = ?9, until = ?10",
        params![
            l.repo,
            l.issue,
            l.comment_id,
            l.title,
            l.kind.as_str(),
            l.agent,
            l.action,
            l.result,
            l.starts,
            l.until,
            l.created_at
        ],
    )?;
    Ok(())
}

fn mark_branch_merged(conn: &Connection, repo: &str, branch: &str) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE claims SET state = 'merged' WHERE repo = ?1 AND branch = ?2 AND state = 'claimed'",
        params![repo, branch],
    )
}

fn note_branch_pull(
    conn: &Connection,
    project: &str,
    branch: &str,
    open: bool,
    at: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO branch_pulls (project, branch, open, green, at) VALUES (?1, ?2, ?3, 0, ?4)
         ON CONFLICT (project, branch) DO UPDATE SET open = ?3, at = ?4",
        params![project, branch, open, at],
    )?;
    Ok(())
}

fn note_branch_checks(
    conn: &Connection,
    project: &str,
    branch: &str,
    green: bool,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE branch_pulls SET green = ?3 WHERE project = ?1 AND branch = ?2",
        params![project, branch, green],
    )?;
    Ok(())
}

fn branch_pull(
    conn: &Connection,
    project: &str,
    branch: &str,
) -> rusqlite::Result<Option<BranchPull>> {
    conn.query_row(
        "SELECT open, green FROM branch_pulls WHERE project = ?1 AND branch = ?2",
        params![project, branch],
        |r| {
            Ok(BranchPull {
                open: r.get(0)?,
                green: r.get(1)?,
            })
        },
    )
    .optional()
}

fn red_workflows(conn: &Connection, repo: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn
        .prepare("SELECT workflow FROM main_state WHERE repo = ?1 AND red = 1 ORDER BY workflow")?;
    stmt.query_map([repo], |r| r.get(0))?.collect()
}

fn set_main_state(
    conn: &Connection,
    repo: &str,
    workflow: &str,
    red: bool,
    since: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO main_state (repo, workflow, red, since) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (repo, workflow) DO UPDATE SET red = ?3, since = ?4",
        params![repo, workflow, red, since],
    )?;
    Ok(())
}

fn leases_in_force(conn: &Connection, now: i64) -> rusqlite::Result<Vec<Lease>> {
    let mut stmt = conn.prepare(
        "SELECT l.repo, l.issue, l.title, l.kind, l.agent, l.action, l.until FROM leases l
         WHERE l.kind <> 'released' AND l.until > ?1
           AND l.comment_id = (SELECT MAX(o.comment_id) FROM leases o
                               WHERE o.repo = l.repo AND o.issue = l.issue AND o.agent = l.agent)
         ORDER BY l.until, l.repo, l.issue",
    )?;
    stmt.query_map([now], |r| {
        let kind: String = r.get(3)?;
        Ok(Lease {
            repo: r.get(0)?,
            issue: r.get(1)?,
            title: r.get(2)?,
            kind: LeaseKind::parse(&kind).unwrap_or(LeaseKind::Using),
            agent: r.get(4)?,
            action: r.get(5)?,
            until: r.get(6)?,
        })
    })?
    .collect()
}

fn open_claims(conn: &Connection) -> rusqlite::Result<Vec<Claim>> {
    let mut stmt = conn.prepare(
        "SELECT repo, issue, title, worktree, branch, state = 'merged', agent, at FROM claims
         WHERE state IN ('claimed', 'merged') ORDER BY at, comment_id",
    )?;
    stmt.query_map([], |r| {
        Ok(Claim {
            repo: r.get(0)?,
            issue: r.get(1)?,
            title: r.get(2)?,
            agent: r.get(6)?,
            worktree: r.get(3)?,
            branch: r.get(4)?,
            merged: r.get(5)?,
            at: r.get(7)?,
        })
    })?
    .collect()
}

fn activity_refs(
    conn: &Connection,
    project: &str,
    day: i64,
    kind: ForgeActivity,
) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT ref FROM activity WHERE project = ?1 AND kind = ?2 AND at / 86400 = ?3
         ORDER BY CAST(ref AS INTEGER)",
    )?;
    stmt.query_map(params![project, kind.as_str(), day], |r| r.get(0))?
        .collect()
}

fn due_digests(conn: &Connection, today: i64, from_day: i64) -> rusqlite::Result<Vec<DueDigest>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT a.project, a.at / 86400 FROM activity a
         WHERE a.at / 86400 < ?1 AND a.at / 86400 >= ?2
           AND NOT EXISTS (SELECT 1 FROM digests d WHERE d.project = a.project AND d.day = a.at / 86400)
         ORDER BY 2, 1",
    )?;
    let due: Vec<(String, i64)> = stmt
        .query_map(params![today, from_day], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    due.into_iter()
        .map(|(project, day)| {
            let merged = activity_refs(conn, &project, day, ForgeActivity::Merged)?;
            let claimed = activity_refs(conn, &project, day, ForgeActivity::Claimed)?.len();
            Ok(DueDigest {
                project,
                day,
                merged,
                claimed,
            })
        })
        .collect()
}

fn record_digest(conn: &Connection, project: &str, day: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO digests (project, day) VALUES (?1, ?2)",
        params![project, day],
    )?;
    Ok(())
}

fn activity_counts(conn: &Connection, since: i64) -> rusqlite::Result<HashMap<String, (i64, i64)>> {
    let mut out: HashMap<String, (i64, i64)> = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT project, COUNT(*) FROM activity WHERE kind = 'merged' AND at > ?1 GROUP BY project",
    )?;
    for row in stmt.query_map([since], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })? {
        let (project, merged) = row?;
        out.entry(project).or_default().0 = merged;
    }
    let mut stmt = conn.prepare(
        "SELECT s.project, COUNT(*) FROM wakes w JOIN sessions s ON s.handle = w.handle
         WHERE w.created_at > ?1 GROUP BY s.project",
    )?;
    for row in stmt.query_map([since], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
    })? {
        let (project, wakes) = row?;
        out.entry(project).or_default().1 = wakes;
    }
    Ok(out)
}

impl<T: OnConn> ForgeStore for T {
    fn forget_forge_before(&self, horizon: &ForgeHorizon) -> Result<()> {
        self.in_tx(|c| forget_forge_before(c, horizon))
    }
    fn note_delivery(&self, id: &str, at: i64) -> Result<bool> {
        self.on(|c| note_delivery(c, id, at))
    }
    fn forget_comment(&self, repo: &str, comment_id: i64) -> Result<()> {
        self.in_tx(|c| forget_comment(c, repo, comment_id))
    }
    fn record_claim(&self, claim: &NewClaim<'_>) -> Result<()> {
        self.on(|c| record_claim(c, claim))
    }
    fn release_claims(&self, repo: &str, issue: i64, agent: Option<&str>) -> Result<()> {
        self.on(|c| release_claims(c, repo, issue, agent))
    }
    fn count_activity(
        &self,
        kind: ForgeActivity,
        repo: &str,
        reference: &str,
        project: &str,
        at: i64,
    ) -> Result<()> {
        self.on(|c| count_activity(c, kind, repo, reference, project, at))
    }
    fn lease_facts(
        &self,
        repo: &str,
        issue: i64,
        agent: &str,
        comment_id: i64,
    ) -> Result<LeaseFacts> {
        self.on(|c| lease_facts(c, repo, issue, agent, comment_id))
    }
    fn record_lease(&self, lease: &NewLease<'_>) -> Result<()> {
        self.on(|c| record_lease(c, lease))
    }
    fn mark_branch_merged(&self, repo: &str, branch: &str) -> Result<usize> {
        self.on(|c| mark_branch_merged(c, repo, branch))
    }
    fn note_branch_pull(&self, project: &str, branch: &str, open: bool, at: i64) -> Result<()> {
        self.on(|c| note_branch_pull(c, project, branch, open, at))
    }
    fn note_branch_checks(&self, project: &str, branch: &str, green: bool) -> Result<()> {
        self.on(|c| note_branch_checks(c, project, branch, green))
    }
    fn branch_pull(&self, project: &str, branch: &str) -> Result<Option<BranchPull>> {
        self.on(|c| branch_pull(c, project, branch))
    }
    fn red_workflows(&self, repo: &str) -> Result<Vec<String>> {
        self.on(|c| red_workflows(c, repo))
    }
    fn set_main_state(&self, repo: &str, workflow: &str, red: bool, since: i64) -> Result<()> {
        self.on(|c| set_main_state(c, repo, workflow, red, since))
    }
    fn leases_in_force(&self, now: i64) -> Result<Vec<Lease>> {
        self.on(|c| leases_in_force(c, now))
    }
    fn open_claims(&self) -> Result<Vec<Claim>> {
        self.on(open_claims)
    }
    fn due_digests(&self, today: i64, from_day: i64) -> Result<Vec<DueDigest>> {
        self.on(|c| due_digests(c, today, from_day))
    }
    fn record_digest(&self, project: &str, day: i64) -> Result<()> {
        self.on(|c| record_digest(c, project, day))
    }
    fn activity_counts(&self, since: i64) -> Result<HashMap<String, (i64, i64)>> {
        self.on(|c| activity_counts(c, since))
    }
    fn webhook_last(&self, repo: &str) -> Result<Option<i64>> {
        self.on(|c| webhook_last(c, repo))
    }
    fn log_webhook(
        &self,
        forge: &str,
        repo: &str,
        event: &str,
        outcome: &str,
        now: i64,
    ) -> Result<()> {
        self.in_tx(|c| log_webhook(c, forge, repo, event, outcome, now))
    }
}
