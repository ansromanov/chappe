//! The SQL of the activity area on PostgreSQL: the activity columns of sessions and the
//! collisions told. [`on_both!`] exposes it as [`ActivityStore`] for `Postgres` and
//! `PostgresTx`.

use postgres::Client;

use super::{OnClient, on_both};
use crate::activity::Activity;
use crate::storage::{ActivityStore, CollisionKey, ReportedEdits, ToldCollision};
use crate::store::Result;

fn set_activity(c: &mut Client, handle: &str, record: &Activity) -> Result<()> {
    c.execute(
        "UPDATE sessions SET activity_tool = $2, activity_command = $3, activity_files = $4,
                             activity_at = $5, activity_repo = $6, activity_root = $7
         WHERE handle = $1",
        &[
            &handle,
            &record.tool,
            &record.command,
            &record.files.join("\n"),
            &record.at,
            &record.repo,
            &record.root,
        ],
    )?;
    Ok(())
}

fn reported_edits(
    c: &mut Client,
    project: &str,
    live_since: i64,
    active_since: i64,
) -> Result<Vec<ReportedEdits>> {
    c.query(
        "SELECT handle, activity_root, activity_repo, activity_files, branch FROM sessions
         WHERE project = $1 AND left_at IS NULL AND steward = 0 AND last_seen > $2
           AND activity_repo IS NOT NULL AND activity_at > $3
         ORDER BY handle COLLATE \"C\"",
        &[&project, &live_since, &active_since],
    )?
    .iter()
    .map(|r| {
        let files: Option<String> = r.try_get(3)?;
        Ok(ReportedEdits {
            handle: r.try_get(0)?,
            root: r.try_get(1)?,
            repo: r.try_get(2)?,
            files: files
                .unwrap_or_default()
                .split('\n')
                .filter(|f| !f.is_empty())
                .map(str::to_string)
                .collect(),
            branch: r.try_get(4)?,
        })
    })
    .collect()
}

/// The owned form of a [`CollisionKey`], to take to the connection thread.
struct OwnedKey {
    repo: String,
    path: String,
    a: String,
    b: String,
}

impl From<&CollisionKey<'_>> for OwnedKey {
    fn from(k: &CollisionKey<'_>) -> Self {
        OwnedKey {
            repo: k.repo.to_owned(),
            path: k.path.to_owned(),
            a: k.a.to_owned(),
            b: k.b.to_owned(),
        }
    }
}

fn collision_told(c: &mut Client, k: &OwnedKey) -> Result<Option<i64>> {
    c.query_opt(
        "SELECT at FROM collisions WHERE repo = $1 AND path = $2 AND a = $3 AND b = $4",
        &[&k.repo, &k.path, &k.a, &k.b],
    )?
    .map(|r| r.try_get(0))
    .transpose()
    .map_err(Into::into)
}

fn record_collision(c: &mut Client, k: &OwnedKey, at: i64) -> Result<()> {
    c.execute(
        "INSERT INTO collisions (repo, path, a, b, at) VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (repo, path, a, b) DO UPDATE SET at = excluded.at",
        &[&k.repo, &k.path, &k.a, &k.b, &at],
    )?;
    Ok(())
}

fn collisions_of(c: &mut Client, handle: &str, since: i64) -> Result<Vec<ToldCollision>> {
    c.query(
        "SELECT repo, path, a, b, at FROM collisions WHERE (a = $1 OR b = $1) AND at >= $2
         ORDER BY at, repo COLLATE \"C\", path COLLATE \"C\"",
        &[&handle, &since],
    )?
    .iter()
    .map(|r| {
        Ok(ToldCollision {
            repo: r.try_get(0)?,
            path: r.try_get(1)?,
            a: r.try_get(2)?,
            b: r.try_get(3)?,
            at: r.try_get(4)?,
        })
    })
    .collect()
}

fn forget_collisions(c: &mut Client, before: i64) -> Result<()> {
    c.execute("DELETE FROM collisions WHERE at < $1", &[&before])?;
    Ok(())
}

fn introduction_told(c: &mut Client, a: &str, b: &str, head: &str) -> Result<Option<i64>> {
    c.query_opt(
        "SELECT at FROM introductions WHERE a = $1 AND b = $2 AND head = $3",
        &[&a, &b, &head],
    )?
    .map(|r| r.try_get(0))
    .transpose()
    .map_err(Into::into)
}

fn record_introduction(c: &mut Client, a: &str, b: &str, head: &str, at: i64) -> Result<()> {
    c.execute(
        "INSERT INTO introductions (a, b, head, at) VALUES ($1, $2, $3, $4)
         ON CONFLICT (a, b, head) DO UPDATE SET at = excluded.at",
        &[&a, &b, &head, &at],
    )?;
    Ok(())
}

fn forget_introductions(c: &mut Client, before: i64) -> Result<()> {
    c.execute("DELETE FROM introductions WHERE at < $1", &[&before])?;
    Ok(())
}

on_both! {
    impl ActivityStore {
        fn set_activity(&self, handle: &str, record: &Activity) -> Result<()> {
            let (handle, record) = (handle.to_owned(), record.clone());
            self.on(move |c| set_activity(c, &handle, &record))
        }
        fn reported_edits(
            &self,
            project: &str,
            live_since: i64,
            active_since: i64,
        ) -> Result<Vec<ReportedEdits>> {
            let project = project.to_owned();
            self.on(move |c| reported_edits(c, &project, live_since, active_since))
        }
        fn collision_told(&self, key: &CollisionKey<'_>) -> Result<Option<i64>> {
            let key = OwnedKey::from(key);
            self.on(move |c| collision_told(c, &key))
        }
        fn record_collision(&self, key: &CollisionKey<'_>, at: i64) -> Result<()> {
            let key = OwnedKey::from(key);
            self.on(move |c| record_collision(c, &key, at))
        }
        fn collisions_of(&self, handle: &str, since: i64) -> Result<Vec<ToldCollision>> {
            let handle = handle.to_owned();
            self.on(move |c| collisions_of(c, &handle, since))
        }
        fn forget_collisions(&self, before: i64) -> Result<()> {
            self.on(move |c| forget_collisions(c, before))
        }
        fn introduction_told(&self, a: &str, b: &str, head: &str) -> Result<Option<i64>> {
            let (a, b, head) = (a.to_owned(), b.to_owned(), head.to_owned());
            self.on(move |c| introduction_told(c, &a, &b, &head))
        }
        fn record_introduction(&self, a: &str, b: &str, head: &str, at: i64) -> Result<()> {
            let (a, b, head) = (a.to_owned(), b.to_owned(), head.to_owned());
            self.on(move |c| record_introduction(c, &a, &b, &head, at))
        }
        fn forget_introductions(&self, before: i64) -> Result<()> {
            self.on(move |c| forget_introductions(c, before))
        }
    }
}
