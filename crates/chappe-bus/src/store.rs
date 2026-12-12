//! The store: access tokens and the glue over `storage`, which owns the connection, the schema and its migrations.
//! Projects, topics and messages are in `chat.rs`, sessions in `registry.rs`.
//!
//! One connection behind a mutex. The queries are tiny and the service has
//! one replica, so a blocking call inside a handler costs microseconds.

use std::fmt;
use std::path::Path;
use std::sync::MutexGuard;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

#[cfg(test)]
use crate::storage::MIGRATIONS;
use crate::storage::{ForgeStore, MessageStore, RegistryStore, Sqlite, StoredToken, WakeStore};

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
    /// How long without a message makes a project quiet on the page (`CHAPPE_QUIET_DAYS`).
    quiet_after_secs: i64,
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
            quiet_after_secs: crate::nav_view::DEFAULT_QUIET_AFTER_SECS,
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
        self.atomic(|tx| {
            for tool in dropped_steward_tools(tx.live_steward_tools()?, tools) {
                tx.end_stewards_of_tool(&tool, now)?;
            }
            Ok(())
        })?;
        self.steward_tools = tools.to_vec();
        Ok(())
    }

    /// Sets how long without a message makes a project quiet, and a session inactive, on the page.
    pub fn set_quiet_after(&mut self, secs: i64) {
        self.quiet_after_secs = secs;
    }

    pub fn quiet_after_secs(&self) -> i64 {
        self.quiet_after_secs
    }

    /// Whether tokens of `tool` may register a steward session.
    pub fn is_steward_tool(&self, tool: &str) -> bool {
        self.steward_tools.iter().any(|t| t == tool)
    }

    /// Sessions and tokens, each call its own transaction. Like `conn()`, it locks the
    /// connection: calling it inside `atomic` deadlocks; use the `Tx` the closure gets.
    pub(crate) fn registry(&self) -> &dyn RegistryStore {
        &self.db
    }

    /// Wakes, hosts, waiters and processes, each call its own transaction. Like
    /// `registry`, calling it inside `atomic` deadlocks; use the `Tx` the closure gets.
    pub(crate) fn wakes(&self) -> &dyn WakeStore {
        &self.db
    }

    /// Projects, topics, messages and their queues, each call its own transaction. Like
    /// `registry`, calling it inside `atomic` deadlocks; use the `Tx` the closure gets.
    pub(crate) fn messages(&self) -> &dyn MessageStore {
        &self.db
    }

    /// The forge's ledgers, each call its own transaction. Like `registry`, calling it
    /// inside `atomic` deadlocks; use the `Tx` the closure gets.
    pub(crate) fn forge(&self) -> &dyn ForgeStore {
        &self.db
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
        let ts = now();
        self.atomic(|tx| {
            let plan = plan_tokens(&tx.stored_tokens()?, entries);
            for entry in &plan.replace {
                tx.replace_token(entry, ts)?;
            }
            for name in &plan.remove {
                // A steward session lives as long as its token: it ends with it.
                tx.remove_token(name, ts)?;
            }
            Ok(plan.sync)
        })
    }

    /// Who owns this token hash, if anyone. Notes the use.
    pub fn authenticate(&self, hash: &[u8; 32]) -> Result<Option<Agent>> {
        self.atomic(|tx| {
            let Some((name, agent)) = tx.token_owner(hash)? else {
                return Ok(None);
            };
            let ts = now();
            tx.touch_token(&name, ts, ts - LAST_USED_GRANULARITY_SECS)?;
            Ok(Some(agent))
        })
    }
}

/// What [`Store::sync_tokens`] changes, in order.
#[derive(Debug)]
struct TokenPlan<'a> {
    /// Stored in this order; storing one drops any other name holding its hash.
    replace: Vec<&'a TokenEntry>,
    /// Names that are gone.
    remove: Vec<String>,
    sync: TokenSync,
}

/// Compares `entries` with what is stored. Storing an entry frees its hash from any other
/// name first, so the plan follows the stored list as it changes on the way.
fn plan_tokens<'a>(stored: &[StoredToken], entries: &'a [TokenEntry]) -> TokenPlan<'a> {
    let mut hashes: Vec<(String, Vec<u8>)> = stored
        .iter()
        .map(|t| (t.name.clone(), t.hash.clone()))
        .collect();
    let mut plan = TokenPlan {
        replace: Vec::new(),
        remove: Vec::new(),
        sync: TokenSync::default(),
    };
    for e in entries {
        match hashes.iter().find(|(name, _)| *name == e.name) {
            Some((_, h)) if *h == e.hash => continue,
            Some(_) => plan.sync.rotated += 1,
            None => plan.sync.added += 1,
        }
        hashes.retain(|(name, h)| *name == e.name || *h != e.hash);
        match hashes.iter_mut().find(|(name, _)| *name == e.name) {
            Some((_, h)) => *h = e.hash.to_vec(),
            None => hashes.push((e.name.clone(), e.hash.to_vec())),
        }
        plan.replace.push(e);
    }
    for (name, _) in hashes {
        if !entries.iter().any(|e| e.name == name) {
            plan.remove.push(name);
            plan.sync.removed += 1;
        }
    }
    plan
}

/// The tools of live steward sessions (`present`) that are not `listed` any more.
fn dropped_steward_tools(present: Vec<String>, listed: &[String]) -> Vec<String> {
    present
        .into_iter()
        .filter(|t| !listed.contains(t))
        .collect()
}

#[cfg(test)]
mod tests;
