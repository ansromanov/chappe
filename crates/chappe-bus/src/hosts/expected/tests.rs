use super::*;
use crate::hosts::actions::summary;
use crate::hosts::health::{DaemonStatus, Health, MachineFacts, host_health};

const NOW: i64 = 1_800_000_000;

fn known(machine: &str) -> HostRow {
    let f = MachineFacts {
        machine: machine.into(),
        tokens: ["claude".to_string()].into(),
        signals: [("claude".to_string(), NOW - 60)].into(),
        ..MachineFacts::default()
    };
    host_health(&f, NOW)
}

fn names(rows: &[HostRow]) -> Vec<&str> {
    rows.iter().map(|r| r.machine.as_str()).collect()
}

fn list(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

/// Known machines, the expected list, the rows after, and of those the never-joined ones.
type Case = (
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
    &'static [&'static str],
);

#[test]
fn table() {
    let cases: [Case; 7] = [
        (&["host-a"], &["host-a"], &["host-a"], &[]),
        (&[], &["host-b"], &["host-b"], &["host-b"]),
        (&["host-a"], &["host-b"], &["host-a", "host-b"], &["host-b"]),
        (&["host-a"], &[], &["host-a"], &[]),
        (&[], &[], &[], &[]),
        (&[], &["host-b", "host-b"], &["host-b"], &["host-b"]),
        (&[], &["Host-B", "host-b"], &["host-b"], &["host-b"]),
    ];
    for (have, want, rows, never) in cases {
        let out = with_expected(have.iter().map(|m| known(m)).collect(), &list(want));
        assert_eq!(names(&out), rows, "{have:?} + {want:?}");
        let got: Vec<&str> = out
            .iter()
            .filter(|r| r.never_joined)
            .map(|r| r.machine.as_str())
            .collect();
        assert_eq!(got, never, "{have:?} + {want:?}");
    }
}

#[test]
fn a_known_machine_keeps_its_row_untouched() {
    let before = known("host-a");
    let out = with_expected(vec![before.clone()], &list(&["host-a", "HOST-A"]));
    assert_eq!(out, vec![before]);
}

#[test]
fn the_rows_are_sorted_by_machine() {
    let out = with_expected(vec![known("host-a")], &list(&["host-c", "host-b"]));
    assert_eq!(names(&out), ["host-a", "host-b", "host-c"]);
}

#[test]
fn a_never_joined_row_is_broken_and_needs_the_one_action() {
    let out = with_expected(vec![], &list(&["host-b"]));
    let row = &out[0];
    assert!(row.never_joined);
    assert_eq!(row.health, Health::Broken);
    assert_eq!(row.daemon.status, DaemonStatus::None);
    assert!(row.harnesses.is_empty() && row.checks.is_empty());
    assert_eq!(row.actions.len(), 1);
    assert_eq!(
        row.actions[0].text,
        "never joined: install chappe-host and issue a token for this machine"
    );
    let s = summary(&out);
    assert_eq!((s.machines_total, s.machines_need_action), (1, 1));
    assert_eq!(s.actions[0].machine, "host-b");
}
