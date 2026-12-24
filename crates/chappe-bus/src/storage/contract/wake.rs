//! The contract of [`WakeStore`]: wakes, hosts, waiters and processes. Each test seeds a backend, then runs its checks once
//! called directly and once, on a fresh backend seeded the same way, inside `atomic`
//! (see [`Backend::both_ways`]).

use super::*;
use crate::registry::NewSession;
use crate::storage::fake::FakeMessage;
use crate::storage::wake::METHODS;
use crate::storage::{
    ProcessRecord, RegistryStore, StoredWake, WaiterSeen, WakeState, WakeStore, WakeUpdate,
};
use crate::store::Agent;

pub(super) const T0: i64 = 1_800_000_000;

/// A delivery as stored: its state, when it was handed over and when delivered.
pub(super) type Delivery = (String, Option<i64>, Option<i64>);

impl Backend {
    pub(super) fn wakes(&self) -> &dyn WakeStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    /// Seeds this backend and runs `check` on it, then seeds a fresh one and runs
    /// `check` on it inside `atomic`.
    pub(super) fn both_ways(
        &self,
        seed: impl Fn(&Backend),
        check: impl Fn(&dyn RegistryStore, &dyn WakeStore),
    ) {
        seed(self);
        check(self.registry(), self.wakes());
        let fresh = self.fresh();
        seed(&fresh);
        fresh
            .atomic(|tx| {
                check(&*tx, &*tx);
                Ok(())
            })
            .unwrap();
    }

    /// Adds session `handle` of `machine` and `tool`, registered at `at`.
    pub(super) fn add_session(
        &self,
        handle: &str,
        machine: &str,
        session_id: Option<&str>,
        at: i64,
    ) {
        let agent = Agent {
            machine: machine.into(),
            tool: "claude".into(),
        };
        let new = NewSession {
            roles: vec!["audio".into()],
            project: "p".into(),
            session_id: session_id.map(str::to_string),
            ..NewSession::default()
        };
        self.registry()
            .insert_session(handle, &agent, &new, false, at)
            .unwrap();
    }

    pub(super) fn add_message(&self, m: &FakeMessage) {
        match self {
            Backend::Sqlite(s) => {
                s.registry_ensure(&m.project);
                s.conn()
                    .execute(
                        "INSERT INTO messages (id, project, topic, sender, kind, text, created_at, reply_by,
                                               answers, wait, to_handle, target, sender_name,
                                               from_project, reply_to)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                        rusqlite::params![
                            m.id, m.project, m.topic, m.sender, m.kind.stored(), m.text, m.created_at,
                            m.reply_by, m.answers, m.wait, m.to_handle, m.target, m.sender_name,
                            m.from_project, m.reply_to
                        ],
                    )
                    .unwrap();
            }
            Backend::Fake(s) => s.seed_message(m.clone()),
            Backend::Postgres(p) => {
                crate::storage::MessageStore::ensure_project(&p.pg, &m.project).unwrap();
                let mut c = p.db.client();
                c.execute(
                    "INSERT INTO messages (id, project, topic, sender, kind, text, created_at, reply_by,
                                           answers, wait, to_handle, target, sender_name,
                                           from_project, reply_to)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
                    &[
                        &m.id, &m.project, &m.topic, &m.sender, &m.kind.stored(), &m.text,
                        &m.created_at, &m.reply_by, &m.answers, &i64::from(m.wait), &m.to_handle,
                        &m.target, &m.sender_name, &m.from_project, &m.reply_to,
                    ],
                )
                .unwrap();
                // An explicit id leaves the identity behind: move it past the seeded ids, as
                // `migrate-db` does.
                c.batch_execute(
                    "SELECT setval(pg_get_serial_sequence('messages', 'id'), MAX(id)) FROM messages",
                )
                .unwrap();
            }
        }
    }

    /// Queues message `id` for `handle`.
    pub(super) fn add_delivery(&self, id: i64, handle: &str) {
        match self {
            Backend::Sqlite(s) => {
                s.conn()
                    .execute(
                        "INSERT INTO deliveries (message_id, handle, state) VALUES (?1, ?2, 'queued')",
                        rusqlite::params![id, handle],
                    )
                    .unwrap();
            }
            Backend::Fake(s) => s.add_delivery(id, handle),
            Backend::Postgres(p) => {
                p.db.client()
                    .execute(
                        "INSERT INTO deliveries (message_id, handle, state) VALUES ($1, $2, 'queued')",
                        &[&id, &handle],
                    )
                    .unwrap();
            }
        }
    }
}

