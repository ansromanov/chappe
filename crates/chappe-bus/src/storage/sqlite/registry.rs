//! The SQL of the registry area: sessions and tokens. Each function runs on a
//! connection or an open transaction; `Sqlite` and `SqliteTx` expose them as
//! [`RegistryStore`](crate::storage::RegistryStore).

use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{Sqlite, SqliteTx};
use crate::registry::{Filter, NewSession, Session, ephemeral_ttl};
use crate::storage::{RegistryStore, StoredToken};
use crate::store::{Agent, Result, TokenEntry};

const COLUMNS: &str = "handle, machine, tool, roles, project, issue, branch, worktree, session_id, transcript, registered_at, last_seen, left_at, name, process_gone_at, steward, activity_tool, activity_command, activity_files, activity_at, activity_repo, activity_root, ephemeral, alive_at";

fn row_to_session(row: &Row<'_>) -> rusqlite::Result<Session> {
    let roles: String = row.get(3)?;
    Ok(Session {
        handle: row.get(0)?,
        machine: row.get(1)?,
        tool: row.get(2)?,
        roles: roles.split(',').map(str::to_string).collect(),
        project: row.get(4)?,
        issue: row.get(5)?,
        branch: row.get(6)?,
        worktree: row.get(7)?,
        session_id: row.get(8)?,
        transcript: row.get(9)?,
        registered_at: row.get(10)?,
        last_seen: row.get(11)?,
        left_at: row.get(12)?,
        name: row.get(13)?,
        process_gone_at: row.get(14)?,
        steward: row.get(15)?,
        activity: crate::activity::from_columns(
            row.get(16)?,
            row.get(17)?,
            row.get(18)?,
            row.get(19)?,
            row.get(20)?,
            row.get(21)?,
        ),
        ephemeral: row.get(22)?,
        alive_at: row.get(23)?,
    })
}

pub(crate) fn session(conn: &Connection, handle: &str) -> rusqlite::Result<Option<Session>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM sessions WHERE handle = ?1"),
        [handle],
        row_to_session,
    )
    .optional()
}

pub(crate) fn live_sessions(
    conn: &Connection,
    filter: Filter<'_>,
    now: i64,
) -> rusqlite::Result<Vec<Session>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM sessions
         WHERE left_at IS NULL AND (last_seen > ?1 OR alive_at > ?1 OR steward = 1) AND (?2 IS NULL OR project = ?2)
           AND (process_gone_at IS NULL OR last_seen > ?3 OR steward = 1)
           AND (?4 IS NULL OR branch = ?4) AND (?5 OR steward = 0)
           AND (ephemeral = 0 OR last_seen > ?6 OR alive_at > ?6 OR steward = 1)"
    ))?;
    let rows = stmt.query_map(
        params![
            now - crate::policy::globals::gone_after(),
            filter.project,
            now - crate::policy::globals::process_gone_after(),
            filter.branch,
            filter.include_stewards,
            now - ephemeral_ttl()
        ],
        row_to_session,
    )?;
    let mut sessions = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    if let Some(role) = filter.role {
        sessions.retain(|s| s.roles.iter().any(|r| r == role));
    }
    Ok(sessions)
}

pub(crate) fn branch_sessions(
    conn: &Connection,
    project: &str,
    branch: &str,
    seen_after: i64,
) -> rusqlite::Result<Vec<Session>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM sessions
         WHERE project = ?1 AND branch = ?2 AND steward = 0 AND last_seen > ?3"
    ))?;
    let rows = stmt.query_map(params![project, branch, seen_after], row_to_session)?;
    rows.collect()
}

pub(crate) fn purge_sessions(
    conn: &Connection,
    seen_before: i64,
    silent_before: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM sessions WHERE last_seen < ?1 AND (alive_at IS NULL OR alive_at < ?1)
           AND (left_at IS NOT NULL OR (last_seen < ?2 AND steward = 0))",
        params![seen_before, silent_before],
    )?;
    Ok(())
}

pub(crate) fn find_registered(
    conn: &Connection,
    agent: &Agent,
    new: &NewSession,
    seen_after: i64,
) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT handle FROM sessions
         WHERE machine = ?1 AND tool = ?2
           AND (last_seen > ?3 OR steward = 1)
           AND ((?4 IS NOT NULL AND session_id = ?4)
             OR (?4 IS NULL AND project = ?5
                 AND (',' || roles || ',') LIKE '%,' || ?6 || ',%'
                 AND name = ?7))
         ORDER BY left_at IS NOT NULL, last_seen DESC, handle LIMIT 1",
        params![
            agent.machine,
            agent.tool,
            seen_after,
            new.session_id,
            new.project,
            new.roles.first(),
            new.name
        ],
        |r| r.get(0),
    )
    .optional()
}

