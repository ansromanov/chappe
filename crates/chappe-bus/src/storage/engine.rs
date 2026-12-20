//! The backend a store runs on, chosen at start by `CHAPPE_DB` (ADR 0004, decision 11).

use std::path::Path;

use super::{Postgres, Sqlite, Tx};
use crate::store::Result;

pub enum Engine {
    Sqlite(Sqlite),
    Postgres(Postgres),
}

impl Engine {
    /// Every area, each call its own transaction.
    pub fn areas(&self) -> &dyn Tx {
        match self {
            Engine::Sqlite(db) => db,
            Engine::Postgres(db) => db,
        }
    }

    /// Runs `f` in one transaction; commits when it returns `Ok`, rolls back otherwise.
    pub fn atomic<R>(&self, f: impl FnOnce(&mut dyn Tx) -> Result<R>) -> Result<R> {
        match self {
            Engine::Sqlite(db) => db.atomic(f),
            Engine::Postgres(db) => db.atomic(f),
        }
    }

    /// Like [`Engine::atomic`] for a transaction that reads and then writes: SQLite takes the
    /// write lock when it begins (waiting up to its busy timeout), not at the first write, where
    /// a writer that came in between would fail it at once.
    pub fn atomic_write<R>(&self, f: impl FnOnce(&mut dyn Tx) -> Result<R>) -> Result<R> {
        match self {
            Engine::Sqlite(db) => db.atomic_write(f),
            Engine::Postgres(db) => db.atomic(f),
        }
    }

    pub fn schema_version(&self) -> Result<usize> {
        match self {
            Engine::Sqlite(db) => db.schema_version(),
            Engine::Postgres(db) => db.schema_version(),
        }
    }

    pub fn ping(&self) -> Result<()> {
        match self {
            Engine::Sqlite(db) => db.ping(),
            Engine::Postgres(db) => db.ping(),
        }
    }

    pub fn backup_to(&self, dest: &Path) -> Result<()> {
        match self {
            Engine::Sqlite(db) => db.backup_to(dest),
            Engine::Postgres(db) => db.backup_to(dest),
        }
    }

    /// The raw SQLite connection, for the existing tests that seed or read rows directly.
    #[cfg(test)]
    #[allow(
        clippy::disallowed_types,
        reason = "test-only raw connection (ADR 0004)"
    )]
    pub(crate) fn conn(&self) -> std::sync::MutexGuard<'_, rusqlite::Connection> {
        match self {
            Engine::Sqlite(db) => db.conn(),
            Engine::Postgres(_) => panic!("Store::conn is a SQLite test helper"),
        }
    }
}