impl Sqlite {
    fn registry_ensure(&self, project: &str) {
        crate::storage::MessageStore::ensure_project(self, project).unwrap();
    }
}

/// A message from `sender`, created at `at`; the rest is filled in by the test.
pub(super) fn message(id: i64, kind: crate::message::Kind, sender: &str, at: i64) -> FakeMessage {
    FakeMessage {
        id,
        kind,
        sender: sender.into(),
        sender_name: None,
        project: "p".into(),
        topic: "general".into(),
        text: format!("text {id}"),
        created_at: at,
        reply_by: None,
        answers: None,
        wait: false,
        to_handle: None,
        target: None,
        from_project: None,
        reply_to: None,
        route: None,
        meant_for: None,
        wakes: false,
    }
}

fn wake_states(w: &dyn WakeStore, ids: &[i64]) -> Vec<WakeState> {
    ids.iter()
        .map(|id| w.wake(*id).unwrap().unwrap().state)
        .collect()
}

fn ids(wakes: Vec<StoredWake>) -> Vec<i64> {
    wakes.into_iter().map(|w| w.id).collect()
}

fn no_seed(_: &Backend) {}

fn one_session(s: &Backend) {
    s.add_session("audio-1", "host-a", Some("sid-1"), T0);
}

contract_tests! {
    host_seen_keeps_the_last_poll => |s| {
        s.both_ways(no_seed, |_, w| {
            assert_eq!(w.host_last_poll("host-a").unwrap(), None);
            w.host_seen("host-a", T0).unwrap();
            w.host_seen("host-a", T0 + 5).unwrap();
            w.host_seen("host-b", T0 + 1).unwrap();
            assert_eq!(w.host_last_poll("host-a").unwrap(), Some(T0 + 5));
            assert_eq!(w.host_last_poll("host-b").unwrap(), Some(T0 + 1));
        });
    }

    the_waiter_columns_follow_the_waiter => |s| {
        s.both_ways(one_session, |r, w| {
            assert_eq!(
                w.waiter("audio-1").unwrap(),
                Some(WaiterSeen { waiter_seen: None, idle_since: None, last_seen: T0 })
            );
            assert_eq!(w.waiter("other").unwrap(), None);
            w.set_process_gone("audio-1", Some(T0)).unwrap();
            w.waiter_started("audio-1", T0 + 10).unwrap();
            assert_eq!(
                w.waiter("audio-1").unwrap(),
                Some(WaiterSeen { waiter_seen: Some(T0 + 10), idle_since: Some(T0 + 10), last_seen: T0 + 10 })
            );
            assert_eq!(r.session("audio-1").unwrap().unwrap().process_gone_at, None, "the process is there");
            w.waiter_polled("audio-1", T0 + 30).unwrap();
            assert_eq!(
                w.waiter("audio-1").unwrap(),
                Some(WaiterSeen { waiter_seen: Some(T0 + 30), idle_since: Some(T0 + 10), last_seen: T0 + 10 }),
                "polling is not a sign of life"
            );
            w.end_idle("audio-1").unwrap();
            assert_eq!(w.waiter("audio-1").unwrap().unwrap().idle_since, None);
            r.end_session("audio-1", T0 + 40).unwrap();
            assert_eq!(w.waiter("audio-1").unwrap(), None, "left");
        });
    }

    a_signal_ends_the_idle_time => |s| {
        s.both_ways(one_session, |r, w| {
            w.waiter_started("audio-1", T0 + 10).unwrap();
            r.touch("audio-1", T0 + 20).unwrap();
            assert_eq!(
                w.waiter("audio-1").unwrap(),
                Some(WaiterSeen { waiter_seen: Some(T0 + 10), idle_since: None, last_seen: T0 + 20 })
            );
        });
    }

    process_records_list_the_sessions_a_host_reports_on => |s| {
        let seed = |s: &Backend| {
            s.add_session("audio-1", "host-a", Some("sid-1"), T0);
            s.add_session("audio-2", "host-a", None, T0);
            s.add_session("audio-3", "host-b", Some("sid-3"), T0);
            s.add_session("old-1", "host-a", Some("sid-4"), T0 - 100);
            s.add_session("left-1", "host-a", Some("sid-5"), T0);
            s.registry().end_session("left-1", T0).unwrap();
            s.registry()
                .insert_session(
                    "steward-1",
                    &Agent { machine: "host-a".into(), tool: "claude".into() },
                    &NewSession { roles: vec!["steward".into()], project: "p".into(), session_id: Some("sid-6".into()), ..NewSession::default() },
                    true,
                    T0,
                )
                .unwrap();
            s.add_session("codex-1", "host-a", Some("sid-7"), T0);
        };
        s.both_ways(seed, |_, w| {
            w.set_process_gone("audio-1", Some(T0 + 1)).unwrap();
            let mut got = w.process_records("host-a", "claude", T0 - 50).unwrap();
            got.sort_by(|a, b| a.handle.cmp(&b.handle));
            assert_eq!(
                got,
                [
                    ProcessRecord { handle: "audio-1".into(), session_id: "sid-1".into(), process_gone_at: Some(T0 + 1) },
                    ProcessRecord { handle: "codex-1".into(), session_id: "sid-7".into(), process_gone_at: None },
                ]
            );
            assert!(w.process_records("host-a", "codex", T0 - 50).unwrap().is_empty());
        });
    }

    set_process_gone_writes_and_clears => |s| {
        s.both_ways(one_session, |r, w| {
            w.set_process_gone("audio-1", Some(T0 + 5)).unwrap();
            assert_eq!(r.session("audio-1").unwrap().unwrap().process_gone_at, Some(T0 + 5));
            w.set_process_gone("audio-1", None).unwrap();
            assert_eq!(r.session("audio-1").unwrap().unwrap().process_gone_at, None);
        });
    }

    a_live_process_keeps_a_silent_session_listed_and_the_waiter_ends_ephemeral => |s| {
        s.both_ways(one_session, |r, w| {
            let late = T0 + 3 * 86_400;
            let listed = |at: i64| !r.live_sessions(crate::registry::Filter::default(), at).unwrap().is_empty();
            assert!(!listed(late));
            w.set_alive("audio-1", late).unwrap();
            assert_eq!(r.session("audio-1").unwrap().unwrap().alive_at, Some(late));
            assert!(listed(late));
            assert_eq!(w.process_records("host-a", "claude", late - 60).unwrap().len(), 1);
            r.purge_sessions(late - 60, late - 60).unwrap();
            assert!(r.session("audio-1").unwrap().is_some());
            w.waiter_started("audio-1", late).unwrap();
            assert!(!r.session("audio-1").unwrap().unwrap().ephemeral);
        });
    }

    a_session_is_marked_as_one_that_cannot_be_woken => |s| {
        s.both_ways(one_session, |r_, w| {
            let _ = r_;
            assert_eq!(w.wake_blocked("audio-1").unwrap(), None);
            assert_eq!(w.wake_blocked("nobody").unwrap(), None);
            w.set_wake_blocked("audio-1", Some("why")).unwrap();
            assert_eq!(w.wake_blocked("audio-1").unwrap().as_deref(), Some("why"));
            w.set_wake_blocked("audio-1", None).unwrap();
            assert_eq!(w.wake_blocked("audio-1").unwrap(), None);
        });
    }

    the_newest_wake_is_known_and_old_finished_ones_are_purged => |s| {
        s.both_ways(one_session, |_, w| {
            assert_eq!(w.last_wake_at("audio-1").unwrap(), None);
            w.add_wake("audio-1", WakeState::Done, None, T0).unwrap();
            w.add_wake("audio-1", WakeState::Expired, None, T0 + 10).unwrap();
            w.add_wake("audio-1", WakeState::Pending, None, T0 + 5).unwrap();
            assert_eq!(w.last_wake_at("audio-1").unwrap(), Some(T0 + 10));
            assert_eq!(w.purge_wakes(T0 + 8).unwrap(), 1);
            assert_eq!(w.purge_wakes(T0 + 20).unwrap(), 1);
            assert_eq!(w.purge_wakes(T0 + 20).unwrap(), 0, "a pending one stays");
            assert!(w.open_wake("audio-1").unwrap().is_some());
        });
    }

    wakes_are_added_counted_and_found => |s| {
        s.both_ways(one_session, |_, w| {
            assert_eq!(w.open_wake("audio-1").unwrap(), None);
            w.add_wake("audio-1", WakeState::Done, Some("by its waiter"), T0).unwrap();
            w.add_wake("audio-1", WakeState::Pending, None, T0 + 10).unwrap();
            w.add_wake("audio-1", WakeState::Pending, None, T0 + 20).unwrap();
            assert_eq!(
                w.open_wake("audio-1").unwrap(),
                Some(StoredWake { id: 2, handle: "audio-1".into(), state: WakeState::Pending, attempts: 0 }),
                "the oldest open one"
            );
            assert_eq!(w.wakes_since("audio-1", T0 - 1).unwrap(), 3);
            assert_eq!(w.wakes_since("audio-1", T0).unwrap(), 2, "created after");
            w.update_wake(3, WakeUpdate { state: WakeState::Expired, note: None, attempts: None, not_before: None }).unwrap();
            assert_eq!(w.wakes_since("audio-1", T0 - 1).unwrap(), 2, "an expired one does not count");
            assert_eq!(w.wakes_since("other", T0 - 1).unwrap(), 0);
        });
    }

    stale_wakes_are_the_old_open_ones => |s| {
        s.both_ways(one_session, |_, w| {
            w.add_wake("audio-1", WakeState::Pending, None, T0).unwrap();
            w.add_wake("audio-1", WakeState::Done, None, T0).unwrap();
            w.add_wake("audio-1", WakeState::Pending, None, T0 + 10).unwrap();
            w.add_wake("audio-1", WakeState::Pending, None, T0 + 11).unwrap();
            w.update_wake(3, WakeUpdate { state: WakeState::Claimed, note: None, attempts: None, not_before: None }).unwrap();
            assert_eq!(ids(w.stale_wakes(T0 + 10).unwrap()), [1, 3]);
        });
    }

    due_wakes_are_those_of_the_machine_that_are_due => |s| {
        let seed = |s: &Backend| {
            s.add_session("audio-1", "host-a", None, T0);
            s.add_session("audio-2", "host-b", None, T0);
        };
        s.both_ways(seed, |_, w| {
            for at in [T0, T0 + 1, T0 + 2] {
                w.add_wake("audio-1", WakeState::Pending, None, at).unwrap();
            }
            w.add_wake("audio-2", WakeState::Pending, None, T0).unwrap();
            w.add_wake("audio-1", WakeState::Done, None, T0).unwrap();
            w.update_wake(2, WakeUpdate { state: WakeState::Claimed, note: None, attempts: None, not_before: Some(T0 + 600) }).unwrap();
            assert_eq!(ids(w.due_wakes("host-a", T0 + 5, 8).unwrap()), [1, 3]);
            assert_eq!(ids(w.due_wakes("host-a", T0 + 600, 8).unwrap()), [1, 2, 3]);
            assert_eq!(ids(w.due_wakes("host-a", T0 + 600, 2).unwrap()), [1, 2], "at most the limit");
            assert_eq!(ids(w.due_wakes("host-b", T0 + 5, 8).unwrap()), [4]);
        });
    }

    update_wake_keeps_what_it_does_not_set => |s| {
        let check = |s: &Backend| {
            s.add_session("audio-1", "host-a", None, T0);
            let w = s.wakes();
            w.add_wake("audio-1", WakeState::Pending, None, T0).unwrap();
            assert_eq!(w.wake(9).unwrap(), None);
            w.update_wake(1, WakeUpdate { state: WakeState::Pending, note: Some("busy"), attempts: Some(1), not_before: Some(T0 + 60) }).unwrap();
            assert_eq!(wake_states(w, &[1]), [WakeState::Pending]);
            assert_eq!(w.wake(1).unwrap().unwrap().attempts, 1);
            assert_eq!(s.wake_times(1), (T0, T0 + 60, Some("busy".into())));
            w.update_wake(1, WakeUpdate { state: WakeState::Claimed, note: None, attempts: None, not_before: Some(T0 + 660) }).unwrap();
            assert_eq!(w.wake(1).unwrap().unwrap(), StoredWake { id: 1, handle: "audio-1".into(), state: WakeState::Claimed, attempts: 1 });
            assert_eq!(s.wake_times(1), (T0, T0 + 660, Some("busy".into())));
            w.update_wake(1, WakeUpdate { state: WakeState::Done, note: Some("woken"), attempts: None, not_before: None }).unwrap();
            assert_eq!(s.wake_times(1), (T0, T0 + 660, Some("woken".into())));
            assert_eq!(wake_states(w, &[1]), [WakeState::Done]);
        };
        check(&s);
        check(&s.fresh());
    }

    log_wake_keeps_a_month => |s| {
        let check = |s: &Backend| {
            let w = s.wakes();
            w.log_wake("host-a", "woken", T0).unwrap();
            w.log_wake("host-b", "failed", T0 + 1).unwrap();
            let later = T0 + crate::stats::KEEP_LOGS_SECS + 1;
            w.log_wake("host-a", "deferred", later).unwrap();
            assert_eq!(
                s.wake_log(),
                [(T0 + 1, "host-b".to_string(), "failed".to_string()), (later, "host-a".into(), "deferred".into())]
            );
        };
        check(&s);
        check(&s.fresh());
    }

    a_failed_atomic_keeps_no_wake_change => |s| {
        s.add_session("audio-1", "host-a", None, T0);
        let err = s.atomic::<()>(|tx| {
            tx.add_wake("audio-1", WakeState::Pending, None, T0)?;
            tx.host_seen("host-a", T0)?;
            tx.waiter_started("audio-1", T0 + 1)?;
            Err(StoreError::NoSuchProject)
        });
        assert!(err.is_err());
        assert_eq!(s.wakes().open_wake("audio-1").unwrap(), None);
        assert_eq!(s.wakes().host_last_poll("host-a").unwrap(), None);
        assert_eq!(s.wakes().waiter("audio-1").unwrap().unwrap().waiter_seen, None);
    }
}

