use super::*;
use crate::hosts::report::ToolReport;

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

/// A machine whose daemon and `claude` harness are fine.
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

fn wake(state: WakeState, attempts: i64, note: Option<&str>) -> LastWake {
    LastWake {
        machine: "host-a".into(),
        tool: "claude".into(),
        at: NOW - 100,
        state,
        attempts,
        note: note.map(str::to_string),
    }
}

fn session(handle: &str, tool: &str, last_seen: i64, gone: Option<i64>) -> Session {
    Session {
        handle: handle.into(),
        machine: "host-a".into(),
        tool: tool.into(),
        roles: vec!["dev".into()],
        project: "demo".into(),
        issue: None,
        branch: Some("feat/x".into()),
        worktree: None,
        session_id: None,
        transcript: None,
        name: None,
        registered_at: last_seen,
        last_seen,
        left_at: None,
        process_gone_at: gone,
        steward: false,
        activity: None,
        ephemeral: false,
        alive_at: None,
    }
}

#[test]
fn the_daemon_is_online_stale_never_seen_or_absent() {
    let cases = [
        (true, Some(NOW - 119), DaemonStatus::Online),
        (true, Some(NOW - 120), DaemonStatus::Stale),
        (true, None, DaemonStatus::Never),
        (false, None, DaemonStatus::None),
        // A daemon that polled with a token since removed still shows when it polled.
        (false, Some(NOW - 5), DaemonStatus::Online),
    ];
    for (token, poll, want) in cases {
        assert_eq!(daemon_status(token, poll, NOW), want, "{token} {poll:?}");
    }
}

/// Each rule on its own: a change of the healthy machine, and the health and reasons of its
/// `claude` harness and of the machine.
#[test]
fn each_rule_gives_its_health_and_reason() {
    type Change = fn(&mut MachineFacts);
    /// Name, change, the harness's health and reasons, the machine's health and reasons.
    type Case = (
        &'static str,
        Change,
        Health,
        Vec<&'static str>,
        Health,
        Vec<&'static str>,
    );
    let cases: Vec<Case> = vec![
        ("healthy", |_| {}, Health::Ok, vec![], Health::Ok, vec![]),
        (
            "no token",
            |f| {
                f.tokens.remove("claude");
            },
            Health::Broken,
            vec!["no token for claude on this machine: its sessions cannot join"],
            Health::Broken,
            vec![],
        ),
        (
            "not served",
            // An expected limit: a note, not a finding (`actions/tests.rs`).
            |f| f.report.as_mut().unwrap().1.served_tools = vec!["codex".into()],
            Health::Ok,
            vec![],
            Health::Ok,
            vec![],
        ),
        (
            "binary missing",
            |f| {
                f.report
                    .as_mut()
                    .unwrap()
                    .1
                    .tools
                    .get_mut("claude")
                    .unwrap()
                    .binary_found = Some(false)
            },
            Health::Broken,
            vec!["the host daemon does not find the claude command: a wake cannot start it"],
            Health::Broken,
            vec![],
        ),
        (
            // Not used here: a note, not a finding (`actions/tests.rs`).
            "never signalled",
            |f| f.signals.clear(),
            Health::Ok,
            vec![],
            Health::Ok,
            vec![],
        ),
        (
            "quiet for two days",
            |f| {
                f.signals.insert("claude".into(), NOW - 2 * 86_400);
            },
            Health::Unknown,
            vec!["no signal from a session for 2 d"],
            Health::Unknown,
            vec![],
        ),
        (
            "last wake failed",
            |f| {
                f.wakes.insert(
                    "claude".into(),
                    wake(WakeState::Pending, 1, Some("exit status 1")),
                );
            },
            Health::Degraded,
            vec!["the last wake failed: exit status 1"],
            Health::Degraded,
            vec![],
        ),
        (
            "last wake given up",
            |f| {
                f.wakes
                    .insert("claude".into(), wake(WakeState::Expired, 3, None));
            },
            Health::Degraded,
            vec!["the last wake was given up"],
            Health::Degraded,
            vec![],
        ),
        (
            "last wake woken",
            |f| {
                f.wakes
                    .insert("claude".into(), wake(WakeState::Done, 0, Some("woken")));
            },
            Health::Ok,
            vec![],
            Health::Ok,
            vec![],
        ),
        (
            "daemon stale",
            |f| f.last_poll = Some(NOW - 3 * 3600),
            Health::Ok,
            vec![],
            Health::Degraded,
            vec!["the host daemon has not asked for work for 3 h: idle sessions are not woken"],
        ),
        (
            "daemon never seen",
            |f| {
                f.last_poll = None;
                f.report = None;
            },
            Health::Ok,
            vec![],
            Health::Degraded,
            vec!["the host daemon has a token but never asked for work"],
        ),
        (
            "no daemon at all is allowed",
            |f| {
                f.tokens.remove("host");
                f.last_poll = None;
                f.report = None;
            },
            Health::Ok,
            vec![],
            Health::Ok,
            vec![],
        ),
        (
            "a failed check",
            |f| {
                f.report.as_mut().unwrap().1.checks = vec![
                    Check {
                        name: "hooks_on_path".into(),
                        ok: Some(false),
                        detail: "chappe is not on the PATH of a service".into(),
                    },
                    Check {
                        name: "wait_hook".into(),
                        ok: None,
                        detail: "no Claude Code settings".into(),
                    },
                ]
            },
            // The hooks are the harness's own: it is broken too.
            Health::Degraded,
            vec!["hooks_on_path: hooks are not on PATH"],
            Health::Degraded,
            vec!["hooks_on_path: chappe is not on the PATH of a service"],
        ),
    ];
    for (name, change, harness_health, harness_reasons, host_health_want, host_reasons) in cases {
        let mut facts = healthy();
        change(&mut facts);
        let row = host_health(&facts, NOW);
        let claude = row.harnesses.iter().find(|h| h.tool == "claude").unwrap();
        assert_eq!(claude.health, harness_health, "{name}: harness");
        assert_eq!(claude.reasons, harness_reasons, "{name}: harness reasons");
        assert_eq!(row.health, host_health_want, "{name}: machine");
        assert_eq!(row.reasons, host_reasons, "{name}: machine reasons");
    }
}

