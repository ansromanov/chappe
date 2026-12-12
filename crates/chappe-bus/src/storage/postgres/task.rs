//! The SQL of the task area on PostgreSQL: the cache of the facts that signed webhooks
//! carried. [`on_both!`] exposes it as [`TaskStore`] for `Postgres` and `PostgresTx`.

use postgres::{Client, Row};

use super::{OnClient, on_both};
use crate::storage::task::{join_names, join_numbers, split_names, split_numbers};
use crate::storage::{StoredTask, TaskStore};
use crate::store::Result;
use crate::tasks::facts::{ForgeState, TaskFact, TaskKind};

fn record_task(c: &mut Client, f: &TaskFact, at: i64) -> Result<()> {
    c.execute(
        "INSERT INTO tasks (forge, repo, number, kind, title, state, assignees, labels, closes,
                            first_seen, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $10)
         ON CONFLICT (forge, repo, number, kind) DO UPDATE SET
             title = excluded.title, state = excluded.state, assignees = excluded.assignees,
             labels = excluded.labels, closes = excluded.closes, updated_at = excluded.updated_at",
        &[
            &f.forge,
            &f.repo,
            &f.number,
            &f.kind.as_str(),
            &f.title,
            &f.state.as_str(),
            &join_names(&f.assignees),
            &join_names(&f.labels),
            &join_numbers(&f.closes),
            &at,
        ],
    )?;
    Ok(())
}

fn forget_task(c: &mut Client, forge: &str, repo: &str, number: i64, kind: TaskKind) -> Result<()> {
    c.execute(
        "DELETE FROM tasks WHERE forge = $1 AND repo = $2 AND number = $3 AND kind = $4",
        &[&forge, &repo, &number, &kind.as_str()],
    )?;
    Ok(())
}

fn forget_closed_tasks(c: &mut Client, before: i64) -> Result<()> {
    c.execute(
        "DELETE FROM tasks WHERE state <> 'open' AND updated_at < $1",
        &[&before],
    )?;
    Ok(())
}

fn task(r: &Row) -> Result<StoredTask> {
    let (assignees, labels, closes): (String, String, String) =
        (r.try_get(6)?, r.try_get(7)?, r.try_get(8)?);
    Ok(StoredTask {
        fact: TaskFact {
            forge: r.try_get(0)?,
            repo: r.try_get(1)?,
            number: r.try_get(2)?,
            // The table's CHECKs allow only the known names.
            kind: TaskKind::parse(r.try_get(3)?).unwrap_or(TaskKind::Issue),
            title: r.try_get(4)?,
            state: ForgeState::parse(r.try_get(5)?).unwrap_or(ForgeState::Open),
            assignees: split_names(&assignees),
            labels: split_names(&labels),
            closes: split_numbers(&closes),
        },
        first_seen: r.try_get(9)?,
        updated_at: r.try_get(10)?,
    })
}

fn tasks(c: &mut Client) -> Result<Vec<StoredTask>> {
    c.query(
        "SELECT forge, repo, number, kind, title, state, assignees, labels, closes,
                first_seen, updated_at
         FROM tasks ORDER BY forge COLLATE \"C\", repo COLLATE \"C\", number, kind COLLATE \"C\"",
        &[],
    )?
    .iter()
    .map(task)
    .collect()
}

on_both! {
    impl TaskStore {
        fn record_task(&self, fact: &TaskFact, at: i64) -> Result<()> {
            let fact = fact.clone();
            self.on(move |c| record_task(c, &fact, at))
        }
        fn forget_task(&self, forge: &str, repo: &str, number: i64, kind: TaskKind) -> Result<()> {
            let (forge, repo) = (forge.to_owned(), repo.to_owned());
            self.on(move |c| forget_task(c, &forge, &repo, number, kind))
        }
        fn forget_closed_tasks(&self, before: i64) -> Result<()> {
            self.on(move |c| forget_closed_tasks(c, before))
        }
        fn tasks(&self) -> Result<Vec<StoredTask>> {
            self.on(tasks)
        }
    }
}
