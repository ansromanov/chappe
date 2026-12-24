use super::*;
use crate::hosts::health::{Health, MachineFacts, host_health};
use crate::hosts::report::{CHECK_NAMES, Check, HostReport, ToolReport};
use crate::registry::Session;
use crate::storage::{LastWake, WakeState};

const NOW: i64 = 1_800_000_000;

fn report(served: &[&str], binaries: &[(&str, Option<bool>)], checks: Vec<Check>) -> HostReport {
    HostReport {
        version: "1.0.0".into(),
        os: "linux".into(),
        served_tools: served.iter().map(|t| t.to_string()).collect(),
        tools: binaries
            .iter()
            .map(|(t, b)| (t.to_string(), ToolReport { binary_found: *b }))
            .collect(),
        checks,
    }
}

/// A machine whose new daemon and `claude` harness are fine.
fn healthy() -> MachineFacts {
    MachineFacts {
        machine: "host-a".into(),
        tokens: ["claude", "host"].map(String::from).into(),
        last_poll: Some(NOW - 30),
        report: Some((
            NOW - 30,
            report(&["claude", "codex"], &[("claude", Some(true))], vec![]),
        )),
        signals: [("claude".to_string(), NOW - 600)].into(),
        ..MachineFacts::default()
    }
}

fn session(handle: &str, tool: &str) -> Session {
    Session {
        handle: handle.into(),
        machine: "host-a".into(),
        tool: tool.into(),
        roles: vec!["dev".into()],
        project: "demo".into(),
        issue: None,
        branch: None,
        worktree: None,
        session_id: None,
        transcript: None,
        name: None,
        registered_at: NOW - 60,
        last_seen: NOW - 60,
        left_at: None,
        process_gone_at: None,
        steward: false,
        activity: None,
        ephemeral: false,
        alive_at: None,
    }
}

fn failed(name: &str, detail: &str) -> Check {
    Check {
        name: name.into(),
        ok: Some(false),
        detail: detail.into(),
    }
}

fn set_checks(f: &mut MachineFacts, checks: Vec<Check>) {
    f.report.as_mut().unwrap().1.checks = checks;
}

fn set_binary(f: &mut MachineFacts, found: Option<bool>) {
    f.report.as_mut().unwrap().1.tools.insert(
        "claude".into(),
        ToolReport {
            binary_found: found,
        },
    );
}

