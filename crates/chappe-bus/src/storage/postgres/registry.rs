//! The SQL of the registry area on PostgreSQL: sessions and tokens. Each function runs on
//! the connection, in a transaction of its own or the open one of `atomic`; [`on_both!`]
//! exposes them as [`RegistryStore`] for `Postgres` and `PostgresTx`.
//!
//! Booleans are stored as 0/1 integers (ADR 0004, decision 11), so a flag is compared with
//! `= 0` / `= 1` and written as an `i64`; a boolean parameter only ever meets other booleans.

use postgres::{Client, Row};

use super::{OnClient, on_both};
use crate::registry::{Filter, NewSession, Session, ephemeral_ttl};
use crate::storage::{RegistryStore, StoredToken};
use crate::store::{Agent, Result, TokenEntry};

const COLUMNS: &str = "handle, machine, tool, roles, project, issue, branch, worktree, session_id, transcript, registered_at, last_seen, left_at, name, process_gone_at, steward, activity_tool, activity_command, activity_files, activity_at, activity_repo, activity_root, ephemeral, alive_at";

fn row_to_session(row: &Row) -> Result<Session> {
    let roles: String = row.try_get(3)?;
    Ok(Session {
        handle: row.try_get(0)?,
        machine: row.try_get(1)?,
        tool: row.try_get(2)?,
        roles: roles.split(',').map(str::to_string).collect(),
        project: row.try_get(4)?,
        issue: row.try_get(5)?,
        branch: row.try_get(6)?,
        worktree: row.try_get(7)?,
        session_id: row.try_get(8)?,
        transcript: row.try_get(9)?,
        registered_at: row.try_get(10)?,
        last_seen: row.try_get(11)?,
        left_at: row.try_get(12)?,
        name: row.try_get(13)?,
        process_gone_at: row.try_get(14)?,
        steward: row.try_get::<_, i64>(15)? != 0,
        activity: crate::activity::from_columns(
            row.try_get(16)?,
            row.try_get(17)?,
            row.try_get(18)?,
            row.try_get(19)?,
            row.try_get(20)?,
            row.try_get(21)?,
        ),
        ephemeral: row.try_get::<_, i64>(22)? != 0,
        alive_at: row.try_get(23)?,
    })
}

fn session(c: &mut Client, handle: &str) -> Result<Option<Session>> {
    c.query_opt(
        &format!("SELECT {COLUMNS} FROM sessions WHERE handle = $1"),
        &[&handle],
    )?
    .as_ref()
    .map(row_to_session)
    .transpose()
}

/// The owned form of a [`Filter`], to take to the connection thread.
struct OwnedFilter {
    project: Option<String>,
    role: Option<String>,
    branch: Option<String>,
    include_stewards: bool,
}

impl From<Filter<'_>> for OwnedFilter {
    fn from(f: Filter<'_>) -> Self {
        OwnedFilter {
            project: f.project.map(str::to_string),
            role: f.role.map(str::to_string),
            branch: f.branch.map(str::to_string),
            include_stewards: f.include_stewards,
        }
    }
}

fn live_sessions(c: &mut Client, filter: &OwnedFilter, now: i64) -> Result<Vec<Session>> {
    let rows = c.query(
        &format!(
            "SELECT {COLUMNS} FROM sessions
             WHERE left_at IS NULL AND (last_seen > $1 OR alive_at > $1 OR steward = 1)
               AND ($2::text IS NULL OR project = $2)
               AND (process_gone_at IS NULL OR last_seen > $3 OR steward = 1)
               AND ($4::text IS NULL OR branch = $4) AND ($5 OR steward = 0)
               AND (ephemeral = 0 OR last_seen > $6 OR alive_at > $6 OR steward = 1)
             ORDER BY handle COLLATE \"C\""
        ),
        &[
            &(now - crate::policy::globals::gone_after()),
            &filter.project,
            &(now - crate::policy::globals::process_gone_after()),
            &filter.branch,
            &filter.include_stewards,
            &(now - ephemeral_ttl()),
        ],
    )?;
    let mut sessions = rows
        .iter()
        .map(row_to_session)
        .collect::<Result<Vec<_>>>()?;
    if let Some(role) = &filter.role {
        sessions.retain(|s| s.roles.iter().any(|r| r == role));
    }
    Ok(sessions)
}

fn branch_sessions(
    c: &mut Client,
    project: &str,
    branch: &str,
    seen_after: i64,
) -> Result<Vec<Session>> {
    let rows = c.query(
        &format!(
            "SELECT {COLUMNS} FROM sessions
             WHERE project = $1 AND branch = $2 AND steward = 0 AND last_seen > $3
             ORDER BY handle COLLATE \"C\""
        ),
        &[&project, &branch, &seen_after],
    )?;
    rows.iter().map(row_to_session).collect()
}