pub(crate) fn insert_session(
    conn: &Connection,
    handle: &str,
    agent: &Agent,
    new: &NewSession,
    steward: bool,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO sessions (handle, machine, tool, roles, project, issue, branch, worktree,
                               session_id, transcript, registered_at, last_seen, name, steward, name_by_hand,
                               roles_by_hand, project_by_hand, ephemeral)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        params![
            handle,
            agent.machine,
            agent.tool,
            new.roles.join(","),
            new.project,
            new.issue,
            new.branch,
            new.worktree,
            new.session_id,
            new.transcript,
            now,
            new.name,
            steward,
            new.name_by_hand && new.name.is_some(),
            new.roles_by_hand,
            new.project_by_hand,
            new.ephemeral
        ],
    )?;
    Ok(())
}

pub(crate) fn update_registered(
    conn: &Connection,
    handle: &str,
    new: &NewSession,
    steward: bool,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET roles = CASE WHEN ?12 OR NOT roles_by_hand THEN ?2 ELSE roles END,
             project = CASE WHEN ?13 OR NOT project_by_hand THEN ?3 ELSE project END,
             roles_by_hand = ?12 OR roles_by_hand,
             project_by_hand = ?13 OR project_by_hand,
             issue = ?4, branch = ?5,
             worktree = ?6, transcript = ?7, last_seen = ?8,
             name = CASE WHEN ?11 OR NOT name_by_hand THEN COALESCE(?9, name) ELSE name END,
             name_by_hand = ?11 AND ?9 IS NOT NULL OR name_by_hand,
             process_gone_at = NULL, wake_blocked = NULL, left_at = NULL, steward = ?10, ephemeral = ?14
         WHERE handle = ?1",
        params![
            handle,
            new.roles.join(","),
            new.project,
            new.issue,
            new.branch,
            new.worktree,
            new.transcript,
            now,
            new.name,
            steward,
            new.name_by_hand,
            new.roles_by_hand,
            new.project_by_hand,
            new.ephemeral
        ],
    )?;
    Ok(())
}

pub(crate) fn end_other_stewards(
    conn: &Connection,
    agent: &Agent,
    keep: &str,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET left_at = ?4
         WHERE machine = ?1 AND tool = ?2 AND steward = 1 AND left_at IS NULL AND handle <> ?3",
        params![agent.machine, agent.tool, keep, now],
    )?;
    Ok(())
}

pub(crate) fn live_steward_tools(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt =
        conn.prepare("SELECT DISTINCT tool FROM sessions WHERE steward = 1 AND left_at IS NULL")?;
    stmt.query_map([], |r| r.get(0))?.collect()
}

pub(crate) fn end_stewards_of_tool(
    conn: &Connection,
    tool: &str,
    now: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET left_at = ?2 WHERE steward = 1 AND left_at IS NULL AND tool = ?1",
        params![tool, now],
    )?;
    Ok(())
}

pub(crate) fn rename_unless_by_hand(
    conn: &Connection,
    handle: &str,
    name: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET name = ?2 WHERE handle = ?1 AND NOT name_by_hand",
        params![handle, name],
    )?;
    Ok(())
}

pub(crate) fn move_place(
    conn: &Connection,
    handle: &str,
    worktree: Option<&str>,
    branch: Option<&str>,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE sessions SET worktree = COALESCE(?2, worktree), branch = COALESCE(?3, branch)
         WHERE handle = ?1 AND (COALESCE(?2, worktree) IS NOT worktree OR COALESCE(?3, branch) IS NOT branch)",
        params![handle, worktree, branch],
    )?;
    Ok(changed > 0)
}

pub(crate) fn move_project(
    conn: &Connection,
    handle: &str,
    project: &str,
) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE sessions SET project = ?2 WHERE handle = ?1 AND project IS NOT ?2",
        params![handle, project],
    )?;
    Ok(changed > 0)
}

pub(crate) fn touch(conn: &Connection, handle: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET last_seen = ?2, process_gone_at = NULL, idle_since = NULL WHERE handle = ?1",
        params![handle, now],
    )?;
    Ok(())
}

pub(crate) fn end_session(conn: &Connection, handle: &str, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE sessions SET left_at = ?2 WHERE handle = ?1 AND left_at IS NULL",
        params![handle, now],
    )?;
    Ok(())
}

pub(crate) fn stored_tokens(conn: &Connection) -> rusqlite::Result<Vec<StoredToken>> {
    let mut stmt =
        conn.prepare("SELECT name, machine, tool, token_hash, last_used_at FROM tokens")?;
    stmt.query_map([], |r| {
        Ok(StoredToken {
            name: r.get(0)?,
            machine: r.get(1)?,
            tool: r.get(2)?,
            hash: r.get(3)?,
            last_used_at: r.get(4)?,
        })
    })?
    .collect()
}

