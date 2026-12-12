//! The clippy guard's canary for `chappe-bus` (see `scripts/clippy-guard-canary.sh`): it
//! names every database path that `clippy.toml` disallows, outside the storage adapters.
//! It is never part of the build; the script copies it into a throwaway copy of the
//! workspace and expects clippy to reject each path.
#![allow(dead_code, unused_imports, unused_variables)]

use postgres::GenericClient;
use postgres::types::{FromSql, ToSql, Type};
use rusqlite::OptionalExtension;
use tokio_postgres_rustls::MakeRustlsConnect;

#[allow(clippy::too_many_arguments)]
fn sqlite_types(
    _: &rusqlite::Connection,
    _: &rusqlite::Transaction<'_>,
    _: &rusqlite::Savepoint<'_>,
    _: &rusqlite::Statement<'_>,
    _: &rusqlite::CachedStatement<'_>,
    _: &rusqlite::Row<'_>,
    _: &rusqlite::Rows<'_>,
) {
}

fn sqlite_calls(conn: &rusqlite::Connection) -> rusqlite::Result<Option<i64>> {
    let _ = rusqlite::params_from_iter([1_i64]);
    conn.execute("SELECT :a", rusqlite::named_params! { ":a": 1_i64 })?;
    conn.query_row("SELECT ?1", rusqlite::params![1_i64], |r| r.get(0))
        .optional()
}

#[allow(clippy::too_many_arguments)]
fn postgres_types(
    _: &postgres::Client,
    _: &postgres::Config,
    _: &postgres::Transaction<'_>,
    _: &postgres::Statement,
    _: &postgres::Row,
    _: &postgres::RowIter<'_>,
    _: postgres::NoTls,
    _: &MakeRustlsConnect,
    _: &(dyn ToSql + Sync),
    _: &Type,
) {
}

fn postgres_traits<'a, C: GenericClient, T: FromSql<'a>>(_: &mut C, _: T) {}