fn purge_sessions(c: &mut Client, seen_before: i64, silent_before: i64) -> Result<()> {
    c.execute(
        "DELETE FROM sessions WHERE last_seen < $1 AND (alive_at IS NULL OR alive_at < $1)
           AND (left_at IS NOT NULL OR (last_seen < $2 AND steward = 0))",
        &[&seen_before, &silent_before],
    )?;
    Ok(())
}

fn find_registered(
    c: &mut Client,
    agent: &Agent,
    new: &NewSession,
    seen_after: i64,
) -> Result<Option<String>> {
    // Prefer live rows, then the most recently ended matching identity.
    c.query_opt(
        "SELECT handle FROM sessions
         WHERE machine = $1 AND tool = $2
           AND (last_seen > $3 OR steward = 1)
           AND (($4::text IS NOT NULL AND session_id = $4)
             OR ($4::text IS NULL AND project = $5
                 AND (',' || roles || ',') LIKE '%,' || $6 || ',%'
                 AND name = $7))
         ORDER BY (left_at IS NOT NULL), last_seen DESC, handle COLLATE \"C\" LIMIT 1",
        &[
            &agent.machine,
            &agent.tool,
            &seen_after,
            &new.session_id,
            &new.project,
            &new.roles.first(),
            &new.name,
        ],
    )?
    .map(|r| r.try_get(0))
    .transpose()
    .map_err(Into::into)
}

fn insert_session(
    c: &mut Client,
    handle: &str,
    agent: &Agent,
    new: &NewSession,
    steward: bool,
    now: i64,
) -> Result<()> {
    c.execute(
        "INSERT INTO sessions (handle, machine, tool, roles, project, issue, branch, worktree,
                               session_id, transcript, registered_at, last_seen, name, steward, name_by_hand,
                               roles_by_hand, project_by_hand, ephemeral)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $11, $12, $13, $14, $15, $16, $17)",
        &[
            &handle,
            &agent.machine,
            &agent.tool,
            &new.roles.join(","),
            &new.project,
            &new.issue,
            &new.branch,
            &new.worktree,
            &new.session_id,
            &new.transcript,
            &now,
            &new.name,
            &i64::from(steward),
            &i64::from(new.name_by_hand && new.name.is_some()),
            &i64::from(new.roles_by_hand),
            &i64::from(new.project_by_hand),
            &i64::from(new.ephemeral),
        ],
    )?;
    Ok(())
}

fn update_registered(
    c: &mut Client,
    handle: &str,
    new: &NewSession,
    steward: bool,
    now: i64,
) -> Result<()> {
    c.execute(
        "UPDATE sessions SET roles = CASE WHEN $12::bigint <> 0 OR roles_by_hand = 0 THEN $2 ELSE roles END,
             project = CASE WHEN $13::bigint <> 0 OR project_by_hand = 0 THEN $3 ELSE project END,
             roles_by_hand = CASE WHEN $12::bigint <> 0 OR roles_by_hand <> 0 THEN 1 ELSE 0 END,
             project_by_hand = CASE WHEN $13::bigint <> 0 OR project_by_hand <> 0 THEN 1 ELSE 0 END,
             issue = $4, branch = $5,
             worktree = $6, transcript = $7, last_seen = $8,
             name = CASE WHEN $11 OR name_by_hand = 0 THEN COALESCE($9, name) ELSE name END,
             name_by_hand = CASE WHEN ($11 AND $9::text IS NOT NULL) OR name_by_hand <> 0
                                 THEN 1 ELSE 0 END,
             process_gone_at = NULL, wake_blocked = NULL, left_at = NULL, steward = $10, ephemeral = $14
         WHERE handle = $1",
        &[
            &handle,
            &new.roles.join(","),
            &new.project,
            &new.issue,
            &new.branch,
            &new.worktree,
            &new.transcript,
            &now,
            &new.name,
            &i64::from(steward),
            &new.name_by_hand,
            &i64::from(new.roles_by_hand),
            &i64::from(new.project_by_hand),
            &i64::from(new.ephemeral),
        ],
    )?;
    Ok(())
}

fn end_other_stewards(c: &mut Client, agent: &Agent, keep: &str, now: i64) -> Result<()> {
    c.execute(
        "UPDATE sessions SET left_at = $4
         WHERE machine = $1 AND tool = $2 AND steward = 1 AND left_at IS NULL AND handle <> $3",
        &[&agent.machine, &agent.tool, &keep, &now],
    )?;
    Ok(())
}

