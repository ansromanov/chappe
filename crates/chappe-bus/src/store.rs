//! The store: access tokens and the glue over `storage`, which owns the connection, the schema and its migrations.
//! Projects, topics and messages are in `chat.rs`, sessions in `registry.rs`.
//!
//! One connection behind a mutex. The queries are tiny and the service has
//! one replica, so a blocking call inside a handler costs microseconds.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, RwLock};

use crate::policy::Policy;
use std::path::Path;
#[cfg(test)]
use std::sync::MutexGuard;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(test)]
#[allow(
    clippy::disallowed_types,
    reason = "test-only raw connection (ADR 0004)"
)]
use rusqlite::Connection;

use crate::config::Database;
#[cfg(test)]
use crate::storage::MIGRATIONS;
use crate::storage::{
    Engine, ForgeStore, HostStore, MessageStore, Postgres, RegistryStore, Sqlite, StoredToken,
    TaskStore, WakeStore,
};
pub use crate::storage::{Result, StoreError};

/// `last_used_at` is refreshed at most this often, so polling does not write.
const LAST_USED_GRANULARITY_SECS: i64 = 60;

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
    db: Engine,
    /// Tools whose tokens may register a `steward` session (`CHAPPE_STEWARD_TOOLS`).
    steward_tools: Vec<String>,
    test_projects: crate::dash::TestProjects,
    language: crate::dash::Language,
    /// What is counted in the process (see `metrics.rs`).
    metrics: std::sync::Arc<crate::metrics::Metrics>,
    /// How long without a message makes a project quiet on the page (`CHAPPE_QUIET_DAYS`).
    quiet_after_secs: i64,
    /// Machines the Hosts page lists even when none has joined (`CHAPPE_EXPECTED_MACHINES`).
    expected_machines: Vec<String>,
    /// `CHAPPE_REPOSITORIES`.
    repositories_mode: crate::repos::Mode,
    /// The coordination policy in force ([`Store::set_policy`]).
    policy: RwLock<Arc<Policy>>,
    /// Per machine, the version of the client that last registered there. Not stored: it is
    /// told again with the next registration.
    client_versions: Mutex<BTreeMap<String, String>>,
    /// The subagents at work, per session (see `subagents.rs`).
    pub(crate) subagents: crate::subagents::Subagents,
    /// Pages a coordination request changed, until the next sweep takes them.
    changed: Mutex<std::collections::BTreeSet<String>>,
    /// The switch and prices of the usage statistics ([`Store::set_usage`]).
    pub(crate) usage: RwLock<crate::usage::facade::UsageSettings>,
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

impl Store {
    /// Opens the database `CHAPPE_DB` names: a SQLite file, or PostgreSQL.
    pub fn open_db(db: &Database) -> Result<Store> {
        match db {
            Database::Sqlite(path) => Store::open(path),
            Database::Postgres(url) => {
                Ok(Store::with(Engine::Postgres(Postgres::open(url.expose())?)))
            }
        }
    }

    pub fn open(path: &Path) -> Result<Store> {
        Ok(Store::with(Engine::Sqlite(Sqlite::open(path)?)))
    }

    pub fn open_in_memory() -> Result<Store> {
        Ok(Store::with(Engine::Sqlite(Sqlite::open_in_memory()?)))
    }

    fn with(db: Engine) -> Store {
        Store {
            db,
            steward_tools: Vec::new(),
            test_projects: Default::default(),
            language: Default::default(),
            metrics: std::sync::Arc::new(crate::metrics::Metrics::new()),
            quiet_after_secs: crate::nav_view::DEFAULT_QUIET_AFTER_SECS,
            expected_machines: Vec::new(),
            repositories_mode: crate::repos::Mode::default(),
            policy: RwLock::default(),
            client_versions: Mutex::default(),
            subagents: Default::default(),
            changed: Mutex::default(),
            usage: RwLock::default(),
        }
    }

    /// Runs `f` as one transaction over every area; it commits when `f` returns `Ok`.
    pub fn atomic<R>(&self, f: impl FnOnce(&mut dyn crate::storage::Tx) -> Result<R>) -> Result<R> {
        self.db.atomic(f)
    }

    /// [`Store::atomic`] that takes the write lock at once on SQLite; for reading, then writing.
    pub(crate) fn atomic_write<R>(
        &self,
        f: impl FnOnce(&mut dyn crate::storage::Tx) -> Result<R>,
    ) -> Result<R> {
        self.db.atomic_write(f)
    }

    pub fn metrics(&self) -> &std::sync::Arc<crate::metrics::Metrics> {
        &self.metrics
    }

    /// Sets the tools that may register a steward. Steward sessions of a tool that
    /// is no longer listed end now.
    pub fn set_steward_tools(&mut self, tools: &[String], now: i64) -> Result<()> {
        let ended = self.atomic(|tx| {
            let mut ended = Vec::new();
            for tool in dropped_steward_tools(tx.live_steward_tools()?, tools) {
                ended.extend(
                    tx.live_sessions(
                        crate::registry::Filter {
                            include_stewards: true,
                            ..Default::default()
                        },
                        now,
                    )?
                    .into_iter()
                    .filter(|s| s.steward && s.left_at.is_none() && s.tool == tool),
                );
                tx.end_stewards_of_tool(&tool, now)?;
            }
            Ok(ended)
        })?;
        for session in &ended {
            self.session_ended(session, "steward_removed");
        }
        self.steward_tools = tools.to_vec();
        Ok(())
    }

