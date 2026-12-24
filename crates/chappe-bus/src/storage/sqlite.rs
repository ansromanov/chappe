//! The SQLite backend: one connection behind a mutex. The queries are tiny and the
//! service has one replica, so a blocking call inside a handler costs microseconds.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use rusqlite::Connection;

use super::Tx;
use super::schema::MIGRATIONS;
use crate::store::{Result, StoreError};

mod activity;
pub(crate) mod approval;
mod coord;
mod dash;
mod forge;
mod host;
mod message;
mod notification;
mod pull;
pub(crate) mod registry;
mod retention;
mod stats;
mod task;
mod usage;
mod wake;

pub struct Sqlite {
    conn: Mutex<Connection>,
}

/// The transaction handle: the open transaction as a connection.
pub struct SqliteTx<'a> {
    conn: &'a Connection,
}

impl Tx for SqliteTx<'_> {}

/// Outside `atomic`, each method is its own transaction.
impl Tx for Sqlite {}

/// Where the SQL of an area runs: the store's connection, or an open transaction.
/// The area traits are implemented once over it, for both.
pub(crate) trait OnConn {
    /// Runs one statement (or several that need no transaction of their own).
    fn on<R>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> Result<R>;
    /// Runs several statements as one transaction (inside `atomic`, the open one).
    fn in_tx<R>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> Result<R>;
}

impl OnConn for Sqlite {
    fn on<R>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> Result<R> {
        Ok(f(&self.conn())?)
    }
    fn in_tx<R>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> Result<R> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }
}

impl OnConn for SqliteTx<'_> {
    fn on<R>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> Result<R> {
        Ok(f(self.conn)?)
    }
    fn in_tx<R>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> Result<R> {
        Ok(f(self.conn)?)
    }
}

impl Sqlite {
    pub fn open(path: &Path) -> Result<Sqlite> {
        Sqlite::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Sqlite> {
        Sqlite::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Sqlite> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.busy_timeout(Duration::from_secs(5))?;
        migrate(&mut conn)?;
        Ok(Sqlite {
            conn: Mutex::new(conn),
        })
    }

    /// The raw connection, under the mutex. Outside `storage`, only tests use it (see
    /// `Store::conn`).
    pub(crate) fn conn(&self) -> MutexGuard<'_, Connection> {
        // A poisoned lock only means a handler panicked; the data is intact.
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `f` in one transaction; commits when it returns `Ok`, rolls back otherwise.
    /// The connection mutex is held meanwhile, so `f` must use only the `Tx` it is given:
    /// calling a `Store` method from inside deadlocks.
    pub fn atomic<R>(&self, f: impl FnOnce(&mut dyn Tx) -> Result<R>) -> Result<R> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let out = f(&mut SqliteTx { conn: &tx })?;
        tx.commit()?;
        Ok(out)
    }

    /// [`Sqlite::atomic`] with `BEGIN IMMEDIATE`.
    pub fn atomic_write<R>(&self, f: impl FnOnce(&mut dyn Tx) -> Result<R>) -> Result<R> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let out = f(&mut SqliteTx { conn: &tx })?;
        tx.commit()?;
        Ok(out)
    }

    pub fn schema_version(&self) -> Result<usize> {
        Ok(schema_version(&self.conn())?)
    }

    /// Cheap liveness check for the health endpoint.
    pub fn ping(&self) -> Result<()> {
        self.conn().query_row("SELECT 1", [], |_| Ok(()))?;
        Ok(())
    }

    /// Writes a consistent copy of the database to `dest`, which must not exist.
    pub fn backup_to(&self, dest: &Path) -> Result<()> {
        let dest = dest.to_string_lossy().into_owned();
        self.conn().execute("VACUUM INTO ?1", [dest])?;
        Ok(())
    }
}

fn schema_version(conn: &Connection) -> rusqlite::Result<usize> {
    conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
        .map(|v| v as usize)
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let found = schema_version(conn)?;
    if found > MIGRATIONS.len() {
        return Err(StoreError::NewerSchema {
            found,
            known: MIGRATIONS.len(),
        });
    }
    for (i, step) in MIGRATIONS.iter().enumerate().skip(found) {
        let tx = conn.transaction()?;
        tx.execute_batch(step.sqlite)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}