#[test]
fn the_worst_finding_counts_and_every_reason_is_listed() {
    let mut f = healthy();
    f.tokens.remove("claude");
    f.wakes
        .insert("claude".into(), wake(WakeState::Expired, 3, Some("gone")));
    let row = host_health(&f, NOW);
    assert_eq!(row.health, Health::Broken);
    assert_eq!(
        row.harnesses[0].reasons,
        vec![
            "no token for claude on this machine: its sessions cannot join",
            "the last wake was given up: gone",
        ]
    );
}

#[test]
fn harnesses_are_the_tools_with_a_token_or_a_session_and_list_their_sessions() {
    let mut f = healthy();
    // `codex` is served by the daemon, but has no token and no session: not a harness.
    f.tokens.insert("opencode".into());
    f.sessions = vec![
        session("web-2", "claude", NOW - 30, None),
        session("web-1", "claude", NOW - 3600, Some(NOW - 60)),
        session("ops-1", "antigravity", NOW - 20 * 60, None),
    ];
    let row = host_health(&f, NOW);
    let tools: Vec<&str> = row.harnesses.iter().map(|h| h.tool.as_str()).collect();
    assert_eq!(tools, vec!["antigravity", "claude", "opencode"]);
    let claude = &row.harnesses[1];
    let states: Vec<(&str, &str)> = claude
        .sessions
        .iter()
        .map(|s| (s.handle.as_str(), s.state))
        .collect();
    assert_eq!(states, vec![("web-1", "no_process"), ("web-2", "active")]);
    assert_eq!(row.harnesses[0].sessions[0].state, "idle");
}

#[test]
fn durations_are_short() {
    for (secs, want) in [
        (5, "5 s"),
        (119, "119 s"),
        (120, "2 min"),
        (7199, "119 min"),
        (7200, "2 h"),
        (172_800, "2 d"),
    ] {
        assert_eq!(duration(secs), want);
    }
}
