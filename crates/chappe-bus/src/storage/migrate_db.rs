//! `chappe-bus migrate-db`: copies every row of a SQLite database into an empty PostgreSQL
//! database, in one transaction (ADR 0004, decision 11). The SQLite file is opened read-only;
//! the PostgreSQL database gets its schema from the same migrations the bus runs, then the
//! rows, table by table in dependency order, with their ids. The identity sequences are moved
//! past the copied ids and the row counts of every table are compared before the commit.
//!
//! The copy is explicit SQL per table, not the area traits: those assign ids and times and
//! apply the service's rules, while a copy must keep every row as it is. What to refuse is a
//! plain function ([`refusal`]) over what was found.

use std::fmt;
use std::path::Path;

use postgres::types::{ToSql, Type};
use rusqlite::{Connection, OpenFlags};

use super::postgres as pg;
use super::schema::MIGRATIONS;
use crate::store::StoreError;

/// One table: its name and its columns, in the order of the schema. The list is in
/// dependency order: a table comes after every table it refers to.
pub(crate) struct Table {
    pub(crate) name: &'static str,
    pub(crate) columns: &'static [&'static str],
    /// The identity column whose sequence must be moved past the copied ids.
    pub(crate) identity: Option<&'static str>,
}

const fn table(name: &'static str, columns: &'static [&'static str]) -> Table {
    Table {
        name,
        columns,
        identity: None,
    }
}

const fn with_id(name: &'static str, columns: &'static [&'static str]) -> Table {
    Table {
        name,
        columns,
        identity: Some("id"),
    }
}

/// Every table of the schema. A test fails when the schema has a table or a column that is
/// not here, so a new one cannot be left behind by the copy.
#[rustfmt::skip]
pub(crate) const TABLES: &[Table] = &[
    table("projects", &["name"]),
    with_id("messages", &[
        "id", "project", "topic", "sender", "kind", "text", "created_at", "target", "to_handle",
        "reply_by", "answers", "from_project", "wait", "sender_name", "reply_to", "route",
        "meant_for", "wakes",
    ]),
    table("tokens", &["name", "machine", "tool", "token_hash", "created_at", "last_used_at"]),
    table("sessions", &[
        "handle", "machine", "tool", "roles", "project", "issue", "branch", "worktree",
        "session_id", "transcript", "registered_at", "last_seen", "left_at", "name",
        "process_gone_at", "steward", "idle_since", "waiter_seen", "activity_tool",
        "activity_command", "activity_files", "activity_at", "activity_repo", "activity_root",
        "name_by_hand", "roles_by_hand", "project_by_hand", "ephemeral", "wake_blocked",
        "alive_at",
    ]),
    table("topics", &["project", "name", "about", "created_by", "created_at"]),
    table("deliveries", &["message_id", "handle", "state", "delivered_at", "handed_at", "hands"]),
    with_id("rejections", &["id", "at", "sender", "project", "kind", "reason"]),
    with_id("wakes", &["id", "handle", "created_at", "not_before", "state", "attempts", "note"]),
    with_id("notes", &["id", "handle", "text", "created_at", "delivered_at"]),
    table("hosts", &["machine", "last_poll"]),
    table("forge_deliveries", &["id", "at"]),
    table("leases", &[
        "repo", "issue", "comment_id", "title", "kind", "agent", "action", "result", "starts",
        "until", "created_at",
    ]),
    table("activity", &["kind", "repo", "ref", "project", "at"]),
    table("main_state", &["repo", "workflow", "red", "since"]),
    table("digests", &["project", "day"]),
    table("ask_closed", &["message_id", "at"]),
    table("claims", &[
        "repo", "issue", "comment_id", "title", "agent", "worktree", "branch", "state", "at",
    ]),
    table("steward_notices", &["agent", "pull", "head", "reason", "message_id", "at"]),
    table("collisions", &["repo", "path", "a", "b", "at"]),
    table("owner_reads", &["project", "topic", "last_id"]),
    table("owner_seen", &["key", "at"]),
    table("threads", &["root_id", "state", "at"]),
    table("approvals", &[
        "id", "handle", "project", "action", "target", "ref", "state", "created_at", "expires_at",
        "decided_at",
    ]),
    table("webhook_log", &["at", "forge", "repo", "event", "outcome"]),
    table("wake_log", &["at", "machine", "outcome"]),
    table("host_report", &["machine", "reported_at", "body"]),
    table("tasks", &[
        "forge", "repo", "number", "kind", "title", "state", "assignees", "labels", "closes",
        "first_seen", "updated_at",
    ]),
    table("pull_offers", &[
        "message_id", "agent", "pull", "head", "reason", "project", "topic", "sender", "text",
        "at", "taken_by", "taken_at", "fell_back_at",
    ]),
    table("branch_pulls", &["project", "branch", "open", "green", "at"]),
    table("introductions", &["a", "b", "head", "at"]),
    table("message_rollup", &[
        "day", "project", "topic", "kind", "source", "from_tool", "to_tool", "n", "answered",
        "expired", "closed",
    ]),
    table("latency_rollup", &["day", "kind", "project", "secs", "n"]),
    table("bus_leases", &["scope", "resource", "holder", "mode", "since", "until"]),
    table("lease_waits", &["scope", "resource", "holder", "mode", "secs", "since", "give_up"]),
    with_id("quiets", &["id", "host", "asker", "why", "at", "by_at", "reported_at"]),
    table("quiet_members", &["quiet_id", "handle", "ready", "busy_until"]),
    table("pull_seen", &["repo", "number", "branch", "state", "at"]),
    table("watches", &["repo", "number", "handle", "at"]),
    table("told_once", &["key", "at"]),
    table("repo_files", &["forge", "repo", "file", "good", "error", "at"]),
    table("usage_counts", &["machine", "tool", "session", "subagent", "model", "at", "account", "project", "handle", "input", "cache_read", "cache_write", "output", "calls", "direct", "cache_write_1h", "direct_sub"]),
    table("usage_bus", &["machine", "tool", "session", "project", "handle", "at", "n"]),
    table("usage_limits", &["account", "tool", "win", "at", "used_permille", "resets_at", "observed_at"]),
    table("usage_accounts", &["account", "tool", "plan", "seen_at"]),
    table("usage_formats", &["machine", "tool", "version", "seen_at"]),
    table("usage_salt", &["one", "salt"]),
];

/// What was found before (and, for the rows, after) the target's migrations ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Facts {
    /// The schema version of the SQLite file.
    pub(crate) source_version: usize,
    /// The schema version of the PostgreSQL database; `None` when it has no schema yet.
    pub(crate) target_version: Option<usize>,
    /// The tables of the target that hold rows, with their counts.
    pub(crate) target_rows: Vec<(String, i64)>,
}

/// Why `migrate-db` stopped. No variant holds the URL of the database.
#[derive(Debug)]
pub enum MigrateError {
    /// The SQLite file was written by a newer build.
    SourceNewer {
        found: usize,
        known: usize,
    },
    /// The SQLite file has not been brought up to this build's schema.
    SourceOlder {
        found: usize,
        known: usize,
    },
    /// The PostgreSQL database has a schema of another version.
    TargetVersion {
        found: usize,
        known: usize,
    },
    /// The PostgreSQL database holds rows already.
    TargetNotEmpty(Vec<(String, i64)>),
    /// A table did not get every row; nothing was committed.
    CountMismatch {
        table: &'static str,
        source: i64,
        target: i64,
    },
    Store(StoreError),
}

impl fmt::Display for MigrateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MigrateError::SourceNewer { found, known } => write!(
                f,
                "the SQLite database has schema v{found}, newer than this build (v{known}); \
                 run migrate-db of the build that wrote it"
            ),
            MigrateError::SourceOlder { found, known } => write!(
                f,
                "the SQLite database has schema v{found}, older than this build (v{known}); \
                 start this build's chappe-bus on it once (it migrates the file), stop it, \
                 then run migrate-db"
            ),
            MigrateError::TargetVersion { found, known } => write!(
                f,
                "the PostgreSQL database already has schema v{found} (this build: v{known}); \
                 migrate-db needs an empty database"
            ),
            MigrateError::TargetNotEmpty(tables) => {
                let list: Vec<String> = tables.iter().map(|(t, n)| format!("{t} ({n})")).collect();
                write!(
                    f,
                    "the PostgreSQL database is not empty: {}; migrate-db copies into an empty \
                     database only, nothing was changed",
                    list.join(", ")
                )
            }
            MigrateError::CountMismatch {
                table,
                source,
                target,
            } => write!(
                f,
                "table {table}: {source} rows in SQLite but {target} in PostgreSQL after the \
                 copy; nothing was committed"
            ),
            MigrateError::Store(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for MigrateError {}

impl From<StoreError> for MigrateError {
    fn from(e: StoreError) -> Self {
        MigrateError::Store(e)
    }
}

impl From<rusqlite::Error> for MigrateError {
    fn from(e: rusqlite::Error) -> Self {
        MigrateError::Store(e.into())
    }
}

impl From<postgres::Error> for MigrateError {
    fn from(e: postgres::Error) -> Self {
        MigrateError::Store(e.into())
    }
}

/// What, if anything, keeps `facts` from being migrated: a source of another version than
/// this build's (`known`), a target with a schema of another version, or a target with rows.
pub(crate) fn refusal(facts: &Facts, known: usize) -> Option<MigrateError> {
    let found = facts.source_version;
    if found > known {
        return Some(MigrateError::SourceNewer { found, known });
    }
    if found < known {
        return Some(MigrateError::SourceOlder { found, known });
    }
    match facts.target_version {
        None | Some(0) => {}
        Some(v) if v == known => {}
        Some(found) => return Some(MigrateError::TargetVersion { found, known }),
    }
    let occupied: Vec<(String, i64)> = facts
        .target_rows
        .iter()
        .filter(|(_, n)| *n > 0)
        .cloned()
        .collect();
    (!occupied.is_empty()).then_some(MigrateError::TargetNotEmpty(occupied))
}

/// The rows copied, per table, in the order of [`TABLES`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub tables: Vec<(&'static str, i64)>,
}

impl Summary {
    pub fn rows(&self) -> i64 {
        self.tables.iter().map(|(_, n)| n).sum()
    }
}

/// Copies the SQLite database at `from` into the empty PostgreSQL database of `to`. Runs on
/// a thread of its own, so it may be called from inside a Tokio runtime (the synchronous
/// PostgreSQL client may not).
pub fn migrate_db(from: &Path, to: &str) -> Result<Summary, MigrateError> {
    std::thread::scope(|s| {
        s.spawn(|| run(from, to)).join().unwrap_or_else(|_| {
            Err(MigrateError::Store(StoreError::PostgresConnect(
                "migrate-db panicked (a bug; the log has the message); nothing was committed"
                    .into(),
            )))
        })
    })
}

fn run(from: &Path, to: &str) -> Result<Summary, MigrateError> {
    let source = open_source(from)?;
    // One read transaction: every table is read from the same snapshot.
    source.execute_batch("BEGIN")?;
    let source_version: i64 = source.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let known = MIGRATIONS.len();
    let mut facts = Facts {
        source_version: source_version as usize,
        target_version: None,
        target_rows: Vec::new(),
    };
    if let Some(e) = refusal(&facts, known) {
        return Err(e);
    }

    let mut client = pg::connect_locked(to)?;
    let mut tx = client.transaction()?;
    facts.target_version = target_version(&mut tx)?;
    if let Some(e) = refusal(&facts, known) {
        return Err(e);
    }
    pg::migrate(&mut tx)?;
    facts.target_rows = counts(&mut tx)?;
    if let Some(e) = refusal(&facts, known) {
        return Err(e);
    }

    let mut summary = Summary { tables: Vec::new() };
    for table in TABLES {
        let copied = copy(&source, &mut tx, table)?;
        let source_rows: i64 =
            source.query_row(&format!("SELECT COUNT(*) FROM {}", table.name), [], |r| {
                r.get(0)
            })?;
        let target_rows = count(&mut tx, table.name)?;
        if source_rows != target_rows || copied != source_rows {
            return Err(MigrateError::CountMismatch {
                table: table.name,
                source: source_rows,
                target: target_rows,
            });
        }
        if let Some(id) = table.identity {
            tx.execute(
                &format!(
                    "SELECT setval(pg_get_serial_sequence('{t}', '{id}'), MAX({id})) FROM {t}",
                    t = table.name
                ),
                &[],
            )?;
        }
        summary.tables.push((table.name, target_rows));
    }
    tx.commit()?;
    source.execute_batch("COMMIT")?;
    Ok(summary)
}

/// The SQLite file, read-only: it must exist, and nothing is written to it.
fn open_source(path: &Path) -> Result<Connection, MigrateError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags)?;
    conn.pragma_update(None, "query_only", true)?;
    Ok(conn)
}

