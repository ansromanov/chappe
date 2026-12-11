//! The in-memory fake. It implements the area traits over plain collections and, like
//! the real backend, runs [`Fake::atomic`] on a copy that replaces the state only
//! when the closure returns `Ok`, so a rollback behaves the same.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use super::{StoredToken, Tx};
use crate::registry::Session;
use crate::store::Result;

mod registry;

#[derive(Clone, Debug, Default)]
struct State {
    sessions: BTreeMap<String, FakeSession>,
    tokens: BTreeMap<String, StoredToken>,
    projects: BTreeSet<String>,
}

/// A stored session and what the stored row has beyond [`Session`].
#[derive(Clone, Debug)]
struct FakeSession {
    session: Session,
    name_by_hand: bool,
}

/// An in-memory store for unit tests.
#[derive(Debug, Default)]
pub struct Fake {
    state: Mutex<State>,
}

/// The transaction handle of the fake: the copy the closure works on.
pub struct FakeTx {
    state: RefCell<State>,
}

impl Tx for FakeTx {}

impl Fake {
    pub fn new() -> Fake {
        Fake::default()
    }

    /// Runs `f` on a copy of the state; the copy replaces the state when `f` returns `Ok`.
    pub fn atomic<R>(&self, f: impl FnOnce(&mut dyn Tx) -> Result<R>) -> Result<R> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut tx = FakeTx {
            state: RefCell::new(guard.clone()),
        };
        let out = f(&mut tx)?;
        *guard = tx.state.into_inner();
        Ok(out)
    }

    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut self.state.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

impl FakeTx {
    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut self.state.borrow_mut())
    }
}
