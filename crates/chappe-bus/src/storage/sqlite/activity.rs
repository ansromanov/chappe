//! The SQL of the activity area. One blanket impl over [`OnConn`] exposes it as
//! [`ActivityStore`] for both `Sqlite` and `SqliteTx`.

use rusqlite::{Connection, OptionalExtension, params};

use super::OnConn;
use crate::activity::Activity;
use crate::storage::{ActivityStore, CollisionKey, ReportedEdits, ToldCollision};
use crate::store::Result;

fn set_activity(conn: &Connection, handle: &str, record: &Activity) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET activity_tool = ?2, activity_command = ?3, activity_files = ?4,
                             activity_at = ?5, activity_repo = ?6, activity_root = ?7 WHERE handle = ?1",
        params![
            handle,
            record.tool,
            record.command,
            record.files.join("\n"),
            record.at,
            record.repo,
            record.root
        ],
    )?;
    Ok(())
}

fn reported_edits(
    conn: &Connection,
    project: &str,
    live_since: i64,
    active_since: i64,
) -> rusqlite::Result<Vec<ReportedEdits>> {
    let mut stmt = conn.prepare(
        "SELECT handle, activity_root, activity_repo, activity_files, branch FROM sessions
         WHERE project = ?1 AND left_at IS NULL AND steward = 0 AND last_seen > ?2
           AND activity_repo IS NOT NULL AND activity_at > ?3
         ORDER BY handle",
    )?;
    stmt.query_map(params![project, live_since, active_since], |r| {
        let files: Option<String> = r.get(3)?;
        Ok(ReportedEdits {
            handle: r.get(0)?,
            root: r.get(1)?,
            repo: r.get(2)?,
            files: files
                .unwrap_or_default()
                .split('\n')
                .filter(|f| !f.is_empty())
                .map(str::to_string)
                .collect(),
            branch: r.get(4)?,
        })
    })?
    .collect()
}

fn collision_told(conn: &Connection, k: &CollisionKey<'_>) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT at FROM collisions WHERE repo = ?1 AND path = ?2 AND a = ?3 AND b = ?4",
        params![k.repo, k.path, k.a, k.b],
        |r| r.get(0),
    )
    .optional()
}

fn record_collision(conn: &Connection, k: &CollisionKey<'_>, at: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO collisions (repo, path, a, b, at) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (repo, path, a, b) DO UPDATE SET at = ?5",
        params![k.repo, k.path, k.a, k.b, at],
    )?;
    Ok(())
}

fn collisions_of(
    conn: &Connection,
    handle: &str,
    since: i64,
) -> rusqlite::Result<Vec<ToldCollision>> {
    let mut stmt = conn.prepare(
        "SELECT repo, path, a, b, at FROM collisions WHERE (a = ?1 OR b = ?1) AND at >= ?2
         ORDER BY at, repo, path",
    )?;
    stmt.query_map(params![handle, since], |r| {
        Ok(ToldCollision {
            repo: r.get(0)?,
            path: r.get(1)?,
            a: r.get(2)?,
            b: r.get(3)?,
            at: r.get(4)?,
        })
    })?
    .collect()
}

fn forget_collisions(conn: &Connection, before: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM collisions WHERE at < ?1", [before])?;
    Ok(())
}

fn introduction_told(
    conn: &Connection,
    a: &str,
    b: &str,
    head: &str,
) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT at FROM introductions WHERE a = ?1 AND b = ?2 AND head = ?3",
        params![a, b, head],
        |r| r.get(0),
    )
    .optional()
}

fn record_introduction(
    conn: &Connection,
    a: &str,
    b: &str,
    head: &str,
    at: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO introductions (a, b, head, at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (a, b, head) DO UPDATE SET at = ?4",
        params![a, b, head, at],
    )?;
    Ok(())
}

fn forget_introductions(conn: &Connection, before: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM introductions WHERE at < ?1", [before])?;
    Ok(())
}

impl<T: OnConn> ActivityStore for T {
    fn set_activity(&self, handle: &str, record: &Activity) -> Result<()> {
        self.on(|c| set_activity(c, handle, record))
    }
    fn reported_edits(
        &self,
        project: &str,
        live_since: i64,
        active_since: i64,
    ) -> Result<Vec<ReportedEdits>> {
        self.on(|c| reported_edits(c, project, live_since, active_since))
    }
    fn collision_told(&self, key: &CollisionKey<'_>) -> Result<Option<i64>> {
        self.on(|c| collision_told(c, key))
    }
    fn record_collision(&self, key: &CollisionKey<'_>, at: i64) -> Result<()> {
        self.on(|c| record_collision(c, key, at))
    }
    fn collisions_of(&self, handle: &str, since: i64) -> Result<Vec<ToldCollision>> {
        self.on(|c| collisions_of(c, handle, since))
    }
    fn forget_collisions(&self, before: i64) -> Result<()> {
        self.on(|c| forget_collisions(c, before))
    }
    fn introduction_told(&self, a: &str, b: &str, head: &str) -> Result<Option<i64>> {
        self.on(|c| introduction_told(c, a, b, head))
    }
    fn record_introduction(&self, a: &str, b: &str, head: &str, at: i64) -> Result<()> {
        self.on(|c| record_introduction(c, a, b, head, at))
    }
    fn forget_introductions(&self, before: i64) -> Result<()> {
        self.on(|c| forget_introductions(c, before))
    }
}
