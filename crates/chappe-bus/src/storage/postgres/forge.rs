//! The SQL of the forge area on PostgreSQL: deliveries, leases, claims, counted activity,
//! the state of each default branch, digests and the webhook log. [`on_both!`] exposes it
//! as [`ForgeStore`] for `Postgres` and `PostgresTx`.

use std::collections::HashMap;

use postgres::Client;

use super::{OnClient, on_both};
use crate::dormant::BranchPull;
use crate::forge::{Claim, Lease, LeaseKind};
use crate::storage::{
    DueDigest, ForgeActivity, ForgeHorizon, ForgeStore, LeaseFacts, NewClaim, NewLease,
};
use crate::store::Result;

/// Webhook log entries are kept this long.
const KEEP_LOGS_SECS: i64 = crate::stats::KEEP_LOGS_SECS;

fn forget_forge_before(c: &mut Client, h: &ForgeHorizon) -> Result<()> {
    c.execute(
        "DELETE FROM forge_deliveries WHERE at < $1",
        &[&h.deliveries],
    )?;
    c.execute("DELETE FROM leases WHERE until < $1", &[&h.leases])?;
    c.execute("DELETE FROM claims WHERE at < $1", &[&h.leases])?;
    c.execute("DELETE FROM activity WHERE at < $1", &[&h.activity])?;
    c.execute("DELETE FROM branch_pulls WHERE at < $1", &[&h.activity])?;
    Ok(())
}

fn log_webhook(
    c: &mut Client,
    forge: &str,
    repo: &str,
    event: &str,
    outcome: &str,
    now: i64,
) -> Result<()> {
    c.execute(
        "INSERT INTO webhook_log (at, forge, repo, event, outcome) VALUES ($1, $2, $3, $4, $5)",
        &[&now, &forge, &repo, &event, &outcome],
    )?;
    c.execute(
        "DELETE FROM webhook_log WHERE at < $1 AND at < (SELECT MAX(w.at) FROM webhook_log AS w WHERE w.repo = webhook_log.repo)",
        &[&(now - KEEP_LOGS_SECS)],
    )?;
    Ok(())
}

fn webhook_last(c: &mut Client, repo: &str) -> Result<Option<i64>> {
    let row = c.query_one(
        "SELECT MAX(at) FROM webhook_log WHERE lower(repo) = $1",
        &[&repo],
    )?;
    Ok(row.try_get(0)?)
}

fn note_delivery(c: &mut Client, id: &str, at: i64) -> Result<bool> {
    let fresh = c.execute(
        "INSERT INTO forge_deliveries (id, at) VALUES ($1, $2) ON CONFLICT (id) DO NOTHING",
        &[&id, &at],
    )?;
    Ok(fresh > 0)
}

fn forget_comment(c: &mut Client, repo: &str, comment_id: i64) -> Result<()> {
    c.execute(
        "DELETE FROM leases WHERE repo = $1 AND comment_id = $2",
        &[&repo, &comment_id],
    )?;
    c.execute(
        "DELETE FROM claims WHERE repo = $1 AND comment_id = $2",
        &[&repo, &comment_id],
    )?;
    Ok(())
}

/// The owned form of a [`NewClaim`], to take to the connection thread.
struct OwnedClaim {
    repo: String,
    issue: i64,
    comment_id: i64,
    title: String,
    agent: Option<String>,
    worktree: Option<String>,
    branch: Option<String>,
    at: i64,
}

impl From<&NewClaim<'_>> for OwnedClaim {
    fn from(c: &NewClaim<'_>) -> Self {
        OwnedClaim {
            repo: c.repo.to_owned(),
            issue: c.issue,
            comment_id: c.comment_id,
            title: c.title.to_owned(),
            agent: c.agent.map(str::to_owned),
            worktree: c.worktree.map(str::to_owned),
            branch: c.branch.map(str::to_owned),
            at: c.at,
        }
    }
}