    /// Sets how long without a message makes a project quiet, and a session inactive, on the page.
    /// The coordination policy in force.
    pub fn policy(&self) -> Arc<Policy> {
        self.policy
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Takes `policy` into force, from the next request on; the files of the repositories
    /// stay.
    pub fn set_policy(&self, policy: Policy) {
        let repositories = self.policy().repositories().clone();
        self.put_policy(policy.with_repositories(repositories));
    }

    /// Whether repositories without a file are taken; takes effect with the next
    /// [`Store::reload_repositories`].
    pub fn set_repositories_mode(&mut self, mode: crate::repos::Mode) {
        self.repositories_mode = mode;
    }

    pub(crate) fn repositories_mode(&self) -> crate::repos::Mode {
        self.repositories_mode
    }

    pub(crate) fn put_policy(&self, policy: Policy) {
        *self
            .policy
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Arc::new(policy);
    }

    /// Keeps pages to refresh for [`Store::take_changed`].
    pub(crate) fn keep_changed(&self, pages: impl IntoIterator<Item = String>) {
        self.changed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(pages);
    }

    pub(crate) fn take_changed(&self) -> std::collections::BTreeSet<String> {
        std::mem::take(
            &mut *self
                .changed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        )
    }

    /// Notes the version of the client on `machine`.
    pub fn note_client_version(&self, machine: &str, version: &str) {
        let version: String = version.chars().take(32).collect();
        self.client_versions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(machine.to_string(), version);
    }

    /// Per machine, the version of its client.
    pub fn client_versions(&self) -> BTreeMap<String, String> {
        self.client_versions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The projects the pages leave out as tests, and the language of the pages.
    pub fn set_dashboard(
        &mut self,
        tests: crate::dash::TestProjects,
        language: crate::dash::Language,
    ) {
        self.test_projects = tests;
        self.language = language;
    }

    pub fn test_projects(&self) -> &crate::dash::TestProjects {
        &self.test_projects
    }

    pub fn language(&self) -> crate::dash::Language {
        self.language
    }

    pub fn set_quiet_after(&mut self, secs: i64) {
        self.quiet_after_secs = secs;
    }

    /// Sets the machines the Hosts page lists as never joined when nothing is known of them.
    pub fn set_expected_machines(&mut self, machines: &[String]) {
        self.expected_machines = machines.to_vec();
    }

    pub fn expected_machines(&self) -> &[String] {
        &self.expected_machines
    }

    pub fn quiet_after_secs(&self) -> i64 {
        self.quiet_after_secs
    }

    /// Whether tokens of `tool` may register a steward session.
    pub fn is_steward_tool(&self, tool: &str) -> bool {
        self.steward_tools.iter().any(|t| t == tool)
    }

    /// Sessions and tokens, each call its own transaction. It locks the
    /// connection: calling it inside `atomic` deadlocks; use the `Tx` the closure gets.
    pub(crate) fn registry(&self) -> &dyn RegistryStore {
        self.db.areas()
    }

    /// Wakes, hosts, waiters and processes, each call its own transaction. Like
    /// `registry`, calling it inside `atomic` deadlocks; use the `Tx` the closure gets.
    pub(crate) fn wakes(&self) -> &dyn WakeStore {
        self.db.areas()
    }

    /// Host reports and the facts of the Hosts page, each call its own transaction. Like
    /// `registry`, calling it inside `atomic` deadlocks; use the `Tx` the closure gets.
    pub(crate) fn host_area(&self) -> &dyn HostStore {
        self.db.areas()
    }

    /// The task cache (ADR 0002), each call its own transaction. Like `registry`, calling it
    /// inside `atomic` deadlocks; use the `Tx` the closure gets.
    pub(crate) fn task_area(&self) -> &dyn TaskStore {
        self.db.areas()
    }

    /// Projects, topics, messages and their queues, each call its own transaction. Like
    /// `registry`, calling it inside `atomic` deadlocks; use the `Tx` the closure gets.
    pub(crate) fn messages(&self) -> &dyn MessageStore {
        self.db.areas()
    }

    /// The forge's ledgers, each call its own transaction. Like `registry`, calling it
    /// inside `atomic` deadlocks; use the `Tx` the closure gets.
    pub(crate) fn forge(&self) -> &dyn ForgeStore {
        self.db.areas()
    }

    /// The raw connection, for the existing tests that seed or read rows directly.
    /// Production code goes through the storage traits.
    #[cfg(test)]
    #[allow(
        clippy::disallowed_types,
        reason = "test-only raw connection (ADR 0004)"
    )]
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
#[allow(
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "tests seed and read rows directly (ADR 0004)"
)]
mod tests;
