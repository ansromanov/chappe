//! The store: access tokens and the glue over `storage`, which owns the connection, the schema and its migrations.
//! Projects, topics and messages are in `chat.rs`, sessions in `registry.rs`.
//!
//! One connection behind a mutex. The queries are tiny and the service has
//! one replica, so a blocking call inside a handler costs microseconds.

use std::fmt;
use std::path::Path;
use std::sync::MutexGuard;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};

#[cfg(test)]
use crate::storage::MIGRATIONS;
use crate::storage::Sqlite;

use crate::message::Invalid;

/// `last_used_at` is refreshed at most this often, so polling does not write.
const LAST_USED_GRANULARITY_SECS: i64 = 60;

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    Invalid(Invalid),
    NoSuchProject,
    NoSuchTopic,
    TopicExists,
    /// Too many topics created lately, or in the project.
    TopicLimit(&'static str),
    /// The file was written by a newer version of the service.
    NewerSchema {
        found: usize,
        known: usize,
    },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Sqlite(e) => write!(f, "database error: {e}"),
            StoreError::Invalid(e) => write!(f, "{e}"),
            StoreError::NoSuchProject => f.write_str("no such project"),
            StoreError::NoSuchTopic => f.write_str("no such topic"),
            StoreError::TopicExists => f.write_str("such a topic already exists"),
            StoreError::TopicLimit(why) => f.write_str(why),
            StoreError::NewerSchema { found, known } => {
                write!(
                    f,
                    "database schema v{found} is newer than this build (v{known})"
                )
            }
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        StoreError::Sqlite(e)
    }
}

impl From<Invalid> for StoreError {
    fn from(e: Invalid) -> Self {
        StoreError::Invalid(e)
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// A token as the service keeps it: the hash, never the token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenEntry {
    pub name: String,
    pub machine: String,
    pub tool: String,
    pub hash: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub machine: String,
    pub tool: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TokenSync {
    pub added: usize,
    pub rotated: usize,
    pub removed: usize,
}

pub struct Store {
    db: Sqlite,
    /// Tools whose tokens may register a `steward` session (`CHAPPE_STEWARD_TOOLS`).
    steward_tools: Vec<String>,
    /// What is counted in the process (see `metrics.rs`).
    metrics: std::sync::Arc<crate::metrics::Metrics>,
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        Ok(Store::with(Sqlite::open(path)?))
    }

    pub fn open_in_memory() -> Result<Store> {
        Ok(Store::with(Sqlite::open_in_memory()?))
    }

    fn with(db: Sqlite) -> Store {
        Store {
            db,
            steward_tools: Vec::new(),
            metrics: std::sync::Arc::new(crate::metrics::Metrics::new()),
        }
    }

    /// Runs `f` as one transaction over every area; it commits when `f` returns `Ok`.
    pub fn atomic<R>(&self, f: impl FnOnce(&mut dyn crate::storage::Tx) -> Result<R>) -> Result<R> {
        self.db.atomic(f)
    }

    pub fn metrics(&self) -> &std::sync::Arc<crate::metrics::Metrics> {
        &self.metrics
    }

    /// Sets the tools that may register a steward. Steward sessions of a tool that
    /// is no longer listed end now.
    pub fn set_steward_tools(&mut self, tools: &[String], now: i64) -> Result<()> {
        {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            let mut stmt = tx.prepare(
                "SELECT DISTINCT tool FROM sessions WHERE steward = 1 AND left_at IS NULL",
            )?;
            let present: Vec<String> = stmt
                .query_map([], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?;
            drop(stmt);
            for tool in present.iter().filter(|t| !tools.contains(t)) {
                tx.execute(
                    "UPDATE sessions SET left_at = ?2 WHERE steward = 1 AND left_at IS NULL AND tool = ?1",
                    params![tool, now],
                )?;
            }
            tx.commit()?;
        }
        self.steward_tools = tools.to_vec();
        Ok(())
    }

    /// Whether tokens of `tool` may register a steward session.
    pub fn is_steward_tool(&self, tool: &str) -> bool {
        self.steward_tools.iter().any(|t| t == tool)
    }

    /// The raw connection. Transitional: each area moves behind a storage trait and
    /// stops using it; the last such change removes it.
    pub(crate) fn conn(&self) -> MutexGuard<'_, Connection> {
        self.db.conn()
    }

    pub fn schema_version(&self) -> Result<usize> {
        self.db.schema_version()
    }

    /// Cheap liveness check for the health endpoint.
    pub fn ping(&self) -> Result<()> {
        self.db.ping()
    }

    /// Writes a consistent copy of the database to `dest`, which must not exist.
    pub fn backup_to(&self, dest: &Path) -> Result<()> {
        self.db.backup_to(dest)
    }

    /// Makes the table equal to `entries`: adds new names, replaces the hash of
    /// a name whose token changed, removes names that are gone.
    pub fn sync_tokens(&self, entries: &[TokenEntry]) -> Result<TokenSync> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let mut sync = TokenSync::default();
        let ts = now();
        {
            let mut existing = tx.prepare("SELECT token_hash FROM tokens WHERE name = ?1")?;
            let mut upsert = tx.prepare(
                "INSERT INTO tokens (name, machine, tool, token_hash, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (name) DO UPDATE SET
                     machine = excluded.machine, tool = excluded.tool,
                     token_hash = excluded.token_hash, created_at = excluded.created_at",
            )?;
            for e in entries {
                let old: Option<Vec<u8>> =
                    existing.query_row([&e.name], |r| r.get(0)).optional()?;
                match old {
                    Some(h) if h == e.hash => continue,
                    Some(_) => sync.rotated += 1,
                    None => sync.added += 1,
                }
                // A rotated token may collide with another name's old hash
                // until that name is processed, so free the hash first.
                tx.execute(
                    "DELETE FROM tokens WHERE token_hash = ?1 AND name <> ?2",
                    params![e.hash.as_slice(), e.name],
                )?;
                upsert.execute(params![e.name, e.machine, e.tool, e.hash.as_slice(), ts])?;
            }
        }
        let keep: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        let current: Vec<String> = {
            let mut stmt = tx.prepare("SELECT name FROM tokens")?;
            stmt.query_map([], |r| r.get(0))?
                .collect::<std::result::Result<_, _>>()?
        };
        for name in current.iter().filter(|n| !keep.contains(&n.as_str())) {
            // A steward session lives as long as its token: it ends with it.
            tx.execute(
                "UPDATE sessions SET left_at = ?2 WHERE steward = 1 AND left_at IS NULL
                   AND (machine, tool) = (SELECT machine, tool FROM tokens WHERE name = ?1)",
                params![name, ts],
            )?;
            tx.execute("DELETE FROM tokens WHERE name = ?1", [name])?;
            sync.removed += 1;
        }
        tx.commit()?;
        Ok(sync)
    }

    /// Who owns this token hash, if anyone. Notes the use.
    pub fn authenticate(&self, hash: &[u8; 32]) -> Result<Option<Agent>> {
        let conn = self.conn();
        let found = conn
            .query_row(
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
            .optional()?;
        let Some((name, agent)) = found else {
            return Ok(None);
        };
        let ts = now();
        conn.execute(
            "UPDATE tokens SET last_used_at = ?2
             WHERE name = ?1 AND (last_used_at IS NULL OR last_used_at <= ?3)",
            params![name, ts, ts - LAST_USED_GRANULARITY_SECS],
        )?;
        Ok(Some(agent))
    }
}

#[cfg(test)]
mod tests;