fn record_claim(c: &mut Client, cl: &OwnedClaim) -> Result<()> {
    c.execute(
        "INSERT INTO claims (repo, issue, comment_id, title, agent, worktree, branch, state, at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, 'claimed', $8)
         ON CONFLICT (repo, comment_id) DO UPDATE SET
             title = excluded.title, agent = excluded.agent, worktree = excluded.worktree,
             branch = excluded.branch",
        &[
            &cl.repo,
            &cl.issue,
            &cl.comment_id,
            &cl.title,
            &cl.agent,
            &cl.worktree,
            &cl.branch,
            &cl.at,
        ],
    )?;
    Ok(())
}

fn release_claims(c: &mut Client, repo: &str, issue: i64, agent: Option<&str>) -> Result<()> {
    c.execute(
        "UPDATE claims SET state = 'released' WHERE repo = $1 AND issue = $2 AND state = 'claimed'
           AND ($3::text IS NULL OR agent IS NULL OR agent = $3)",
        &[&repo, &issue, &agent],
    )?;
    Ok(())
}

fn count_activity(
    c: &mut Client,
    kind: ForgeActivity,
    repo: &str,
    reference: &str,
    project: &str,
    at: i64,
) -> Result<()> {
    c.execute(
        "INSERT INTO activity (kind, repo, ref, project, at) VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (kind, repo, ref) DO NOTHING",
        &[&kind.as_str(), &repo, &reference, &project, &at],
    )?;
    Ok(())
}

fn lease_facts(
    c: &mut Client,
    repo: &str,
    issue: i64,
    agent: &str,
    comment_id: i64,
) -> Result<LeaseFacts> {
    let seen = c.query_opt(
        "SELECT kind FROM leases WHERE repo = $1 AND comment_id = $2",
        &[&repo, &comment_id],
    )?;
    let before: Option<String> = c
        .query_opt(
            "SELECT kind FROM leases
             WHERE repo = $1 AND issue = $2 AND agent = $3 AND comment_id < $4
             ORDER BY comment_id DESC LIMIT 1",
            &[&repo, &issue, &agent, &comment_id],
        )?
        .map(|r| r.try_get(0))
        .transpose()?;
    Ok(LeaseFacts {
        seen: seen.is_some(),
        before: before.as_deref().and_then(LeaseKind::parse),
    })
}

/// The owned form of a [`NewLease`], to take to the connection thread.
struct OwnedLease {
    repo: String,
    issue: i64,
    comment_id: i64,
    title: String,
    kind: LeaseKind,
    agent: String,
    action: Option<String>,
    result: Option<String>,
    starts: Option<i64>,
    until: i64,
    created_at: i64,
}

impl From<&NewLease<'_>> for OwnedLease {
    fn from(l: &NewLease<'_>) -> Self {
        OwnedLease {
            repo: l.repo.to_owned(),
            issue: l.issue,
            comment_id: l.comment_id,
            title: l.title.to_owned(),
            kind: l.kind,
            agent: l.agent.to_owned(),
            action: l.action.map(str::to_owned),
            result: l.result.map(str::to_owned),
            starts: l.starts,
            until: l.until,
            created_at: l.created_at,
        }
    }
}