fn live_steward_tools(c: &mut Client) -> Result<Vec<String>> {
    c.query(
        "SELECT DISTINCT tool COLLATE \"C\" AS tool FROM sessions WHERE steward = 1 AND left_at IS NULL ORDER BY tool",
        &[],
    )?
    .iter()
    .map(|r| r.try_get(0).map_err(Into::into))
    .collect()
}

fn end_stewards_of_tool(c: &mut Client, tool: &str, now: i64) -> Result<()> {
    c.execute(
        "UPDATE sessions SET left_at = $2 WHERE steward = 1 AND left_at IS NULL AND tool = $1",
        &[&tool, &now],
    )?;
    Ok(())
}

fn rename_unless_by_hand(c: &mut Client, handle: &str, name: &str) -> Result<()> {
    c.execute(
        "UPDATE sessions SET name = $2 WHERE handle = $1 AND name_by_hand = 0",
        &[&handle, &name],
    )?;
    Ok(())
}

fn move_place(
    c: &mut Client,
    handle: &str,
    worktree: Option<&str>,
    branch: Option<&str>,
) -> Result<bool> {
    let changed = c.execute(
        "UPDATE sessions SET worktree = COALESCE($2, worktree), branch = COALESCE($3, branch)
         WHERE handle = $1 AND (COALESCE($2, worktree) IS DISTINCT FROM worktree
                                OR COALESCE($3, branch) IS DISTINCT FROM branch)",
        &[&handle, &worktree, &branch],
    )?;
    Ok(changed > 0)
}

fn move_project(c: &mut Client, handle: &str, project: &str) -> Result<bool> {
    let changed = c.execute(
        "UPDATE sessions SET project = $2 WHERE handle = $1 AND project IS DISTINCT FROM $2",
        &[&handle, &project],
    )?;
    Ok(changed > 0)
}

fn touch(c: &mut Client, handle: &str, now: i64) -> Result<()> {
    c.execute(
        "UPDATE sessions SET last_seen = $2, process_gone_at = NULL, idle_since = NULL
         WHERE handle = $1",
        &[&handle, &now],
    )?;
    Ok(())
}

fn end_session(c: &mut Client, handle: &str, now: i64) -> Result<()> {
    c.execute(
        "UPDATE sessions SET left_at = $2 WHERE handle = $1 AND left_at IS NULL",
        &[&handle, &now],
    )?;
    Ok(())
}

fn stored_tokens(c: &mut Client) -> Result<Vec<StoredToken>> {
    c.query(
        "SELECT name, machine, tool, token_hash, last_used_at FROM tokens ORDER BY name COLLATE \"C\"",
        &[],
    )?
    .iter()
    .map(|r| {
        Ok(StoredToken {
            name: r.try_get(0)?,
            machine: r.try_get(1)?,
            tool: r.try_get(2)?,
            hash: r.try_get(3)?,
            last_used_at: r.try_get(4)?,
        })
    })
    .collect()
}

fn replace_token(c: &mut Client, e: &TokenEntry, now: i64) -> Result<()> {
    // A rotated token may collide with another name's old hash until that name is
    // processed, so free the hash first.
    c.execute(
        "DELETE FROM tokens WHERE token_hash = $1 AND name <> $2",
        &[&e.hash.as_slice(), &e.name],
    )?;
    c.execute(
        "INSERT INTO tokens (name, machine, tool, token_hash, created_at)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (name) DO UPDATE SET
             machine = excluded.machine, tool = excluded.tool,
             token_hash = excluded.token_hash, created_at = excluded.created_at",
        &[&e.name, &e.machine, &e.tool, &e.hash.as_slice(), &now],
    )?;
    Ok(())
}

fn remove_token(c: &mut Client, name: &str, now: i64) -> Result<()> {
    // A steward session lives as long as its token: it ends with it.
    c.execute(
        "UPDATE sessions SET left_at = $2 WHERE steward = 1 AND left_at IS NULL
           AND (machine, tool) = (SELECT machine, tool FROM tokens WHERE name = $1)",
        &[&name, &now],
    )?;
    c.execute("DELETE FROM tokens WHERE name = $1", &[&name])?;
    Ok(())
}

fn token_owner(c: &mut Client, hash: &[u8; 32]) -> Result<Option<(String, Agent)>> {
    let Some(r) = c.query_opt(
        "SELECT name, machine, tool FROM tokens WHERE token_hash = $1",
        &[&hash.as_slice()],
    )?
    else {
        return Ok(None);
    };
    Ok(Some((
        r.try_get(0)?,
        Agent {
            machine: r.try_get(1)?,
            tool: r.try_get(2)?,
        },
    )))
}

