use super::{BEFORE_POSTGRES, MIGRATIONS, POSTGRES_FROM};
use crate::storage::Sqlite;

/// `sqlite_master` of a new database, as text: one block per table and index.
fn sqlite_master() -> String {
    let db = Sqlite::open_in_memory().unwrap();
    let conn = db.conn();
    let mut stmt = conn
        .prepare("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name")
        .unwrap();
    stmt.query_map([], |r| {
        Ok(format!(
            "{} {} {}\n{}\n",
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?.unwrap_or_default()
        ))
    })
    .unwrap()
    .map(|r| r.unwrap())
    .collect::<Vec<_>>()
    .join("\n")
}

/// The SQLite schema is exactly what the steps built before they were paired with PostgreSQL
/// DDL: the golden file was written from the code before that change.
#[test]
fn the_sqlite_schema_is_unchanged() {
    // A Windows checkout may turn the golden file's line ends into CRLF.
    let golden = include_str!("tests/sqlite_master.golden").replace("\r\n", "\n");
    assert_eq!(sqlite_master(), golden);
}

#[test]
fn every_step_has_sqlite_ddl() {
    for (i, step) in MIGRATIONS.iter().enumerate() {
        assert!(!step.sqlite.trim().is_empty(), "step {}", i + 1);
    }
}

/// Only the steps that shipped before the PostgreSQL backend may leave its side empty; from
/// the baseline on, every step carries PostgreSQL DDL.
#[test]
fn every_step_from_the_baseline_has_postgres_ddl() {
    for (i, step) in MIGRATIONS.iter().enumerate() {
        if i < POSTGRES_FROM {
            assert_eq!(step.postgres, BEFORE_POSTGRES, "step {}", i + 1);
        } else {
            assert!(!step.postgres.trim().is_empty(), "step {}", i + 1);
        }
    }
}
