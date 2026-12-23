use super::*;
use crate::hosts::actions::summary;
use crate::hosts::expected::with_expected;
use crate::hosts::health::{MachineFacts, host_health};
use crate::hosts::report::{Check, HostReport, ToolReport};

const NOW: i64 = 1_800_000_000;

fn facts(machine: &str) -> MachineFacts {
    MachineFacts {
        machine: machine.into(),
        tokens: ["claude", "host"].map(String::from).into(),
        last_poll: Some(NOW - 30),
        report: Some((
            NOW - 30,
            HostReport {
                version: "1.0.0".into(),
                os: "linux".into(),
                served_tools: vec!["claude".into()],
                tools: [(
                    "claude".to_string(),
                    ToolReport {
                        binary_found: Some(true),
                    },
                )]
                .into(),
                checks: vec![],
            },
        )),
        signals: [("claude".to_string(), NOW - 600)].into(),
        ..MachineFacts::default()
    }
}

fn page(machines: Vec<MachineFacts>) -> String {
    let hosts: Vec<HostRow> = machines.iter().map(|f| host_health(f, NOW)).collect();
    let view = HostsView {
        webhooks: Vec::new(),
        repositories: vec![],
        now: NOW,
        summary: summary(&hosts),
        hosts,
    };
    hosts_page(&Nav::from(vec![]), &view)
}

#[test]
fn all_ok_shows_the_summary_line_and_no_action() {
    let html = page(vec![facts("host-a"), facts("host-b")]);
    assert!(
        html.contains(r#"<section class="summary"><p>2 machines ok · 0 need action</p></section>"#),
        "{html}"
    );
    assert!(!html.contains(r#"class="actions""#), "{html}");
}

#[test]
fn the_summary_lists_each_action_by_machine_escaped() {
    let mut old = facts("host-<b>");
    old.report = None;
    let mut checks = facts("host-c");
    checks.report.as_mut().unwrap().1.checks = vec![
        Check {
            name: "host_token_file".into(),
            ok: Some(false),
            detail: "readable <by> others".into(),
        },
        Check {
            name: "wait_hook".into(),
            ok: None,
            detail: "no Claude Code settings".into(),
        },
        Check {
            name: "hooks_on_path".into(),
            ok: Some(true),
            detail: "found".into(),
        },
    ];
    let html = page(vec![facts("host-a"), old, checks]);
    for text in [
        r#"<section class="summary">"#,
        "1 machine ok · 2 need action",
        "<li><b>host-&lt;b&gt;</b> → host daemon is older than 0.8.0 and sends no report: update chappe-host</li>",
        "version: unknown (too old to report)",
        // Each check with its result, its detail and, when failed, the fix.
        "<td>host_token_file</td><td>",
        ">failed</span>",
        "readable &lt;by&gt; others",
        "chmod 600 the host token file; `chappe doctor` shows which file",
        ">not applicable</span>",
        ">ok</span>",
    ] {
        assert!(html.contains(text), "{text}: {html}");
    }
    assert!(!html.contains("<b>host-<b>"), "escaped");
}

#[test]
fn a_harness_shows_its_state_and_its_notes_quietly() {
    let mut f = facts("host-a");
    f.tokens.insert("opencode".into());
    let html = page(vec![f]);
    for text in [
        r#"<span class="health h-unknown">○ not used</span>"#,
        r#"<ul class="notes"><li>idle sessions are not woken: the host daemon has no adapter for opencode</li>"#,
        r#"<span class="health h-ok">● ok</span>"#,
    ] {
        assert!(html.contains(text), "{text}: {html}");
    }
    assert!(
        html.contains("1 machine ok · 0 need action"),
        "not used is not an action"
    );
}

#[test]
fn an_expected_machine_that_never_joined_is_a_row_and_an_action() {
    let hosts = with_expected(
        vec![host_health(&facts("host-a"), NOW)],
        &["host-a".to_string(), "host-<b>".to_string()],
    );
    let view = HostsView {
        webhooks: Vec::new(),
        repositories: vec![],
        now: NOW,
        summary: summary(&hosts),
        hosts,
    };
    let html = hosts_page(&Nav::from(vec![]), &view);
    for text in [
        "1 machine ok · 1 need action",
        r#"<span class="health h-broken">○ never joined</span>"#,
        "<li><b>host-&lt;b&gt;</b> → never joined: install chappe-host and issue a token for this machine</li>",
        r#"<p class="about">Host daemon: never joined, no token and no signal yet</p>"#,
    ] {
        assert!(html.contains(text), "{text}: {html}");
    }
    assert_eq!(
        html.matches(r#"<section class="host">"#).count(),
        2,
        "{html}"
    );
    assert!(!html.contains("● broken"), "its badge says never joined");
}

#[test]
fn each_fault_is_printed_once() {
    let mut f = facts("host-a");
    f.last_poll = Some(NOW - 7200);
    f.report.as_mut().unwrap().1.checks = vec![Check {
        name: "host_token_file".into(),
        ok: Some(false),
        detail: "readable by others".into(),
    }];
    let html = page(vec![f]);
    for text in [
        "has not asked for work",
        "readable by others",
        "chmod 600 the host token file",
    ] {
        assert_eq!(html.matches(text).count(), 1, "{text}: {html}");
    }
    assert!(html.contains("<td>host_token_file</td>"), "{html}");
}

#[test]
fn only_a_detail_that_the_action_tells_is_left_out() {
    let mut f = facts("host-a");
    f.last_poll = Some(NOW - 7200);
    f.report.as_mut().unwrap().1.checks = ["", "work"]
        .iter()
        .enumerate()
        .map(|(n, detail)| Check {
            name: ["host_token_file", "wait_hook"][n].into(),
            ok: Some(false),
            detail: (*detail).into(),
        })
        .collect();
    let html = page(vec![f]);
    assert!(!html.contains("see above"), "{html}");
    assert!(html.contains("<td>work</td>"), "{html}");
}

#[test]
fn a_refused_file_of_a_repository_is_listed_with_its_line_and_reason() {
    let view = HostsView {
        webhooks: Vec::new(),
        repositories: vec![crate::repos::RepoError {
            forge: "github".into(),
            repo: "acme/<b>".into(),
            file: ".chappe.yaml".into(),
            error: "line 2: unknown field `<i>`".into(),
        }],
        now: NOW,
        summary: summary(&[]),
        hosts: Vec::new(),
    };
    let html = hosts_page(&Nav::from(vec![]), &view);
    let item = "<li><b>acme/&lt;b&gt;</b> (github): .chappe.yaml: line 2: unknown field `&lt;i&gt;` \
                → the last good version stays in force; test it with chappe config check</li>";
    assert!(html.contains(item), "{html}");
}
