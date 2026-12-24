//! The in-memory fake. It implements the area traits over plain collections and, like
//! the real backend, runs [`Fake::atomic`] on a copy that replaces the state only
//! when the closure returns `Ok`, so a rollback behaves the same.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use super::{StoredToken, Tx, WakeState};
use crate::messaging::{Approval, ThreadState};
use crate::registry::Session;
use crate::store::Result;

mod activity;
mod approval;
mod coord;
mod dash;
mod forge;
mod host;
mod message;
mod notification;
mod pull;
mod registry;
mod retention;
mod stats;
mod task;
mod usage;
mod wake;

pub use message::{FakeDelivery, FakeMessage};

#[derive(Clone, Debug, Default)]
struct State {
    sessions: BTreeMap<String, FakeSession>,
    tokens: BTreeMap<String, StoredToken>,
    projects: BTreeSet<String>,
    /// By project and name.
    topics: BTreeMap<(String, String), FakeTopic>,
    /// The last message the owner read, by project and topic.
    owner_reads: BTreeMap<(String, String), i64>,
    /// The threads that are not open, by their first message.
    threads: BTreeMap<i64, ThreadState>,
    hosts: BTreeMap<String, i64>,
    /// The last report of each machine's daemon: when, and the body.
    host_reports: BTreeMap<String, (i64, String)>,
    wakes: BTreeMap<i64, FakeWake>,
    wake_log: Vec<(i64, String, String)>,
    usage: usage::Usage,
    messages: BTreeMap<i64, FakeMessage>,
    /// In the order they were added, as the real table returns them.
    deliveries: Vec<FakeDelivery>,
    notes: Vec<FakeNote>,
    ask_closed: BTreeMap<i64, i64>,
    /// Refused messages: when, the sender's project and the reason.
    rejections: Vec<(i64, String, String)>,
    /// The keys of stewards' notices: agent, pull request, head, reason, when and the message.
    steward_notices: Vec<(String, String, String, String, i64, i64)>,
    approvals: BTreeMap<i64, Approval>,
    /// Steward's notices offered to developers, with their takes, by message id.
    pull_offers: BTreeMap<i64, super::pull::Offer>,
    /// The keys of the notifications the owner has seen, and when.
    owner_seen: BTreeMap<String, i64>,
    /// When a pair was told about a path: by repository, path and the pair in order.
    collisions: BTreeMap<(String, String, String, String), i64>,
    /// When a pair was introduced for a merged head: by the pair in order and the head.
    introductions: BTreeMap<(String, String, String), i64>,
    /// What retention deleted, counted: by UTC day, project, topic, kind, source and, for a
    /// direct message, the tools of its sender and recipient.
    message_rollup: BTreeMap<RollupKey, RollupCounts>,
    /// The seconds of deliveries and answers that were deleted, counted: by UTC day, kind
    /// (`delivery` or `answer`), project and seconds.
    latency_rollup: BTreeMap<(i64, &'static str, String, i64), i64>,
    forge: forge::ForgeState,
    coord: coord::CoordState,
    /// The task cache, by forge, repository, number and kind.
    tasks: BTreeMap<(String, String, i64, crate::tasks::facts::TaskKind), super::StoredTask>,
}

/// The key of a row of the message rollup.
type RollupKey = (i64, String, String, String, String, String, String);

#[derive(Clone, Debug, Default)]
struct RollupCounts {
    n: i64,
    answered: i64,
    expired: i64,
    closed: i64,
}

/// A stored session and what the stored row has beyond [`Session`].
#[derive(Clone, Debug)]
struct FakeSession {
    session: Session,
    name_by_hand: bool,
    roles_by_hand: bool,
    project_by_hand: bool,
    idle_since: Option<i64>,
    waiter_seen: Option<i64>,
    wake_blocked: Option<String>,
}

#[derive(Clone, Debug)]
struct FakeWake {
    handle: String,
    created_at: i64,
    not_before: i64,
    state: WakeState,
    attempts: i64,
    note: Option<String>,
}

#[derive(Clone, Debug)]
struct FakeTopic {
    about: Option<String>,
    created_by: String,
    created_at: i64,
}

#[derive(Clone, Debug)]
struct FakeNote {
    id: i64,
    handle: String,
    text: String,
    delivered_at: Option<i64>,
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
