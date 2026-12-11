//! The in-memory fake. It implements the area traits over plain collections and, like
//! the real backend, runs [`Fake::atomic`] on a copy that replaces the state only
//! when the closure returns `Ok`, so a rollback behaves the same.

use std::sync::Mutex;

use super::Tx;
use crate::store::Result;

#[derive(Clone, Debug, Default)]
struct State {}

/// An in-memory store for unit tests.
#[derive(Debug, Default)]
pub struct Fake {
    state: Mutex<State>,
}

/// The transaction handle of the fake.
pub struct FakeTx<'a> {
    #[allow(dead_code)]
    state: &'a mut State,
}

impl Tx for FakeTx<'_> {}

impl Fake {
    pub fn new() -> Fake {
        Fake::default()
    }

    /// Runs `f` on a copy of the state; the copy replaces the state when `f` returns `Ok`.
    pub fn atomic<R>(&self, f: impl FnOnce(&mut dyn Tx) -> Result<R>) -> Result<R> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut copy = guard.clone();
        let out = f(&mut FakeTx { state: &mut copy })?;
        *guard = copy;
        Ok(out)
    }
}
