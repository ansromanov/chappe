//! The contract of [`HostStore`]. Each test seeds a backend, then runs its checks once
//! called directly and once, on a fresh backend seeded the same way, inside `atomic`.

use super::wake::T0;
use super::*;
use crate::registry::NewSession;
use crate::storage::host::METHODS;
use crate::storage::{
    HostPoll, HostStore, LastWake, StoredHostReport, ToolSignal, WakeState, WakeUpdate,
};
use crate::store::Agent;

impl Backend {
    fn hosts(&self) -> &dyn HostStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    /// Seeds this backend and runs `check` on it, then seeds a fresh one and runs `check`
    /// on it inside `atomic`.
    fn host_ways(&self, seed: impl Fn(&Backend), check: impl Fn(&dyn HostStore)) {
        seed(self);
        check(self.hosts());
        let fresh = self.fresh();
        seed(&fresh);
        fresh
            .atomic(|tx| {
                check(&*tx);
                Ok(())
            })
            .unwrap();
    }

    fn add_tool_session(&self, handle: &str, machine: &str, tool: &str, at: i64) {
        let agent = Agent {
            machine: machine.into(),
            tool: tool.into(),
        };
        let new = NewSession {
            roles: vec!["dev".into()],
            project: "p".into(),
            ..NewSession::default()
        };
        self.registry()
            .insert_session(handle, &agent, &new, false, at)
            .unwrap();
    }
}

fn no_seed(_: &Backend) {}

/// Sessions of two machines and two tools, one of them gone, with wakes in several states.
fn sessions_and_wakes(b: &Backend) {
    b.add_tool_session("dev-1", "host-a", "claude", T0);
    b.add_tool_session("dev-2", "host-a", "claude", T0 + 50);
    b.add_tool_session("web-1", "host-a", "codex", T0 + 20);
    b.add_tool_session("ops-1", "host-b", "claude", T0 + 30);
    b.registry().touch("dev-1", T0 + 90).unwrap();
    // A session that left still says when the tool was last heard from.
    b.registry().end_session("ops-1", T0 + 40).unwrap();
    let w = b.wakes();
    w.add_wake("dev-1", WakeState::Pending, None, T0 + 100)
        .unwrap();
    w.add_wake("dev-2", WakeState::Pending, None, T0 + 200)
        .unwrap();
    w.add_wake("web-1", WakeState::Pending, None, T0 + 150)
        .unwrap();
    let newest = w.open_wake("dev-2").unwrap().unwrap().id;
    w.update_wake(
        newest,
        WakeUpdate {
            state: WakeState::Expired,
            note: Some("binary not found"),
            attempts: Some(3),
            not_before: None,
        },
    )
    .unwrap();
    // A wake of a session that is not stored any more is not counted.
    w.add_wake("purged-1", WakeState::Done, Some("woken"), T0 + 300)
        .unwrap();
}

contract_tests! {
    a_host_report_replaces_the_one_before => |s| {
        s.host_ways(no_seed, |h| {
            assert_eq!(h.host_reports().unwrap(), vec![]);
            h.put_host_report("host-b", r#"{"v":1}"#, T0).unwrap();
            h.put_host_report("host-a", r#"{"v":1}"#, T0 + 1).unwrap();
            h.put_host_report("host-a", r#"{"v":2}"#, T0 + 2).unwrap();
            assert_eq!(
                h.host_reports().unwrap(),
                vec![
                    StoredHostReport { machine: "host-a".into(), reported_at: T0 + 2, body: r#"{"v":2}"#.into() },
                    StoredHostReport { machine: "host-b".into(), reported_at: T0, body: r#"{"v":1}"#.into() },
                ]
            );
        });
    }

    host_polls_lists_every_machine_by_name => |s| {
        s.host_ways(
            |b| {
                b.wakes().host_seen("host-b", T0).unwrap();
                b.wakes().host_seen("host-a", T0 + 5).unwrap();
            },
            |h| {
                assert_eq!(
                    h.host_polls().unwrap(),
                    vec![
                        HostPoll { machine: "host-a".into(), last_poll: T0 + 5 },
                        HostPoll { machine: "host-b".into(), last_poll: T0 },
                    ]
                );
            },
        );
    }

    last_wakes_keeps_the_newest_wake_per_machine_and_tool => |s| {
        s.host_ways(sessions_and_wakes, |h| {
            assert_eq!(
                h.last_wakes().unwrap(),
                vec![
                    LastWake {
                        machine: "host-a".into(),
                        tool: "claude".into(),
                        at: T0 + 200,
                        state: WakeState::Expired,
                        attempts: 3,
                        note: Some("binary not found".into()),
                    },
                    LastWake {
                        machine: "host-a".into(),
                        tool: "codex".into(),
                        at: T0 + 150,
                        state: WakeState::Pending,
                        attempts: 0,
                        note: None,
                    },
                ]
            );
        });
    }

    tool_signals_is_the_newest_signal_per_machine_and_tool => |s| {
        s.host_ways(sessions_and_wakes, |h| {
            assert_eq!(
                h.tool_signals().unwrap(),
                vec![
                    ToolSignal { machine: "host-a".into(), tool: "claude".into(), last_seen: T0 + 90 },
                    ToolSignal { machine: "host-a".into(), tool: "codex".into(), last_seen: T0 + 20 },
                    ToolSignal { machine: "host-b".into(), tool: "claude".into(), last_seen: T0 + 30 },
                ]
            );
        });
    }
}

/// ADR 0004: every trait method has a contract test.
#[test]
fn every_host_store_method_has_a_contract_test() {
    let source = include_str!("../host.rs");
    let start = source.find("pub trait HostStore").unwrap();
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
    let tests = include_str!("host.rs");
    let tests = &tests[tests.find("contract_tests! {").unwrap()..];
    let untested: Vec<&&str> = METHODS
        .iter()
        .filter(|m| !tests.contains(&format!(".{m}(")))
        .collect();
    assert!(untested.is_empty(), "no contract test calls {untested:?}");
}