fn record_lease(c: &mut Client, l: &OwnedLease) -> Result<()> {
    c.execute(
        "INSERT INTO leases
             (repo, issue, comment_id, title, kind, agent, action, result, starts, until, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
         ON CONFLICT (repo, comment_id) DO UPDATE SET
             title = excluded.title, kind = excluded.kind, agent = excluded.agent,
             action = excluded.action, result = excluded.result, starts = excluded.starts,
             until = excluded.until",
        &[
            &l.repo,
            &l.issue,
            &l.comment_id,
            &l.title,
            &l.kind.as_str(),
            &l.agent,
            &l.action,
            &l.result,
            &l.starts,
            &l.until,
            &l.created_at,
        ],
    )?;
    Ok(())
}

fn mark_branch_merged(c: &mut Client, repo: &str, branch: &str) -> Result<usize> {
    let n = c.execute(
        "UPDATE claims SET state = 'merged' WHERE repo = $1 AND branch = $2 AND state = 'claimed'",
        &[&repo, &branch],
    )?;
    Ok(usize::try_from(n).unwrap_or(usize::MAX))
}

fn note_branch_pull(
    c: &mut Client,
    project: &str,
    branch: &str,
    open: bool,
    at: i64,
) -> Result<()> {
    c.execute(
        "INSERT INTO branch_pulls (project, branch, open, green, at) VALUES ($1, $2, $3, 0, $4)
         ON CONFLICT (project, branch) DO UPDATE SET open = excluded.open, at = excluded.at",
        &[&project, &branch, &i64::from(open), &at],
    )?;
    Ok(())
}

fn note_branch_checks(c: &mut Client, project: &str, branch: &str, green: bool) -> Result<()> {
    c.execute(
        "UPDATE branch_pulls SET green = $3 WHERE project = $1 AND branch = $2",
        &[&project, &branch, &i64::from(green)],
    )?;
    Ok(())
}

fn branch_pull(c: &mut Client, project: &str, branch: &str) -> Result<Option<BranchPull>> {
    c.query_opt(
        "SELECT open, green FROM branch_pulls WHERE project = $1 AND branch = $2",
        &[&project, &branch],
    )?
    .map(|r| {
        let (open, green): (i64, i64) = (r.try_get(0)?, r.try_get(1)?);
        Ok(BranchPull {
            open: open != 0,
            green: green != 0,
        })
    })
    .transpose()
}

fn red_workflows(c: &mut Client, repo: &str) -> Result<Vec<String>> {
    c.query(
        "SELECT workflow FROM main_state WHERE repo = $1 AND red = 1
         ORDER BY workflow COLLATE \"C\"",
        &[&repo],
    )?
    .iter()
    .map(|r| r.try_get(0).map_err(Into::into))
    .collect()
}

fn set_main_state(c: &mut Client, repo: &str, workflow: &str, red: bool, since: i64) -> Result<()> {
    c.execute(
        "INSERT INTO main_state (repo, workflow, red, since) VALUES ($1, $2, $3, $4)
         ON CONFLICT (repo, workflow) DO UPDATE SET red = excluded.red, since = excluded.since",
        &[&repo, &workflow, &i64::from(red), &since],
    )?;
    Ok(())
}

fn leases_in_force(c: &mut Client, now: i64) -> Result<Vec<Lease>> {
    c.query(
        "SELECT l.repo, l.issue, l.title, l.kind, l.agent, l.action, l.until FROM leases l
         WHERE l.kind <> 'released' AND l.until > $1
           AND l.comment_id = (SELECT MAX(o.comment_id) FROM leases o
                               WHERE o.repo = l.repo AND o.issue = l.issue AND o.agent = l.agent)
         ORDER BY l.until, l.repo COLLATE \"C\", l.issue, l.agent COLLATE \"C\"",
        &[&now],
    )?
    .iter()
    .map(|r| {
        let kind: &str = r.try_get(3)?;
        Ok(Lease {
            repo: r.try_get(0)?,
            issue: r.try_get(1)?,
            title: r.try_get(2)?,
            kind: LeaseKind::parse(kind).unwrap_or(LeaseKind::Using),
            agent: r.try_get(4)?,
            action: r.try_get(5)?,
            until: r.try_get(6)?,
        })
    })
    .collect()
}

fn open_claims(c: &mut Client) -> Result<Vec<Claim>> {
    c.query(
        "SELECT repo, issue, title, worktree, branch, state = 'merged', agent, at FROM claims
         WHERE state IN ('claimed', 'merged') ORDER BY at, comment_id, repo COLLATE \"C\"",
        &[],
    )?
    .iter()
    .map(|r| {
        Ok(Claim {
            repo: r.try_get(0)?,
            issue: r.try_get(1)?,
            title: r.try_get(2)?,
            agent: r.try_get(6)?,
            worktree: r.try_get(3)?,
            branch: r.try_get(4)?,
            merged: r.try_get(5)?,
            at: r.try_get(7)?,
        })
    })
    .collect()
}

/// The references of `kind` counted for `project` on `day`, by number. A reference is a
/// number; one that is not sorts as 0, as SQLite's `CAST` makes it.
fn activity_refs(
    c: &mut Client,
    project: &str,
    day: i64,
    kind: ForgeActivity,
) -> Result<Vec<String>> {
    c.query(
        "SELECT ref FROM activity WHERE project = $1 AND kind = $2 AND at / 86400 = $3
         ORDER BY COALESCE(substring(ref FROM '^[0-9]+')::numeric, 0), ref COLLATE \"C\"",
        &[&project, &kind.as_str(), &day],
    )?
    .iter()
    .map(|r| r.try_get(0).map_err(Into::into))
    .collect()
}

fn due_digests(c: &mut Client, today: i64, from_day: i64) -> Result<Vec<DueDigest>> {
    let due = c
        .query(
            "SELECT DISTINCT a.project COLLATE \"C\" AS project, a.at / 86400 AS day
             FROM activity a
             WHERE a.at / 86400 < $1 AND a.at / 86400 >= $2
               AND NOT EXISTS (SELECT 1 FROM digests d
                               WHERE d.project = a.project AND d.day = a.at / 86400)
             ORDER BY day, project",
            &[&today, &from_day],
        )?
        .iter()
        .map(|r| Ok((r.try_get::<_, String>(0)?, r.try_get::<_, i64>(1)?)))
        .collect::<Result<Vec<_>>>()?;
    due.into_iter()
        .map(|(project, day)| {
            let merged = activity_refs(c, &project, day, ForgeActivity::Merged)?;
            let claimed = activity_refs(c, &project, day, ForgeActivity::Claimed)?.len();
            Ok(DueDigest {
                project,
                day,
                merged,
                claimed,
            })
        })
        .collect()
}

fn record_digest(c: &mut Client, project: &str, day: i64) -> Result<()> {
    c.execute(
        "INSERT INTO digests (project, day) VALUES ($1, $2)",
        &[&project, &day],
    )?;
    Ok(())
}

fn activity_counts(c: &mut Client, since: i64) -> Result<HashMap<String, (i64, i64)>> {
    let mut out: HashMap<String, (i64, i64)> = HashMap::new();
    for r in c.query(
        "SELECT project, COUNT(*) FROM activity WHERE kind = 'merged' AND at > $1
         GROUP BY project",
        &[&since],
    )? {
        out.entry(r.try_get(0)?).or_default().0 = r.try_get(1)?;
    }
    for r in c.query(
        "SELECT s.project, COUNT(*) FROM wakes w JOIN sessions s ON s.handle = w.handle
         WHERE w.created_at > $1 GROUP BY s.project",
        &[&since],
    )? {
        out.entry(r.try_get(0)?).or_default().1 = r.try_get(1)?;
    }
    Ok(out)
}

on_both! {
    impl ForgeStore {
        fn forget_forge_before(&self, horizon: &ForgeHorizon) -> Result<()> {
            let horizon = *horizon;
            self.in_tx(move |c| forget_forge_before(c, &horizon))
        }
        fn note_delivery(&self, id: &str, at: i64) -> Result<bool> {
            let id = id.to_owned();
            self.on(move |c| note_delivery(c, &id, at))
        }
        fn forget_comment(&self, repo: &str, comment_id: i64) -> Result<()> {
            let repo = repo.to_owned();
            self.in_tx(move |c| forget_comment(c, &repo, comment_id))
        }
        fn record_claim(&self, claim: &NewClaim<'_>) -> Result<()> {
            let claim = OwnedClaim::from(claim);
            self.on(move |c| record_claim(c, &claim))
        }
        fn release_claims(&self, repo: &str, issue: i64, agent: Option<&str>) -> Result<()> {
            let (repo, agent) = (repo.to_owned(), agent.map(str::to_owned));
            self.on(move |c| release_claims(c, &repo, issue, agent.as_deref()))
        }
        fn count_activity(
            &self,
            kind: ForgeActivity,
            repo: &str,
            reference: &str,
            project: &str,
            at: i64,
        ) -> Result<()> {
            let (repo, reference, project) =
                (repo.to_owned(), reference.to_owned(), project.to_owned());
            self.on(move |c| count_activity(c, kind, &repo, &reference, &project, at))
        }
        fn lease_facts(
            &self,
            repo: &str,
            issue: i64,
            agent: &str,
            comment_id: i64,
        ) -> Result<LeaseFacts> {
            let (repo, agent) = (repo.to_owned(), agent.to_owned());
            self.in_tx(move |c| lease_facts(c, &repo, issue, &agent, comment_id))
        }
        fn record_lease(&self, lease: &NewLease<'_>) -> Result<()> {
            let lease = OwnedLease::from(lease);
            self.on(move |c| record_lease(c, &lease))
        }
        fn mark_branch_merged(&self, repo: &str, branch: &str) -> Result<usize> {
            let (repo, branch) = (repo.to_owned(), branch.to_owned());
            self.on(move |c| mark_branch_merged(c, &repo, &branch))
        }
        fn note_branch_pull(&self, project: &str, branch: &str, open: bool, at: i64) -> Result<()> {
            let (project, branch) = (project.to_owned(), branch.to_owned());
            self.on(move |c| note_branch_pull(c, &project, &branch, open, at))
        }
        fn note_branch_checks(&self, project: &str, branch: &str, green: bool) -> Result<()> {
            let (project, branch) = (project.to_owned(), branch.to_owned());
            self.on(move |c| note_branch_checks(c, &project, &branch, green))
        }
        fn branch_pull(&self, project: &str, branch: &str) -> Result<Option<BranchPull>> {
            let (project, branch) = (project.to_owned(), branch.to_owned());
            self.on(move |c| branch_pull(c, &project, &branch))
        }
        fn red_workflows(&self, repo: &str) -> Result<Vec<String>> {
            let repo = repo.to_owned();
            self.on(move |c| red_workflows(c, &repo))
        }
        fn set_main_state(&self, repo: &str, workflow: &str, red: bool, since: i64) -> Result<()> {
            let (repo, workflow) = (repo.to_owned(), workflow.to_owned());
            self.on(move |c| set_main_state(c, &repo, &workflow, red, since))
        }
        fn leases_in_force(&self, now: i64) -> Result<Vec<Lease>> {
            self.on(move |c| leases_in_force(c, now))
        }
        fn open_claims(&self) -> Result<Vec<Claim>> {
            self.on(open_claims)
        }
        fn due_digests(&self, today: i64, from_day: i64) -> Result<Vec<DueDigest>> {
            self.in_tx(move |c| due_digests(c, today, from_day))
        }
        fn record_digest(&self, project: &str, day: i64) -> Result<()> {
            let project = project.to_owned();
            self.on(move |c| record_digest(c, &project, day))
        }
        fn activity_counts(&self, since: i64) -> Result<HashMap<String, (i64, i64)>> {
            self.in_tx(move |c| activity_counts(c, since))
        }
        fn webhook_last(&self, repo: &str) -> Result<Option<i64>> {
            let repo = repo.to_string();
            self.on(move |c| webhook_last(c, &repo))
        }
        fn log_webhook(
            &self,
            forge: &str,
            repo: &str,
            event: &str,
            outcome: &str,
            now: i64,
        ) -> Result<()> {
            let (forge, repo, event, outcome) =
                (forge.to_owned(), repo.to_owned(), event.to_owned(), outcome.to_owned());
            self.in_tx(move |c| log_webhook(c, &forge, &repo, &event, &outcome, now))
        }
    }
}
