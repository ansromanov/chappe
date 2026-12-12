//! The contract suite: one set of tests, run against every backend, the fake included.
//! A test body is written once with `contract_tests!`, which instantiates it per backend.
//! Each area that moves behind a trait adds its tests in a submodule here, with a coverage
//! check: a test that fails for a trait method that no test exercises.

use super::Sqlite;
use super::fake::Fake;
use crate::store::{Result, Store, StoreError};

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
    };
}

/// A backend under test.
// One per test, short-lived: boxing the fake would only add noise to every match.
#[allow(clippy::large_enum_variant)]
enum Backend {
    Sqlite(Sqlite),
    Fake(Fake),
}

impl Backend {
    fn sqlite() -> Backend {
        Backend::Sqlite(Sqlite::open_in_memory().unwrap())
    }
    fn fake() -> Backend {
        Backend::Fake(Fake::new())
    }
    fn atomic<R>(&self, f: impl FnOnce(&mut dyn super::Tx) -> Result<R>) -> Result<R> {
        match self {
            Backend::Sqlite(s) => s.atomic(f),
            Backend::Fake(s) => s.atomic(f),
        }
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
