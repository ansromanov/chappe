//! A lost connection and a panicking job, against a PostgreSQL server (see `server.rs` for
//! `CHAPPE_TEST_POSTGRES_URL`): one call fails, the next one runs on a new connection that
//! holds the lock again, and nothing half done is committed.

use std::time::{Duration, Instant};

use postgres::Client;

use super::super::{OnClient, Postgres, StoreError};
use super::server::TestDb;
use crate::storage::RegistryStore;
use crate::storage::schema::MIGRATIONS;
use crate::store::{Result, TokenEntry};

fn token(name: &str) -> TokenEntry {
    TokenEntry {
        name: name.into(),
        machine: "host-a".into(),
        tool: "claude".into(),
        hash: [name.len() as u8; 32],
    }
}

fn names(pg: &Postgres) -> Vec<String> {
    let mut names: Vec<_> = pg
        .stored_tokens()
        .unwrap()
        .into_iter()
        .map(|t| t.name)
        .collect();
    names.sort();
    names
}

/// Ends the bus's server process for this test's database, as an administrator or a failover
/// would, and waits until it is gone.
fn kill_bus(c: &mut Client) {
    let rows = c
        .query(
            "SELECT pg_terminate_backend(pid, 5000) FROM pg_stat_activity
             WHERE datname = current_database() AND application_name = 'chappe-bus'
               AND pid <> pg_backend_pid()",
            &[],
        )
        .unwrap();
    assert!(!rows.is_empty(), "the bus has a connection to kill");
    assert!(rows.iter().all(|r| r.get::<_, bool>(0)), "terminated");
}

fn backend_pid(pg: &Postgres) -> i32 {
    pg.conn()
        .call(|c| Ok(c.query_one("SELECT pg_backend_pid()", &[])?.get(0)))
        .unwrap()
}

/// `f` until it succeeds, for at most 15 seconds (the reconnect backs off meanwhile).
fn eventually<R>(mut f: impl FnMut() -> Result<R>) -> R {
    let start = Instant::now();
    loop {
        match f() {
            Ok(out) => return out,
            Err(e) if start.elapsed() < Duration::from_secs(15) => {
                let _ = e;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => panic!("still failing: {e}"),
        }
    }
}

#[test]
fn a_lost_connection_fails_one_call_and_the_next_one_reconnects() {
    let Some(db) = TestDb::new() else { return };
    let pg = db.open().unwrap();
    pg.replace_token(&token("before"), 1).unwrap();
    let old = backend_pid(&pg);

    kill_bus(&mut db.client());
    let err = pg
        .stored_tokens()
        .expect_err("the call on the lost connection fails");
    assert!(matches!(err, StoreError::Postgres(_)), "{err:?}");

    assert_eq!(
        names(&pg),
        ["before"],
        "the next call reconnects; the data is intact"
    );
    assert_ne!(backend_pid(&pg), old, "a new connection");
    assert_eq!(pg.schema_version().unwrap(), MIGRATIONS.len());
    pg.replace_token(&token("after"), 2).unwrap();
    assert_eq!(names(&pg), ["after", "before"]);
    let second = db.open().err().unwrap();
    assert!(
        matches!(second, StoreError::PostgresLocked),
        "the new connection holds the lock again: {second:?}"
    );
}

#[test]
fn a_lock_taken_meanwhile_fails_calls_until_it_is_free_again() {
    let Some(db) = TestDb::new() else { return };
    let first = db.open().unwrap();
    kill_bus(&mut db.client());
    let second = eventually(|| db.open());
    assert!(first.ping().is_err(), "the lost connection");

    let err = first.replace_token(&token("unlocked"), 1).err().unwrap();
    assert!(matches!(err, StoreError::PostgresLocked), "{err:?}");
    assert!(
        names(&second).is_empty(),
        "nothing ran without the lock: {:?}",
        names(&second)
    );
    let again = first.ping().err().unwrap();
    assert!(
        matches!(
            again,
            StoreError::PostgresLocked | StoreError::PostgresConnect(_)
        ),
        "still refused, or waiting before the next try: {again:?}"
    );

    drop(second);
    eventually(|| first.ping());
    first.replace_token(&token("locked"), 2).unwrap();
    assert_eq!(names(&first), ["locked"]);
    assert!(matches!(db.open(), Err(StoreError::PostgresLocked)));
}

#[test]
fn a_panicking_job_fails_its_call_and_the_connection_lives_on() {
    let Some(db) = TestDb::new() else { return };
    let pg = db.open().unwrap();
    let pid = backend_pid(&pg);

    let err = pg
        .conn()
        .call(|_| -> Result<()> { panic!("a made-up bug") })
        .err()
        .unwrap();
    assert!(err.to_string().contains("panicked"), "{err}");

    let err = pg
        .in_tx(|c| -> Result<()> {
            c.execute(
                "INSERT INTO tokens (name, machine, tool, token_hash, created_at)
                 VALUES ('half', 'host-a', 'claude', $1, 1)",
                &[&vec![1u8; 32]],
            )?;
            panic!("a made-up bug in a transaction")
        })
        .err()
        .unwrap();
    assert!(err.to_string().contains("panicked"), "{err}");

    assert_eq!(backend_pid(&pg), pid, "the same connection");
    pg.replace_token(&token("whole"), 1).unwrap();
    let mut other = db.client();
    let seen: Vec<String> = other
        .query("SELECT name FROM tokens", &[])
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(
        seen,
        ["whole"],
        "the half transaction is rolled back and the next write is committed"
    );
}

#[test]
fn atomic_cut_midway_commits_nothing() {
    let Some(db) = TestDb::new() else { return };
    let pg = db.open().unwrap();
    let mut other = db.client();

    let out = pg.atomic(|tx| {
        tx.replace_token(&token("first"), 1)?;
        kill_bus(&mut other);
        assert!(tx.replace_token(&token("second"), 2).is_err(), "lost");
        // A careless caller that goes on: what follows must not run outside the
        // transaction on a new connection, nor be committed.
        assert!(
            tx.replace_token(&token("third"), 3).is_err(),
            "not on a new connection"
        );
        Ok(())
    });
    let err = out.expect_err("the commit fails");
    assert!(err.to_string().contains("transaction"), "{err}");

    assert!(
        eventually(|| pg.stored_tokens()).is_empty(),
        "nothing committed"
    );
    pg.atomic(|tx| tx.replace_token(&token("next"), 4)).unwrap();
    assert_eq!(names(&pg), ["next"], "the next transaction works");
}