/// The schema version of the target, `None` when it has none.
fn target_version(tx: &mut postgres::Transaction<'_>) -> Result<Option<usize>, MigrateError> {
    let row = tx.query_one("SELECT to_regclass('schema_version') IS NOT NULL", &[])?;
    if !row.try_get::<_, bool>(0)? {
        return Ok(None);
    }
    let row = tx.query_opt("SELECT version FROM schema_version", &[])?;
    match row {
        Some(row) => Ok(Some(row.try_get::<_, i64>(0)? as usize)),
        None => Ok(Some(0)),
    }
}

fn count(tx: &mut postgres::Transaction<'_>, table: &str) -> Result<i64, MigrateError> {
    let row = tx.query_one(&format!("SELECT COUNT(*) FROM {table}"), &[])?;
    Ok(row.try_get(0)?)
}

/// The row count of every table of the target.
fn counts(tx: &mut postgres::Transaction<'_>) -> Result<Vec<(String, i64)>, MigrateError> {
    TABLES
        .iter()
        .map(|t| Ok((t.name.to_string(), count(tx, t.name)?)))
        .collect()
}

/// Copies every row of `table`, in rowid order (so a message comes after the one it
/// answers), with its explicit column list. Each value is read as the type the target's
/// column has; a value of another type is an error, never converted.
fn copy(
    source: &Connection,
    tx: &mut postgres::Transaction<'_>,
    table: &Table,
) -> Result<i64, MigrateError> {
    let columns = table.columns.join(", ");
    let placeholders: Vec<String> = (1..=table.columns.len()).map(|i| format!("${i}")).collect();
    let insert = tx.prepare(&format!(
        "INSERT INTO {} ({columns}) VALUES ({})",
        table.name,
        placeholders.join(", ")
    ))?;
    let types = insert.params().to_vec();
    let mut select = source.prepare(&format!(
        "SELECT {columns} FROM {} ORDER BY rowid",
        table.name
    ))?;
    let mut rows = select.query([])?;
    let mut copied = 0;
    while let Some(row) = rows.next()? {
        let mut values: Vec<Box<dyn ToSql + Sync>> = Vec::with_capacity(types.len());
        for (i, ty) in types.iter().enumerate() {
            values.push(cell(row, i, ty)?);
        }
        let params: Vec<&(dyn ToSql + Sync)> = values.iter().map(|v| v.as_ref()).collect();
        tx.execute(&insert, &params)?;
        copied += 1;
    }
    Ok(copied)
}

/// Column `i` of `row`, read as the target's type `ty` (the schema has only these three).
fn cell(
    row: &rusqlite::Row<'_>,
    i: usize,
    ty: &Type,
) -> Result<Box<dyn ToSql + Sync>, MigrateError> {
    Ok(match *ty {
        Type::INT8 => Box::new(row.get::<_, Option<i64>>(i)?),
        Type::TEXT => Box::new(row.get::<_, Option<String>>(i)?),
        Type::BYTEA => Box::new(row.get::<_, Option<Vec<u8>>>(i)?),
        _ => {
            return Err(MigrateError::Store(StoreError::Unsupported(
                "migrate-db: a column type other than bigint, text or bytea",
            )));
        }
    })
}

#[cfg(test)]
mod tests;
