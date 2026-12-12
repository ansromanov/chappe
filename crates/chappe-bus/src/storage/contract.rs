//! The contract suite: one set of tests, run against every backend, the fake included.
//! A test body is written once with `contract_tests!`, which instantiates it per backend.
//! Each area that moves behind a trait adds its tests in a submodule here, with a coverage
//! check: a test that fails for a trait method that no test exercises.
//!
//! PostgreSQL is the third backend: it runs when `CHAPPE_TEST_POSTGRES_URL` names a server
//! (each test gets a database of its own), and only for the areas it implements so far: the
//! others are listed in [`PENDING_ON_POSTGRES`].

use super::fake::Fake;
use super::postgres::tests::server::TestDb;
use super::{Postgres, Sqlite};
use crate::store::{Result, Store, StoreError};

/// The contract modules whose areas PostgreSQL does not implement yet (#126): their tests are
/// skipped there, with a note, until the step that implements the area removes it from here.
/// `""` is this file's own tests.
const PENDING_ON_POSTGRES: &[&str] = &[
    "activity",
    "approval",
    "forge",
    "message",
    "message_queue",
    "message_send",
    "message_threads",
    "notification",
    "stats",
];

/// Runs each `name => |s| { body }` once per backend, with `s` a `Backend`.
macro_rules! contract_tests {
    ($($name:ident => |$s:ident| $body:block)*) => {
        mod sqlite {
            use super::*;
            $(#[test] fn $name() { let $s = Backend::sqlite(); $body })*
        }
        mod fake {
            use super::*;
            $(#[test] fn $name() { let $s = Backend::fake(); $body })*
        }
        mod postgres {
            use super::*;
            $(#[test] fn $name() {
                let Some($s) = Backend::postgres(module_path!()) else { return };
                $body
            })*
        }
    };
}

/// A backend under test.
// One per test, short-lived: boxing the fake would only add noise to every match.
#[allow(clippy::large_enum_variant)]
enum Backend {
    Sqlite(Sqlite),
    Fake(Fake),
    Postgres(PgBackend),
}

/// The PostgreSQL backend under test and its database; the store goes first, then the
/// database is dropped.
struct PgBackend {
    pg: Postgres,
    db: TestDb,
}

/// The contract module of a test, from its module path: `message_queue` for
/// `chappe_bus::storage::contract::message_queue::postgres`, `""` for this file's own.
fn contract_area(module_path: &str) -> &str {
    let rest = &module_path[module_path.find("::contract").unwrap() + "::contract".len()..];
    let rest = rest.strip_suffix("::postgres").unwrap_or(rest);
    rest.strip_prefix("::").unwrap_or(rest)
}

/// For the raw-row helpers of the areas in [`PENDING_ON_POSTGRES`], whose tests do not run on
/// PostgreSQL yet.
fn pending_on_postgres() -> ! {
    panic!("this area does not run on PostgreSQL yet (#126)")
}

impl Backend {
    fn sqlite() -> Backend {
        Backend::Sqlite(Sqlite::open_in_memory().unwrap())
    }
    fn fake() -> Backend {
        Backend::Fake(Fake::new())
    }
    /// PostgreSQL for a test in `module_path`, on a database of its own; `None` (with a note)
    /// when its area is not implemented there yet, or when no server is set (which fails in
    /// CI, see `TestDb`).
    fn postgres(module_path: &str) -> Option<Backend> {
        let area = contract_area(module_path);
        if PENDING_ON_POSTGRES.contains(&area) {
            eprintln!("skipped on PostgreSQL: the {area} area is not implemented there yet (#126)");
            return None;
        }
        Backend::new_postgres()
    }
    fn new_postgres() -> Option<Backend> {
        let db = TestDb::new()?;
        let pg = db.open().unwrap();
        Some(Backend::Postgres(PgBackend { pg, db }))
    }
    fn atomic<R>(&self, f: impl FnOnce(&mut dyn super::Tx) -> Result<R>) -> Result<R> {
        match self {
            Backend::Sqlite(s) => s.atomic(f),
            Backend::Fake(s) => s.atomic(f),
            Backend::Postgres(p) => p.pg.atomic(f),
        }
    }
}

#[test]
fn the_postgres_exclusions_name_contract_modules() {
    assert_eq!(
        contract_area("chappe_bus::storage::contract::message_queue::postgres"),
        "message_queue"
    );
    assert_eq!(contract_area("chappe_bus::storage::contract::postgres"), "");
    let source = include_str!("contract.rs");
    for area in PENDING_ON_POSTGRES {
        assert!(
            source.contains(&format!("\nmod {area};")),
            "no contract module {area}"
        );
    }
}

contract_tests! {
    atomic_returns_the_closure_value => |s| {
        assert_eq!(s.atomic(|_| Ok(7)).unwrap(), 7);
    }
    atomic_passes_an_error_through => |s| {
        let err = s.atomic::<()>(|_| Err(StoreError::NoSuchProject)).unwrap_err();
        assert!(matches!(err, StoreError::NoSuchProject));
    }
}

#[test]
fn the_store_runs_atomic_over_sqlite() {
    let store = Store::open_in_memory().unwrap();
    assert_eq!(store.atomic(|_| Ok(1)).unwrap(), 1);
}

mod activity;
mod approval;
mod forge;
mod message;
mod message_queue;
mod message_send;
mod message_threads;
mod notification;
mod registry;
mod stats;
mod wake;
