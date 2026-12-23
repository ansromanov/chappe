//! The SQL of the coordination area (#307) on PostgreSQL.
use postgres::{Client, Row};

use super::{OnClient, on_both};
use crate::storage::coord::{
    BusLease, CoordStore, LeaseWait, Mode, PullSeen, Quiet, QuietMember, RepoFileRow, WebhookUse,
};
use crate::store::Result;

/// The column is checked by the schema.
fn mode_of(text: String) -> Mode {
    Mode::parse(&text).unwrap_or(Mode::Exclusive)
}

fn lease(r: &Row) -> Result<BusLease> {
    Ok(BusLease {
        scope: r.try_get(0)?,
        resource: r.try_get(1)?,
        holder: r.try_get(2)?,
        mode: mode_of(r.try_get(3)?),
        since: r.try_get(4)?,
        until: r.try_get(5)?,
    })
}

fn wait(r: &Row) -> Result<LeaseWait> {
    Ok(LeaseWait {
        scope: r.try_get(0)?,
        resource: r.try_get(1)?,
        holder: r.try_get(2)?,
        mode: mode_of(r.try_get(3)?),
        secs: r.try_get(4)?,
        since: r.try_get(5)?,
        give_up: r.try_get(6)?,
    })
}

fn quiet(r: &Row) -> Result<Quiet> {
    Ok(Quiet {
        id: r.try_get(0)?,
        host: r.try_get(1)?,
        asker: r.try_get(2)?,
        why: r.try_get(3)?,
        at: r.try_get(4)?,
        by_at: r.try_get(5)?,
        reported_at: r.try_get(6)?,
    })
}

fn member(r: &Row) -> Result<QuietMember> {
    Ok(QuietMember {
        handle: r.try_get(0)?,
        ready: r.try_get::<_, Option<i64>>(1)?.is_some_and(|v| v != 0),
        busy_until: r.try_get(2)?,
    })
}

fn pull(r: &Row) -> Result<PullSeen> {
    Ok(PullSeen {
        repo: r.try_get(0)?,
        number: r.try_get(1)?,
        branch: r.try_get(2)?,
        state: r.try_get(3)?,
        at: r.try_get(4)?,
    })
}

fn hook(r: &Row) -> Result<WebhookUse> {
    Ok(WebhookUse {
        forge: r.try_get(0)?,
        repo: r.try_get(1)?,
        used: r.try_get(2)?,
        ignored: r.try_get(3)?,
    })
}

fn bus_leases(c: &mut Client) -> Result<Vec<BusLease>> {
    c.query(
        "SELECT scope, resource, holder, mode, since, until FROM bus_leases ORDER BY scope, resource, holder",
        &[],
    )?
    .into_iter()
    .map(|r| lease(&r))
    .collect()
}

fn put_lease(c: &mut Client, l: &BusLease) -> Result<()> {
    let n = c.execute(
        "INSERT INTO bus_leases (scope, resource, holder, mode, since, until) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (scope, resource, holder) DO UPDATE SET mode = excluded.mode, since = excluded.since, until = excluded.until",
        &[&l.scope, &l.resource, &l.holder, &l.mode.as_str(), &l.since, &l.until],
    )?;
    let _ = n;
    Ok(())
}

fn drop_lease(c: &mut Client, scope: &str, resource: &str, holder: &str) -> Result<bool> {
    let n = c.execute(
        "DELETE FROM bus_leases WHERE scope = $1 AND resource = $2 AND holder = $3",
        &[&scope, &resource, &holder],
    )?;
    Ok(n > 0)
}

fn lease_waits(c: &mut Client) -> Result<Vec<LeaseWait>> {
    c.query(
        "SELECT scope, resource, holder, mode, secs, since, give_up FROM lease_waits ORDER BY since, holder",
        &[],
    )?
    .into_iter()
    .map(|r| wait(&r))
    .collect()
}

