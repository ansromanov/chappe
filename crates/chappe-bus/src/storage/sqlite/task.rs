//! The SQL of the task area on SQLite: the cache of the facts that signed webhooks carried.
//! One blanket impl over [`OnConn`] exposes it as [`TaskStore`] for both `Sqlite` and
//! `SqliteTx`.

use rusqlite::{Connection, Row, params};

use super::OnConn;
use crate::storage::task::{join_names, join_numbers, split_names, split_numbers};
use crate::storage::{StoredTask, TaskStore};
use crate::store::Result;
use crate::tasks::facts::{ForgeState, TaskFact, TaskKind};

fn record_task(conn: &Connection, f: &TaskFact, at: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO tasks (forge, repo, number, kind, title, state, assignees, labels, closes,
                            first_seen, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
         ON CONFLICT (forge, repo, number, kind) DO UPDATE SET
             title = excluded.title, state = excluded.state, assignees = excluded.assignees,
             labels = excluded.labels, closes = excluded.closes, updated_at = excluded.updated_at",
        params![
            f.forge,
            f.repo,
            f.number,
            f.kind.as_str(),
            f.title,
            f.state.as_str(),
            join_names(&f.assignees),
            join_names(&f.labels),
            join_numbers(&f.closes),
            at
        ],
    )?;
    Ok(())
}

fn forget_task(
    conn: &Connection,
    forge: &str,
    repo: &str,
    number: i64,
    kind: TaskKind,
) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM tasks WHERE forge = ?1 AND repo = ?2 AND number = ?3 AND kind = ?4",
        params![forge, repo, number, kind.as_str()],
    )?;
    Ok(())
}

fn forget_closed_tasks(conn: &Connection, before: i64) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM tasks WHERE state <> 'open' AND updated_at < ?1",
        [before],
    )?;
    Ok(())
}

fn task(r: &Row<'_>) -> rusqlite::Result<StoredTask> {
    let kind: String = r.get(3)?;
    let state: String = r.get(5)?;
    let (assignees, labels, closes): (String, String, String) = (r.get(6)?, r.get(7)?, r.get(8)?);
    Ok(StoredTask {
        fact: TaskFact {
            forge: r.get(0)?,
            repo: r.get(1)?,
            number: r.get(2)?,
            // The table's CHECKs allow only the known names.
            kind: TaskKind::parse(&kind).unwrap_or(TaskKind::Issue),
            title: r.get(4)?,
            state: ForgeState::parse(&state).unwrap_or(ForgeState::Open),
            assignees: split_names(&assignees),
            labels: split_names(&labels),
            closes: split_numbers(&closes),
        },
        first_seen: r.get(9)?,
        updated_at: r.get(10)?,
    })
}

fn tasks(conn: &Connection) -> rusqlite::Result<Vec<StoredTask>> {
    let mut stmt = conn.prepare(
        "SELECT forge, repo, number, kind, title, state, assignees, labels, closes,
                first_seen, updated_at
         FROM tasks ORDER BY forge, repo, number, kind",
    )?;
    stmt.query_map([], task)?.collect()
}

impl<T: OnConn> TaskStore for T {
    fn record_task(&self, fact: &TaskFact, at: i64) -> Result<()> {
        self.on(|c| record_task(c, fact, at))
    }
    fn forget_task(&self, forge: &str, repo: &str, number: i64, kind: TaskKind) -> Result<()> {
        self.on(|c| forget_task(c, forge, repo, number, kind))
    }
    fn forget_closed_tasks(&self, before: i64) -> Result<()> {
        self.on(|c| forget_closed_tasks(c, before))
    }
    fn tasks(&self) -> Result<Vec<StoredTask>> {
        self.on(tasks)
    }
}