impl Backend {
    /// `(created_at, not_before, note)` of wake `id`.
    fn wake_times(&self, id: i64) -> (i64, i64, Option<String>) {
        match self {
            Backend::Sqlite(s) => s
                .conn()
                .query_row(
                    "SELECT created_at, not_before, note FROM wakes WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap(),
            Backend::Fake(s) => s.wake_times(id).unwrap(),
            Backend::Postgres(p) => {
                let r =
                    p.db.client()
                        .query_one(
                            "SELECT created_at, not_before, note FROM wakes WHERE id = $1",
                            &[&id],
                        )
                        .unwrap();
                (r.get(0), r.get(1), r.get(2))
            }
        }
    }

    fn wake_log(&self) -> Vec<(i64, String, String)> {
        match self {
            Backend::Sqlite(s) => {
                let conn = s.conn();
                let mut stmt = conn
                    .prepare("SELECT at, machine, outcome FROM wake_log ORDER BY at")
                    .unwrap();
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .unwrap()
                    .map(|r| r.unwrap())
                    .collect()
            }
            Backend::Fake(s) => s.wake_log(),
            Backend::Postgres(p) => {
                p.db.client()
                    .query("SELECT at, machine, outcome FROM wake_log ORDER BY at", &[])
                    .unwrap()
                    .iter()
                    .map(|r| (r.get(0), r.get(1), r.get(2)))
                    .collect()
            }
        }
    }
}

/// ADR 0004: every trait method has a contract test. The list of methods must match the
/// trait, and each must be called in this file.
#[test]
fn every_wake_store_method_has_a_contract_test() {
    let source = include_str!("../wake.rs");
    let start = source.find("pub trait WakeStore").unwrap();
    let body = &source[start..start + source[start..].find("\n}").unwrap()];
    let declared: Vec<&str> = body
        .lines()
        .filter_map(|l| l.trim().strip_prefix("fn "))
        .map(|l| &l[..l.find(['(', '<']).unwrap()])
        .collect();
    assert_eq!(
        declared, METHODS,
        "METHODS lists the trait's methods in order"
    );
    let tests = include_str!("wake.rs");
    let tests = &tests[tests.find("contract_tests! {").unwrap()..];
    let untested: Vec<&&str> = METHODS
        .iter()
        .filter(|m| !tests.contains(&format!(".{m}(")))
        .collect();
    assert!(untested.is_empty(), "no contract test calls {untested:?}");
}