fn put_wait(c: &mut Client, w: &LeaseWait) -> Result<()> {
    let n = c.execute(
        "INSERT INTO lease_waits (scope, resource, holder, mode, secs, since, give_up) VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT (scope, resource, holder) DO UPDATE SET mode = excluded.mode, secs = excluded.secs, give_up = excluded.give_up",
        &[&w.scope, &w.resource, &w.holder, &w.mode.as_str(), &w.secs, &w.since, &w.give_up],
    )?;
    let _ = n;
    Ok(())
}

fn drop_wait(c: &mut Client, scope: &str, resource: &str, holder: &str) -> Result<()> {
    let n = c.execute(
        "DELETE FROM lease_waits WHERE scope = $1 AND resource = $2 AND holder = $3",
        &[&scope, &resource, &holder],
    )?;
    let _ = n;
    Ok(())
}

fn quiets(c: &mut Client, since: i64) -> Result<Vec<Quiet>> {
    c.query(
        "SELECT id, host, asker, why, at, by_at, reported_at FROM quiets WHERE by_at > $1 ORDER BY id",
        &[&since],
    )?
    .into_iter()
    .map(|r| quiet(&r))
    .collect()
}

fn add_quiet(c: &mut Client, q: &Quiet) -> Result<i64> {
    Ok(c.query_one(
        "INSERT INTO quiets (host, asker, why, at, by_at) VALUES ($1, $2, $3, $4, $5) RETURNING id",
        &[&q.host, &q.asker, &q.why, &q.at, &q.by_at],
    )?
    .try_get(0)?)
}

fn report_quiet(c: &mut Client, id: i64, at: i64) -> Result<()> {
    let n = c.execute(
        "UPDATE quiets SET reported_at = $2 WHERE id = $1",
        &[&id, &at],
    )?;
    let _ = n;
    Ok(())
}

fn quiet_members(c: &mut Client, id: i64) -> Result<Vec<QuietMember>> {
    c.query(
        "SELECT handle, ready, busy_until FROM quiet_members WHERE quiet_id = $1 ORDER BY handle",
        &[&id],
    )?
    .into_iter()
    .map(|r| member(&r))
    .collect()
}

fn put_quiet_member(c: &mut Client, id: i64, m: &QuietMember) -> Result<()> {
    let n = c.execute(
        "INSERT INTO quiet_members (quiet_id, handle, ready, busy_until) VALUES ($1, $2, $3, $4) ON CONFLICT (quiet_id, handle) DO UPDATE SET ready = excluded.ready, busy_until = excluded.busy_until",
        &[&id, &m.handle, &i64::from(m.ready), &m.busy_until],
    )?;
    let _ = n;
    Ok(())
}

fn pull_seen(c: &mut Client, repo: &str, number: i64) -> Result<Option<PullSeen>> {
    c.query_opt(
        "SELECT repo, number, branch, state, at FROM pull_seen WHERE repo = $1 AND number = $2",
        &[&repo, &number],
    )?
    .map(|r| pull(&r))
    .transpose()
}

fn pulls_on(c: &mut Client, repo: &str, branch: &str) -> Result<Vec<PullSeen>> {
    c.query(
        "SELECT repo, number, branch, state, at FROM pull_seen WHERE repo = $1 AND branch = $2 ORDER BY number",
        &[&repo, &branch],
    )?
    .into_iter()
    .map(|r| pull(&r))
    .collect()
}

fn put_pull_seen(c: &mut Client, p: &PullSeen) -> Result<()> {
    let n = c.execute(
        "INSERT INTO pull_seen (repo, number, branch, state, at) VALUES ($1, $2, $3, $4, $5) ON CONFLICT (repo, number) DO UPDATE SET branch = excluded.branch, state = excluded.state, at = excluded.at",
        &[&p.repo, &p.number, &p.branch, &p.state, &p.at],
    )?;
    let _ = n;
    Ok(())
}

fn watchers(c: &mut Client, repo: &str, number: i64) -> Result<Vec<String>> {
    c.query(
        "SELECT handle FROM watches WHERE repo = $1 AND number = $2 ORDER BY handle",
        &[&repo, &number],
    )?
    .into_iter()
    .map(|r| r.try_get(0).map_err(Into::into))
    .collect()
}