pub(crate) fn replace_token(conn: &Connection, e: &TokenEntry, now: i64) -> rusqlite::Result<()> {
    // A rotated token may collide with another name's old hash until that name is
    // processed, so free the hash first.
    conn.execute(
        "DELETE FROM tokens WHERE token_hash = ?1 AND name <> ?2",
        params![e.hash.as_slice(), e.name],
    )?;
    conn.execute(
        "INSERT INTO tokens (name, machine, tool, token_hash, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (name) DO UPDATE SET
             machine = excluded.machine, tool = excluded.tool,
             token_hash = excluded.token_hash, created_at = excluded.created_at",
        params![e.name, e.machine, e.tool, e.hash.as_slice(), now],
    )?;
    Ok(())
}

pub(crate) fn remove_token(conn: &Connection, name: &str, now: i64) -> rusqlite::Result<()> {
    // A steward session lives as long as its token: it ends with it.
    conn.execute(
        "UPDATE sessions SET left_at = ?2 WHERE steward = 1 AND left_at IS NULL
           AND (machine, tool) = (SELECT machine, tool FROM tokens WHERE name = ?1)",
        params![name, now],
    )?;
    conn.execute("DELETE FROM tokens WHERE name = ?1", [name])?;
    Ok(())
}

pub(crate) fn token_owner(
    conn: &Connection,
    hash: &[u8; 32],
) -> rusqlite::Result<Option<(String, Agent)>> {
    conn.query_row(
        "SELECT name, machine, tool FROM tokens WHERE token_hash = ?1",
        [hash.as_slice()],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                Agent {
                    machine: r.get(1)?,
                    tool: r.get(2)?,
                },
            ))
        },
    )
    .optional()
}

pub(crate) fn touch_token(
    conn: &Connection,
    name: &str,
    now: i64,
    not_after: i64,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE tokens SET last_used_at = ?2
         WHERE name = ?1 AND (last_used_at IS NULL OR last_used_at <= ?3)",
        params![name, now, not_after],
    )?;
    Ok(())
}