/// The cases of the issue and the ones next to them: a change of the healthy machine, then
/// the state, health and notes of its `claude` harness, and the machine's health and actions.
#[test]
fn each_case_gives_its_state_notes_and_actions() {
    type Change = fn(&mut MachineFacts);
    struct Case {
        name: &'static str,
        change: Change,
        state: HarnessState,
        harness_health: Health,
        notes: Vec<&'static str>,
        machine_health: Health,
        actions: Vec<(&'static str, &'static str)>,
    }
    let ok = |name, change| Case {
        name,
        change,
        state: HarnessState::Ok,
        harness_health: Health::Ok,
        notes: vec![],
        machine_health: Health::Ok,
        actions: vec![],
    };
    let cases = vec![
        ok("new daemon", |_| {}),
        Case {
            name: "old daemon: online, no report",
            change: |f| f.report = None,
            machine_health: Health::Degraded,
            actions: vec![(
                "host daemon",
                "host daemon is older than 0.8.0 and sends no report: update chappe-host",
            )],
            ..ok("", |_| {})
        },
        Case {
            name: "old daemon: stale, no report",
            change: |f| {
                f.report = None;
                f.last_poll = Some(NOW - 3 * 3600);
            },
            machine_health: Health::Degraded,
            actions: vec![
                (
                    "host daemon",
                    "host daemon has not asked for work for 3 h: check that chappe-host is running",
                ),
                (
                    "host daemon",
                    "host daemon is older than 0.8.0 and sends no report: update chappe-host",
                ),
            ],
            ..ok("", |_| {})
        },
        Case {
            name: "daemon never polled: not called old",
            change: |f| {
                f.report = None;
                f.last_poll = None;
            },
            machine_health: Health::Degraded,
            actions: vec![(
                "host daemon",
                "host daemon has a token but never asked for work: start chappe-host, or remove the host token if this machine has no daemon",
            )],
            ..ok("", |_| {})
        },
        Case {
            name: "token without binary",
            change: |f| {
                f.signals.clear();
                set_binary(f, Some(false));
            },
            state: HarnessState::NotUsed,
            notes: vec![
                "not used here: the host daemon does not find the claude command and no session has signalled",
            ],
            ..ok("", |_| {})
        },
        Case {
            name: "token, never signalled",
            change: |f| f.signals.clear(),
            state: HarnessState::NotUsed,
            notes: vec![
                "not used here: has a token but no session has ever signalled; remove the token if unwanted",
            ],
            ..ok("", |_| {})
        },
        Case {
            name: "binary missing while sessions run",
            change: |f| set_binary(f, Some(false)),
            state: HarnessState::Broken,
            harness_health: Health::Broken,
            machine_health: Health::Broken,
            actions: vec![(
                "claude",
                "claude: sessions run but the host daemon does not find the claude command: install it or put it on the PATH of chappe-host",
            )],
            ..ok("", |_| {})
        },
        Case {
            name: "binary without hooks",
            change: |f| {
                f.signals.clear();
                set_checks(
                    f,
                    vec![failed("hooks_on_path", "chappe is not on the PATH")],
                );
            },
            state: HarnessState::Broken,
            harness_health: Health::Degraded,
            machine_health: Health::Degraded,
            actions: vec![(
                "claude",
                "claude: installed but hooks are not on PATH: run `chappe doctor`: it shows whether a hook finds `chappe` and how to link it",
            )],
            ..ok("", |_| {})
        },
        Case {
            name: "hooks not on PATH, nothing installed: the check itself is the action",
            change: |f| {
                f.signals.clear();
                set_binary(f, None);
                set_checks(
                    f,
                    vec![failed("hooks_on_path", "chappe is not on the PATH")],
                );
            },
            state: HarnessState::NotUsed,
            notes: vec![
                "not used here: has a token but no session has ever signalled; remove the token if unwanted",
            ],
            machine_health: Health::Degraded,
            actions: vec![(
                "hooks_on_path",
                "hooks_on_path failed: chappe is not on the PATH: run `chappe doctor`: it shows whether a hook finds `chappe` and how to link it",
            )],
            ..ok("", |_| {})
        },
        Case {
            name: "host token file readable by others",
            change: |f| set_checks(f, vec![failed("host_token_file", "readable by others")]),
            machine_health: Health::Degraded,
            actions: vec![(
                "host_token_file",
                "host_token_file failed: readable by others: chmod 600 the host token file; `chappe doctor` shows which file",
            )],
            ..ok("", |_| {})
        },
        Case {
            name: "tool without wake support",
            change: |f| f.report.as_mut().unwrap().1.served_tools = vec!["codex".into()],
            notes: vec!["idle sessions are not woken: the host daemon has no adapter for claude"],
            ..ok("", |_| {})
        },
        Case {
            name: "no token while sessions signal",
            change: |f| {
                f.tokens.remove("claude");
            },
            state: HarnessState::Broken,
            harness_health: Health::Broken,
            machine_health: Health::Broken,
            actions: vec![(
                "claude",
                "claude: sessions signal but this machine has no claude token: issue a claude token for this machine",
            )],
            ..ok("", |_| {})
        },
        Case {
            name: "last wake failed",
            change: |f| {
                f.wakes.insert(
                    "claude".into(),
                    LastWake {
                        machine: "host-a".into(),
                        tool: "claude".into(),
                        at: NOW - 100,
                        state: WakeState::Pending,
                        attempts: 1,
                        note: Some("exit status 1".into()),
                    },
                );
            },
            state: HarnessState::Broken,
            harness_health: Health::Degraded,
            machine_health: Health::Degraded,
            actions: vec![(
                "claude",
                "claude: the last wake failed: exit status 1: see the log of chappe-host",
            )],
            ..ok("", |_| {})
        },
        Case {
            name: "quiet for two days is not a fault",
            change: |f| {
                f.signals.insert("claude".into(), NOW - 2 * 86_400);
            },
            harness_health: Health::Unknown,
            machine_health: Health::Unknown,
            ..ok("", |_| {})
        },
    ];
    for c in cases {
        let mut facts = healthy();
        (c.change)(&mut facts);
        let row = host_health(&facts, NOW);
        let claude = row.harnesses.iter().find(|h| h.tool == "claude").unwrap();
        assert_eq!(claude.state, c.state, "{}: state", c.name);
        assert_eq!(claude.health, c.harness_health, "{}: harness", c.name);
        assert_eq!(claude.notes, c.notes, "{}: notes", c.name);
        assert_eq!(row.health, c.machine_health, "{}: machine", c.name);
        let actions: Vec<(&str, &str)> = row
            .actions
            .iter()
            .map(|a| (a.subject.as_str(), a.text.as_str()))
            .collect();
        assert_eq!(actions, c.actions, "{}: actions", c.name);
    }
}