fn add_watch(c: &mut Client, repo: &str, number: i64, handle: &str, at: i64) -> Result<()> {
    let n = c.execute(
        "INSERT INTO watches (repo, number, handle, at) VALUES ($1, $2, $3, $4) ON CONFLICT (repo, number, handle) DO NOTHING",
        &[&repo, &number, &handle, &at],
    )?;
    let _ = n;
    Ok(())
}

fn drop_watches(c: &mut Client, repo: &str, number: i64) -> Result<()> {
    let n = c.execute(
        "DELETE FROM watches WHERE repo = $1 AND number = $2",
        &[&repo, &number],
    )?;
    let _ = n;
    Ok(())
}

fn mark_told(c: &mut Client, key: &str, at: i64) -> Result<bool> {
    let n = c.execute(
        "INSERT INTO told_once (key, at) VALUES ($1, $2) ON CONFLICT (key) DO NOTHING",
        &[&key, &at],
    )?;
    Ok(n > 0)
}

fn forget_told(c: &mut Client, key: &str) -> Result<()> {
    let n = c.execute("DELETE FROM told_once WHERE key = $1", &[&key])?;
    let _ = n;
    Ok(())
}

fn purge_coord(c: &mut Client, before: i64) -> Result<()> {
    c.execute("DELETE FROM quiets WHERE by_at < $1", &[&before])?;
    c.execute("DELETE FROM lease_waits WHERE give_up < $1", &[&before])?;
    c.execute("DELETE FROM watches WHERE at < $1", &[&before])?;
    c.execute("DELETE FROM pull_seen WHERE at < $1", &[&before])?;
    c.execute("DELETE FROM told_once WHERE at < $1", &[&before])?;
    Ok(())
}

fn repo_files(c: &mut Client) -> Result<Vec<RepoFileRow>> {
    Ok(c.query(
        "SELECT forge, repo, file, good, error, at FROM repo_files ORDER BY forge, repo",
        &[],
    )?
    .iter()
    .map(|r| RepoFileRow {
        forge: r.get(0),
        repo: r.get(1),
        file: r.get(2),
        good: r.get(3),
        error: r.get(4),
        at: r.get(5),
    })
    .collect())
}

fn put_repo_file(c: &mut Client, f: &RepoFileRow) -> Result<()> {
    c.execute(
        "INSERT INTO repo_files (forge, repo, file, good, error, at) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (forge, repo) DO UPDATE SET file = excluded.file, good = excluded.good, error = excluded.error, at = excluded.at",
        &[&f.forge, &f.repo, &f.file, &f.good, &f.error, &f.at],
    )?;
    Ok(())
}

fn drop_repo_file(c: &mut Client, forge: &str, repo: &str) -> Result<()> {
    c.execute(
        "DELETE FROM repo_files WHERE forge = $1 AND repo = $2",
        &[&forge, &repo],
    )?;
    Ok(())
}

fn webhook_uses(c: &mut Client, since: i64) -> Result<Vec<WebhookUse>> {
    c.query(
        "SELECT forge, repo, CAST(SUM(CASE WHEN outcome = 'accepted' THEN 1 ELSE 0 END) AS BIGINT), CAST(SUM(CASE WHEN outcome = 'ignored' THEN 1 ELSE 0 END) AS BIGINT) FROM webhook_log WHERE at > $1 GROUP BY forge, repo ORDER BY forge, repo",
        &[&since],
    )?
    .into_iter()
    .map(|r| hook(&r))
    .collect()
}