fn touch_token(c: &mut Client, name: &str, now: i64, not_after: i64) -> Result<()> {
    c.execute(
        "UPDATE tokens SET last_used_at = $2
         WHERE name = $1 AND (last_used_at IS NULL OR last_used_at <= $3)",
        &[&name, &now, &not_after],
    )?;
    Ok(())
}

on_both! {
    impl RegistryStore {
        fn session(&self, handle: &str) -> Result<Option<Session>> {
            let handle = handle.to_owned();
            self.on(move |c| session(c, &handle))
        }
        fn live_sessions(&self, filter: Filter<'_>, now: i64) -> Result<Vec<Session>> {
            let filter = OwnedFilter::from(filter);
            self.on(move |c| live_sessions(c, &filter, now))
        }
        fn branch_sessions(&self, project: &str, branch: &str, seen_after: i64) -> Result<Vec<Session>> {
            let (project, branch) = (project.to_owned(), branch.to_owned());
            self.on(move |c| branch_sessions(c, &project, &branch, seen_after))
        }
        fn purge_sessions(&self, seen_before: i64, silent_before: i64) -> Result<()> {
            self.on(move |c| purge_sessions(c, seen_before, silent_before))
        }
        fn find_registered(&self, agent: &Agent, new: &NewSession, seen_after: i64) -> Result<Option<String>> {
            let (agent, new) = (agent.clone(), new.clone());
            self.on(move |c| find_registered(c, &agent, &new, seen_after))
        }
        fn insert_session(
            &self,
            handle: &str,
            agent: &Agent,
            new: &NewSession,
            steward: bool,
            now: i64,
        ) -> Result<()> {
            let (handle, agent, new) = (handle.to_owned(), agent.clone(), new.clone());
            self.on(move |c| insert_session(c, &handle, &agent, &new, steward, now))
        }
        fn update_registered(
            &self,
            handle: &str,
            new: &NewSession,
            steward: bool,
            now: i64,
        ) -> Result<()> {
            let (handle, new) = (handle.to_owned(), new.clone());
            self.on(move |c| update_registered(c, &handle, &new, steward, now))
        }
        fn end_other_stewards(&self, agent: &Agent, keep: &str, now: i64) -> Result<()> {
            let (agent, keep) = (agent.clone(), keep.to_owned());
            self.on(move |c| end_other_stewards(c, &agent, &keep, now))
        }
        fn live_steward_tools(&self) -> Result<Vec<String>> {
            self.on(live_steward_tools)
        }
        fn end_stewards_of_tool(&self, tool: &str, now: i64) -> Result<()> {
            let tool = tool.to_owned();
            self.on(move |c| end_stewards_of_tool(c, &tool, now))
        }
        fn rename_unless_by_hand(&self, handle: &str, name: &str) -> Result<()> {
            let (handle, name) = (handle.to_owned(), name.to_owned());
            self.on(move |c| rename_unless_by_hand(c, &handle, &name))
        }
        fn move_place(&self, handle: &str, wt: Option<&str>, branch: Option<&str>) -> Result<bool> {
            let handle = handle.to_owned();
            let (wt, branch) = (wt.map(str::to_owned), branch.map(str::to_owned));
            self.on(move |c| move_place(c, &handle, wt.as_deref(), branch.as_deref()))
        }
        fn move_project(&self, handle: &str, project: &str) -> Result<bool> {
            let (handle, project) = (handle.to_owned(), project.to_owned());
            self.on(move |c| move_project(c, &handle, &project))
        }
        fn touch(&self, handle: &str, now: i64) -> Result<()> {
            let handle = handle.to_owned();
            self.on(move |c| touch(c, &handle, now))
        }
        fn end_session(&self, handle: &str, now: i64) -> Result<()> {
            let handle = handle.to_owned();
            self.on(move |c| end_session(c, &handle, now))
        }
        fn stored_tokens(&self) -> Result<Vec<StoredToken>> {
            self.on(stored_tokens)
        }
        fn replace_token(&self, entry: &TokenEntry, now: i64) -> Result<()> {
            let entry = entry.clone();
            self.in_tx(move |c| replace_token(c, &entry, now))
        }
        fn remove_token(&self, name: &str, now: i64) -> Result<()> {
            let name = name.to_owned();
            self.in_tx(move |c| remove_token(c, &name, now))
        }
        fn token_owner(&self, hash: &[u8; 32]) -> Result<Option<(String, Agent)>> {
            let hash = *hash;
            self.on(move |c| token_owner(c, &hash))
        }
        fn touch_token(&self, name: &str, now: i64, not_after: i64) -> Result<()> {
            let name = name.to_owned();
            self.on(move |c| touch_token(c, &name, now, not_after))
        }
    }
}