/// Runs `f` in a transaction of its own, for a call that writes more than one statement.
fn in_transaction<R>(db: &Sqlite, f: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> Result<R> {
    let mut conn = db.conn();
    let tx = conn.transaction()?;
    let out = f(&tx)?;
    tx.commit()?;
    Ok(out)
}

impl RegistryStore for Sqlite {
    fn session(&self, handle: &str) -> Result<Option<Session>> {
        Ok(session(&self.conn(), handle)?)
    }
    fn live_sessions(&self, filter: Filter<'_>, now: i64) -> Result<Vec<Session>> {
        Ok(live_sessions(&self.conn(), filter, now)?)
    }
    fn branch_sessions(
        &self,
        project: &str,
        branch: &str,
        seen_after: i64,
    ) -> Result<Vec<Session>> {
        Ok(branch_sessions(&self.conn(), project, branch, seen_after)?)
    }
    fn purge_sessions(&self, seen_before: i64, silent_before: i64) -> Result<()> {
        Ok(purge_sessions(&self.conn(), seen_before, silent_before)?)
    }
    fn find_registered(
        &self,
        agent: &Agent,
        new: &NewSession,
        seen_after: i64,
    ) -> Result<Option<String>> {
        Ok(find_registered(&self.conn(), agent, new, seen_after)?)
    }
    fn insert_session(
        &self,
        handle: &str,
        agent: &Agent,
        new: &NewSession,
        steward: bool,
        now: i64,
    ) -> Result<()> {
        Ok(insert_session(
            &self.conn(),
            handle,
            agent,
            new,
            steward,
            now,
        )?)
    }
    fn update_registered(
        &self,
        handle: &str,
        new: &NewSession,
        steward: bool,
        now: i64,
    ) -> Result<()> {
        Ok(update_registered(&self.conn(), handle, new, steward, now)?)
    }
    fn end_other_stewards(&self, agent: &Agent, keep: &str, now: i64) -> Result<()> {
        Ok(end_other_stewards(&self.conn(), agent, keep, now)?)
    }
    fn live_steward_tools(&self) -> Result<Vec<String>> {
        Ok(live_steward_tools(&self.conn())?)
    }
    fn end_stewards_of_tool(&self, tool: &str, now: i64) -> Result<()> {
        Ok(end_stewards_of_tool(&self.conn(), tool, now)?)
    }
    fn rename_unless_by_hand(&self, handle: &str, name: &str) -> Result<()> {
        Ok(rename_unless_by_hand(&self.conn(), handle, name)?)
    }
    fn move_place(&self, handle: &str, wt: Option<&str>, branch: Option<&str>) -> Result<bool> {
        Ok(move_place(&self.conn(), handle, wt, branch)?)
    }
    fn move_project(&self, handle: &str, project: &str) -> Result<bool> {
        Ok(move_project(&self.conn(), handle, project)?)
    }
    fn touch(&self, handle: &str, now: i64) -> Result<()> {
        Ok(touch(&self.conn(), handle, now)?)
    }
    fn end_session(&self, handle: &str, now: i64) -> Result<()> {
        Ok(end_session(&self.conn(), handle, now)?)
    }
    fn stored_tokens(&self) -> Result<Vec<StoredToken>> {
        Ok(stored_tokens(&self.conn())?)
    }
    fn replace_token(&self, entry: &TokenEntry, now: i64) -> Result<()> {
        in_transaction(self, |c| replace_token(c, entry, now))
    }
    fn remove_token(&self, name: &str, now: i64) -> Result<()> {
        in_transaction(self, |c| remove_token(c, name, now))
    }
    fn token_owner(&self, hash: &[u8; 32]) -> Result<Option<(String, Agent)>> {
        Ok(token_owner(&self.conn(), hash)?)
    }
    fn touch_token(&self, name: &str, now: i64, not_after: i64) -> Result<()> {
        Ok(touch_token(&self.conn(), name, now, not_after)?)
    }
}

impl RegistryStore for SqliteTx<'_> {
    fn session(&self, handle: &str) -> Result<Option<Session>> {
        Ok(session(self.conn, handle)?)
    }
    fn live_sessions(&self, filter: Filter<'_>, now: i64) -> Result<Vec<Session>> {
        Ok(live_sessions(self.conn, filter, now)?)
    }
    fn branch_sessions(
        &self,
        project: &str,
        branch: &str,
        seen_after: i64,
    ) -> Result<Vec<Session>> {
        Ok(branch_sessions(self.conn, project, branch, seen_after)?)
    }
    fn purge_sessions(&self, seen_before: i64, silent_before: i64) -> Result<()> {
        Ok(purge_sessions(self.conn, seen_before, silent_before)?)
    }
    fn find_registered(
        &self,
        agent: &Agent,
        new: &NewSession,
        seen_after: i64,
    ) -> Result<Option<String>> {
        Ok(find_registered(self.conn, agent, new, seen_after)?)
    }
    fn insert_session(
        &self,
        handle: &str,
        agent: &Agent,
        new: &NewSession,
        steward: bool,
        now: i64,
    ) -> Result<()> {
        Ok(insert_session(self.conn, handle, agent, new, steward, now)?)
    }
    fn update_registered(
        &self,
        handle: &str,
        new: &NewSession,
        steward: bool,
        now: i64,
    ) -> Result<()> {
        Ok(update_registered(self.conn, handle, new, steward, now)?)
    }
    fn end_other_stewards(&self, agent: &Agent, keep: &str, now: i64) -> Result<()> {
        Ok(end_other_stewards(self.conn, agent, keep, now)?)
    }
    fn live_steward_tools(&self) -> Result<Vec<String>> {
        Ok(live_steward_tools(self.conn)?)
    }
    fn end_stewards_of_tool(&self, tool: &str, now: i64) -> Result<()> {
        Ok(end_stewards_of_tool(self.conn, tool, now)?)
    }
    fn rename_unless_by_hand(&self, handle: &str, name: &str) -> Result<()> {
        Ok(rename_unless_by_hand(self.conn, handle, name)?)
    }
    fn move_place(&self, handle: &str, wt: Option<&str>, branch: Option<&str>) -> Result<bool> {
        Ok(move_place(self.conn, handle, wt, branch)?)
    }
    fn move_project(&self, handle: &str, project: &str) -> Result<bool> {
        Ok(move_project(self.conn, handle, project)?)
    }
    fn touch(&self, handle: &str, now: i64) -> Result<()> {
        Ok(touch(self.conn, handle, now)?)
    }
    fn end_session(&self, handle: &str, now: i64) -> Result<()> {
        Ok(end_session(self.conn, handle, now)?)
    }
    fn stored_tokens(&self) -> Result<Vec<StoredToken>> {
        Ok(stored_tokens(self.conn)?)
    }
    fn replace_token(&self, entry: &TokenEntry, now: i64) -> Result<()> {
        Ok(replace_token(self.conn, entry, now)?)
    }
    fn remove_token(&self, name: &str, now: i64) -> Result<()> {
        Ok(remove_token(self.conn, name, now)?)
    }
    fn token_owner(&self, hash: &[u8; 32]) -> Result<Option<(String, Agent)>> {
        Ok(token_owner(self.conn, hash)?)
    }
    fn touch_token(&self, name: &str, now: i64, not_after: i64) -> Result<()> {
        Ok(touch_token(self.conn, name, now, not_after)?)
    }
}