on_both! {
    impl CoordStore {
        fn bus_leases(&self) -> Result<Vec<BusLease>> {
            self.on(bus_leases)
        }
        fn put_lease(&self, l: &BusLease) -> Result<()> {
            let l = l.clone();
            self.on(move |c| put_lease(c, &l))
        }
        fn drop_lease(&self, scope: &str, resource: &str, holder: &str) -> Result<bool> {
            let scope = scope.to_owned();
            let resource = resource.to_owned();
            let holder = holder.to_owned();
            self.on(move |c| drop_lease(c, &scope, &resource, &holder))
        }
        fn lease_waits(&self) -> Result<Vec<LeaseWait>> {
            self.on(lease_waits)
        }
        fn put_wait(&self, w: &LeaseWait) -> Result<()> {
            let w = w.clone();
            self.on(move |c| put_wait(c, &w))
        }
        fn drop_wait(&self, scope: &str, resource: &str, holder: &str) -> Result<()> {
            let scope = scope.to_owned();
            let resource = resource.to_owned();
            let holder = holder.to_owned();
            self.on(move |c| drop_wait(c, &scope, &resource, &holder))
        }
        fn quiets(&self, since: i64) -> Result<Vec<Quiet>> {
            self.on(move |c| quiets(c, since))
        }
        fn add_quiet(&self, q: &Quiet) -> Result<i64> {
            let q = q.clone();
            self.on(move |c| add_quiet(c, &q))
        }
        fn report_quiet(&self, id: i64, at: i64) -> Result<()> {
            self.on(move |c| report_quiet(c, id, at))
        }
        fn quiet_members(&self, id: i64) -> Result<Vec<QuietMember>> {
            self.on(move |c| quiet_members(c, id))
        }
        fn put_quiet_member(&self, id: i64, m: &QuietMember) -> Result<()> {
            let m = m.clone();
            self.on(move |c| put_quiet_member(c, id, &m))
        }
        fn pull_seen(&self, repo: &str, number: i64) -> Result<Option<PullSeen>> {
            let repo = repo.to_owned();
            self.on(move |c| pull_seen(c, &repo, number))
        }
        fn pulls_on(&self, repo: &str, branch: &str) -> Result<Vec<PullSeen>> {
            let repo = repo.to_owned();
            let branch = branch.to_owned();
            self.on(move |c| pulls_on(c, &repo, &branch))
        }
        fn put_pull_seen(&self, p: &PullSeen) -> Result<()> {
            let p = p.clone();
            self.on(move |c| put_pull_seen(c, &p))
        }
        fn watchers(&self, repo: &str, number: i64) -> Result<Vec<String>> {
            let repo = repo.to_owned();
            self.on(move |c| watchers(c, &repo, number))
        }
        fn add_watch(&self, repo: &str, number: i64, handle: &str, at: i64) -> Result<()> {
            let repo = repo.to_owned();
            let handle = handle.to_owned();
            self.on(move |c| add_watch(c, &repo, number, &handle, at))
        }
        fn drop_watches(&self, repo: &str, number: i64) -> Result<()> {
            let repo = repo.to_owned();
            self.on(move |c| drop_watches(c, &repo, number))
        }
        fn mark_told(&self, key: &str, at: i64) -> Result<bool> {
            let key = key.to_owned();
            self.on(move |c| mark_told(c, &key, at))
        }
        fn forget_told(&self, key: &str) -> Result<()> {
            let key = key.to_owned();
            self.on(move |c| forget_told(c, &key))
        }
        fn purge_coord(&self, before: i64) -> Result<()> {
            self.in_tx(move |c| purge_coord(c, before))
        }
        fn webhook_uses(&self, since: i64) -> Result<Vec<WebhookUse>> {
            self.on(move |c| webhook_uses(c, since))
        }
        fn repo_files(&self) -> Result<Vec<RepoFileRow>> {
            self.on(repo_files)
        }
        fn put_repo_file(&self, row: &RepoFileRow) -> Result<()> {
            let row = row.clone();
            self.on(move |c| put_repo_file(c, &row))
        }
        fn drop_repo_file(&self, forge: &str, repo: &str) -> Result<()> {
            let (forge, repo) = (forge.to_owned(), repo.to_owned());
            self.on(move |c| drop_repo_file(c, &forge, &repo))
        }
    }
}
