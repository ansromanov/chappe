//! The SQL of the coordination area (#307) on SQLite.
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::OnConn;
use crate::storage::coord::{
    BusLease, CoordStore, LeaseWait, Mode, PullSeen, Quiet, QuietMember, RepoFileRow, WebhookUse,
};
use crate::store::Result;

/// The column is checked by the schema.
fn mode_of(text: String) -> Mode {
    Mode::parse(&text).unwrap_or(Mode::Exclusive)
}

fn lease(r: &Row<'_>) -> rusqlite::Result<BusLease> {
    Ok(BusLease {
        scope: r.get(0)?,
        resource: r.get(1)?,
        holder: r.get(2)?,
        mode: mode_of(r.get(3)?),
        since: r.get(4)?,
        until: r.get(5)?,
    })
}

fn wait(r: &Row<'_>) -> rusqlite::Result<LeaseWait> {
    Ok(LeaseWait {
        scope: r.get(0)?,
        resource: r.get(1)?,
        holder: r.get(2)?,
        mode: mode_of(r.get(3)?),
        secs: r.get(4)?,
        since: r.get(5)?,
        give_up: r.get(6)?,
    })
}

fn quiet(r: &Row<'_>) -> rusqlite::Result<Quiet> {
    Ok(Quiet {
        id: r.get(0)?,
        host: r.get(1)?,
        asker: r.get(2)?,
        why: r.get(3)?,
        at: r.get(4)?,
        by_at: r.get(5)?,
        reported_at: r.get(6)?,
    })
}

fn member(r: &Row<'_>) -> rusqlite::Result<QuietMember> {
    Ok(QuietMember {
        handle: r.get(0)?,
        ready: r.get::<_, Option<i64>>(1)?.is_some_and(|v| v != 0),
        busy_until: r.get(2)?,
    })
}

fn pull(r: &Row<'_>) -> rusqlite::Result<PullSeen> {
    Ok(PullSeen {
        repo: r.get(0)?,
        number: r.get(1)?,
        branch: r.get(2)?,
        state: r.get(3)?,
        at: r.get(4)?,
    })
}

fn hook(r: &Row<'_>) -> rusqlite::Result<WebhookUse> {
    Ok(WebhookUse {
        forge: r.get(0)?,
        repo: r.get(1)?,
        used: r.get(2)?,
        ignored: r.get(3)?,
    })
}

fn bus_leases(conn: &Connection) -> rusqlite::Result<Vec<BusLease>> {
    conn.prepare(
        "SELECT scope, resource, holder, mode, since, until FROM bus_leases ORDER BY scope, resource, holder",
    )?
    .query_map(params![], lease)?
    .collect()
}

fn put_lease(conn: &Connection, l: &BusLease) -> rusqlite::Result<()> {
    let n = conn.execute(
        "INSERT INTO bus_leases (scope, resource, holder, mode, since, until) VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT (scope, resource, holder) DO UPDATE SET mode = excluded.mode, since = excluded.since, until = excluded.until",
        params![l.scope, l.resource, l.holder, l.mode.as_str(), l.since, l.until],
    )?;
    let _ = n;
    Ok(())
}

fn drop_lease(
    conn: &Connection,
    scope: &str,
    resource: &str,
    holder: &str,
) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "DELETE FROM bus_leases WHERE scope = ?1 AND resource = ?2 AND holder = ?3",
        params![scope, resource, holder],
    )?;
    Ok(n > 0)
}

fn lease_waits(conn: &Connection) -> rusqlite::Result<Vec<LeaseWait>> {
    conn.prepare(
        "SELECT scope, resource, holder, mode, secs, since, give_up FROM lease_waits ORDER BY since, holder",
    )?
    .query_map(params![], wait)?
    .collect()
}

fn put_wait(conn: &Connection, w: &LeaseWait) -> rusqlite::Result<()> {
    let n = conn.execute(
        "INSERT INTO lease_waits (scope, resource, holder, mode, secs, since, give_up) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (scope, resource, holder) DO UPDATE SET mode = excluded.mode, secs = excluded.secs, give_up = excluded.give_up",
        params![w.scope, w.resource, w.holder, w.mode.as_str(), w.secs, w.since, w.give_up],
    )?;
    let _ = n;
    Ok(())
}

fn drop_wait(conn: &Connection, scope: &str, resource: &str, holder: &str) -> rusqlite::Result<()> {
    let n = conn.execute(
        "DELETE FROM lease_waits WHERE scope = ?1 AND resource = ?2 AND holder = ?3",
        params![scope, resource, holder],
    )?;
    let _ = n;
    Ok(())
}

fn quiets(conn: &Connection, since: i64) -> rusqlite::Result<Vec<Quiet>> {
    conn.prepare(
        "SELECT id, host, asker, why, at, by_at, reported_at FROM quiets WHERE by_at > ?1 ORDER BY id",
    )?
    .query_map(params![since], quiet)?
    .collect()
}