#[test]
fn an_old_daemon_says_so_and_a_new_one_does_not() {
    let mut old = healthy();
    old.report = None;
    let row = host_health(&old, NOW);
    assert!(
        row.reasons
            .contains(&"no report: the daemon is older than 0.8.0 — update chappe-host".into()),
        "{:?}",
        row.reasons
    );
    assert_eq!(row.daemon.version, None);
    let new = host_health(&healthy(), NOW);
    assert!(new.reasons.is_empty() && new.actions.is_empty());
    assert_eq!(new.daemon.version.as_deref(), Some("1.0.0"));
}

/// Not used is quiet, broken asks for action: the same missing command with and without a
/// session.
#[test]
fn not_used_is_quiet_and_broken_needs_action() {
    let mut unused = healthy();
    unused.signals.clear();
    set_binary(&mut unused, Some(false));
    let mut used = unused.clone();
    used.sessions = vec![session("dev-1", "claude")];
    let quiet = host_health(&unused, NOW);
    let loud = host_health(&used, NOW);
    assert_eq!(quiet.harnesses[0].state, HarnessState::NotUsed);
    assert!(quiet.actions.is_empty());
    assert_eq!(quiet.health, Health::Ok);
    assert_eq!(loud.harnesses[0].state, HarnessState::Broken);
    assert_eq!(loud.actions.len(), 1);
    assert_eq!(loud.health, Health::Broken);
    // The states serialise lower-case.
    assert_eq!(
        serde_json::to_string(&[
            HarnessState::Ok,
            HarnessState::NotUsed,
            HarnessState::Broken
        ])
        .unwrap(),
        r#"["ok","not_used","broken"]"#
    );
}

/// The Wait hook is a Claude Code setting: it breaks `claude`, not `codex`.
#[test]
fn a_failed_check_breaks_only_the_harnesses_it_applies_to() {
    let mut f = healthy();
    f.tokens.insert("codex".into());
    f.signals.insert("codex".into(), NOW - 60);
    set_checks(&mut f, vec![failed("wait_hook", "no Wait hook")]);
    let row = host_health(&f, NOW);
    let states: Vec<(&str, HarnessState)> = row
        .harnesses
        .iter()
        .map(|h| (h.tool.as_str(), h.state))
        .collect();
    assert_eq!(
        states,
        vec![
            ("claude", HarnessState::Broken),
            ("codex", HarnessState::Ok)
        ]
    );
    assert_eq!(row.actions.len(), 1);
    assert_eq!(row.actions[0].subject, "claude");
}

#[test]
fn the_hint_table_covers_every_check_and_only_those() {
    for name in CHECK_NAMES {
        let hint = check_hint(name).unwrap_or_else(|| panic!("{name}"));
        // Every fix points at the doctor, which shows the details on the machine.
        assert!(hint.contains("`chappe doctor`"), "{name}: {hint}");
    }
    assert_eq!(check_hint("something_new"), None);
}

#[test]
fn a_check_result_is_ok_failed_or_not_applicable() {
    assert_eq!(check_result(Some(true)), "ok");
    assert_eq!(check_result(Some(false)), "failed");
    assert_eq!(check_result(None), "not applicable");
}

#[test]
fn the_summary_counts_machines_and_lists_their_actions() {
    let ok = host_health(&healthy(), NOW);
    let mut unused = healthy();
    unused.machine = "host-c".into();
    unused.signals.clear();
    let unused = host_health(&unused, NOW);
    let mut old = healthy();
    old.machine = "host-b".into();
    old.report = None;
    old.last_poll = Some(NOW - 3 * 3600);
    let old = host_health(&old, NOW);
    let s = summary(&[unused, old, ok]);
    assert_eq!(s.machines_total, 3);
    assert_eq!(s.machines_ok, 2);
    assert_eq!(s.machines_need_action, 1);
    let actions: Vec<(&str, &str)> = s
        .actions
        .iter()
        .map(|a| (a.machine.as_str(), a.text.as_str()))
        .collect();
    assert_eq!(
        actions,
        vec![
            (
                "host-b",
                "host daemon has not asked for work for 3 h: check that chappe-host is running"
            ),
            (
                "host-b",
                "host daemon is older than 0.8.0 and sends no report: update chappe-host"
            ),
        ]
    );
    let none = summary(&[]);
    assert_eq!(
        (
            none.machines_total,
            none.machines_ok,
            none.machines_need_action
        ),
        (0, 0, 0)
    );
}