fn add_quiet(conn: &Connection, q: &Quiet) -> rusqlite::Result<i64> {
    conn.query_row(
        "INSERT INTO quiets (host, asker, why, at, by_at) VALUES (?1, ?2, ?3, ?4, ?5) RETURNING id",
        params![q.host, q.asker, q.why, q.at, q.by_at],
        |r| r.get(0),
    )
}

fn report_quiet(conn: &Connection, id: i64, at: i64) -> rusqlite::Result<()> {
    let n = conn.execute(
        "UPDATE quiets SET reported_at = ?2 WHERE id = ?1",
        params![id, at],
    )?;
    let _ = n;
    Ok(())
}

fn quiet_members(conn: &Connection, id: i64) -> rusqlite::Result<Vec<QuietMember>> {
    conn.prepare(
        "SELECT handle, ready, busy_until FROM quiet_members WHERE quiet_id = ?1 ORDER BY handle",
    )?
    .query_map(params![id], member)?
    .collect()
}

fn put_quiet_member(conn: &Connection, id: i64, m: &QuietMember) -> rusqlite::Result<()> {
    let n = conn.execute(
        "INSERT INTO quiet_members (quiet_id, handle, ready, busy_until) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (quiet_id, handle) DO UPDATE SET ready = excluded.ready, busy_until = excluded.busy_until",
        params![id, m.handle, i64::from(m.ready), m.busy_until],
    )?;
    let _ = n;
    Ok(())
}

fn pull_seen(conn: &Connection, repo: &str, number: i64) -> rusqlite::Result<Option<PullSeen>> {
    conn.query_row(
        "SELECT repo, number, branch, state, at FROM pull_seen WHERE repo = ?1 AND number = ?2",
        params![repo, number],
        pull,
    )
    .optional()
}

fn pulls_on(conn: &Connection, repo: &str, branch: &str) -> rusqlite::Result<Vec<PullSeen>> {
    conn.prepare(
        "SELECT repo, number, branch, state, at FROM pull_seen WHERE repo = ?1 AND branch = ?2 ORDER BY number",
    )?
    .query_map(params![repo, branch], pull)?
    .collect()
}

fn put_pull_seen(conn: &Connection, p: &PullSeen) -> rusqlite::Result<()> {
    let n = conn.execute(
        "INSERT INTO pull_seen (repo, number, branch, state, at) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (repo, number) DO UPDATE SET branch = excluded.branch, state = excluded.state, at = excluded.at",
        params![p.repo, p.number, p.branch, p.state, p.at],
    )?;
    let _ = n;
    Ok(())
}

fn watchers(conn: &Connection, repo: &str, number: i64) -> rusqlite::Result<Vec<String>> {
    conn.prepare("SELECT handle FROM watches WHERE repo = ?1 AND number = ?2 ORDER BY handle")?
        .query_map(params![repo, number], |r| r.get(0))?
        .collect()
}

fn add_watch(
    conn: &Connection,
    repo: &str,
    number: i64,
    handle: &str,
    at: i64,
) -> rusqlite::Result<()> {
    let n = conn.execute(
        "INSERT INTO watches (repo, number, handle, at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT (repo, number, handle) DO NOTHING",
        params![repo, number, handle, at],
    )?;
    let _ = n;
    Ok(())
}

fn drop_watches(conn: &Connection, repo: &str, number: i64) -> rusqlite::Result<()> {
    let n = conn.execute(
        "DELETE FROM watches WHERE repo = ?1 AND number = ?2",
        params![repo, number],
    )?;
    let _ = n;
    Ok(())
}

fn mark_told(conn: &Connection, key: &str, at: i64) -> rusqlite::Result<bool> {
    let n = conn.execute(
        "INSERT INTO told_once (key, at) VALUES (?1, ?2) ON CONFLICT (key) DO NOTHING",
        params![key, at],
    )?;
    Ok(n > 0)
}

fn forget_told(conn: &Connection, key: &str) -> rusqlite::Result<()> {
    let n = conn.execute("DELETE FROM told_once WHERE key = ?1", params![key])?;
    let _ = n;
    Ok(())
}

fn purge_coord(conn: &Connection, before: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM quiets WHERE by_at < ?1", [before])?;
    conn.execute("DELETE FROM lease_waits WHERE give_up < ?1", [before])?;
    conn.execute("DELETE FROM watches WHERE at < ?1", [before])?;
    conn.execute("DELETE FROM pull_seen WHERE at < ?1", [before])?;
    conn.execute("DELETE FROM told_once WHERE at < ?1", [before])?;
    Ok(())
}

fn webhook_uses(conn: &Connection, since: i64) -> rusqlite::Result<Vec<WebhookUse>> {
    conn.prepare(
        "SELECT forge, repo, CAST(SUM(CASE WHEN outcome = 'accepted' THEN 1 ELSE 0 END) AS BIGINT), CAST(SUM(CASE WHEN outcome = 'ignored' THEN 1 ELSE 0 END) AS BIGINT) FROM webhook_log WHERE at > ?1 GROUP BY forge, repo ORDER BY forge, repo",
    )?
    .query_map(params![since], hook)?
    .collect()
}

fn repo_files(conn: &Connection) -> rusqlite::Result<Vec<RepoFileRow>> {
    conn.prepare("SELECT forge, repo, file, good, error, at FROM repo_files ORDER BY forge, repo")?
        .query_map(params![], |r| {
            Ok(RepoFileRow {
                forge: r.get(0)?,
                repo: r.get(1)?,
                file: r.get(2)?,
                good: r.get(3)?,
                error: r.get(4)?,
                at: r.get(5)?,
            })
        })?
        .collect()
}

fn put_repo_file(conn: &Connection, f: &RepoFileRow) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO repo_files (forge, repo, file, good, error, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT (forge, repo) DO UPDATE SET file = excluded.file, good = excluded.good, error = excluded.error, at = excluded.at",
        params![f.forge, f.repo, f.file, f.good, f.error, f.at],
    )?;
    Ok(())
}

fn drop_repo_file(conn: &Connection, forge: &str, repo: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM repo_files WHERE forge = ?1 AND repo = ?2",
        params![forge, repo],
    )?;
    Ok(())
}

impl<T: OnConn> CoordStore for T {
    fn repo_files(&self) -> Result<Vec<RepoFileRow>> {
        self.on(repo_files)
    }
    fn put_repo_file(&self, row: &RepoFileRow) -> Result<()> {
        self.on(|c| put_repo_file(c, row))
    }
    fn drop_repo_file(&self, forge: &str, repo: &str) -> Result<()> {
        self.on(|c| drop_repo_file(c, forge, repo))
    }
    fn bus_leases(&self) -> Result<Vec<BusLease>> {
        self.on(bus_leases)
    }
    fn put_lease(&self, l: &BusLease) -> Result<()> {
        self.on(|c| put_lease(c, l))
    }
    fn drop_lease(&self, scope: &str, resource: &str, holder: &str) -> Result<bool> {
        self.on(|c| drop_lease(c, scope, resource, holder))
    }
    fn lease_waits(&self) -> Result<Vec<LeaseWait>> {
        self.on(lease_waits)
    }
    fn put_wait(&self, w: &LeaseWait) -> Result<()> {
        self.on(|c| put_wait(c, w))
    }
    fn drop_wait(&self, scope: &str, resource: &str, holder: &str) -> Result<()> {
        self.on(|c| drop_wait(c, scope, resource, holder))
    }
    fn quiets(&self, since: i64) -> Result<Vec<Quiet>> {
        self.on(|c| quiets(c, since))
    }
    fn add_quiet(&self, q: &Quiet) -> Result<i64> {
        self.on(|c| add_quiet(c, q))
    }
    fn report_quiet(&self, id: i64, at: i64) -> Result<()> {
        self.on(|c| report_quiet(c, id, at))
    }
    fn quiet_members(&self, id: i64) -> Result<Vec<QuietMember>> {
        self.on(|c| quiet_members(c, id))
    }
    fn put_quiet_member(&self, id: i64, m: &QuietMember) -> Result<()> {
        self.on(|c| put_quiet_member(c, id, m))
    }
    fn pull_seen(&self, repo: &str, number: i64) -> Result<Option<PullSeen>> {
        self.on(|c| pull_seen(c, repo, number))
    }
    fn pulls_on(&self, repo: &str, branch: &str) -> Result<Vec<PullSeen>> {
        self.on(|c| pulls_on(c, repo, branch))
    }
    fn put_pull_seen(&self, p: &PullSeen) -> Result<()> {
        self.on(|c| put_pull_seen(c, p))
    }
    fn watchers(&self, repo: &str, number: i64) -> Result<Vec<String>> {
        self.on(|c| watchers(c, repo, number))
    }
    fn add_watch(&self, repo: &str, number: i64, handle: &str, at: i64) -> Result<()> {
        self.on(|c| add_watch(c, repo, number, handle, at))
    }
    fn drop_watches(&self, repo: &str, number: i64) -> Result<()> {
        self.on(|c| drop_watches(c, repo, number))
    }
    fn mark_told(&self, key: &str, at: i64) -> Result<bool> {
        self.on(|c| mark_told(c, key, at))
    }
    fn forget_told(&self, key: &str) -> Result<()> {
        self.on(|c| forget_told(c, key))
    }
    fn purge_coord(&self, before: i64) -> Result<()> {
        self.in_tx(|c| purge_coord(c, before))
    }
    fn webhook_uses(&self, since: i64) -> Result<Vec<WebhookUse>> {
        self.on(|c| webhook_uses(c, since))
    }
}
