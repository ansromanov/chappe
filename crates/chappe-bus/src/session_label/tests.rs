use super::*;

fn full() -> Facts<'static> {
    Facts {
        handle: "dev-8db8",
        name: Some("Fix the parser"),
        tool: "claude",
        machine: "host-a",
        project: "demo",
        branch: Some("fix/parser"),
        state: "active",
        last_seen: 100,
        now: 112,
        ended: false,
    }
}

/// One row of the table: the facts, then the name, whether it was built, the line and
/// the hover title expected.
struct Case {
    what: &'static str,
    facts: Facts<'static>,
    name: &'static str,
    built: bool,
    text: &'static str,
    title: &'static str,
}

#[test]
fn the_label_of_a_session_in_every_shape() {
    let cases = [
        Case {
            what: "all parts present",
            facts: full(),
            name: "Fix the parser",
            built: false,
            text: "Fix the parser · claude@host-a · demo/fix/parser",
            title: "Fix the parser · claude@host-a · demo/fix/parser · dev-8db8 · active, last signal 12 s ago",
        },
        Case {
            what: "no name: one is built, never the handle alone",
            facts: Facts {
                name: None,
                tool: "codex",
                machine: "host-b",
                handle: "dev-1234",
                ..full()
            },
            name: "codex on host-b, demo/fix/parser",
            built: true,
            text: "codex on host-b, demo/fix/parser · codex@host-b · demo/fix/parser",
            title: "codex on host-b, demo/fix/parser · codex@host-b · demo/fix/parser · dev-1234 · active, last signal 12 s ago",
        },
        Case {
            what: "a blank name counts as none",
            facts: Facts {
                name: Some("  "),
                ..full()
            },
            name: "claude on host-a, demo/fix/parser",
            built: true,
            text: "claude on host-a, demo/fix/parser · claude@host-a · demo/fix/parser",
            title: "claude on host-a, demo/fix/parser · claude@host-a · demo/fix/parser · dev-8db8 · active, last signal 12 s ago",
        },
        Case {
            what: "no branch: written as missing",
            facts: Facts {
                branch: None,
                ..full()
            },
            name: "Fix the parser",
            built: false,
            text: "Fix the parser · claude@host-a · demo/no branch",
            title: "Fix the parser · claude@host-a · demo/no branch · dev-8db8 · active, last signal 12 s ago",
        },
        Case {
            what: "a subagent: no name and no parent known, nothing invented",
            facts: Facts {
                name: None,
                handle: "dev-sub1",
                state: "idle",
                last_seen: 0,
                now: 3_600,
                ..full()
            },
            name: "claude on host-a, demo/fix/parser",
            built: true,
            text: "claude on host-a, demo/fix/parser · claude@host-a · demo/fix/parser",
            title: "claude on host-a, demo/fix/parser · claude@host-a · demo/fix/parser · dev-sub1 · idle, last signal 60 min ago",
        },
        Case {
            what: "empty tool, machine, project and branch",
            facts: Facts {
                name: None,
                tool: "",
                machine: " ",
                project: "",
                branch: Some(""),
                ..full()
            },
            name: "unknown tool on unknown machine, no project/no branch",
            built: true,
            text: "unknown tool on unknown machine, no project/no branch · unknown tool@unknown machine · no project/no branch",
            title: "unknown tool on unknown machine, no project/no branch · unknown tool@unknown machine · no project/no branch · dev-8db8 · active, last signal 12 s ago",
        },
        Case {
            what: "an ended session says so, whatever its state",
            facts: Facts {
                ended: true,
                state: "gone",
                last_seen: 0,
                now: 2 * 86_400,
                ..full()
            },
            name: "Fix the parser",
            built: false,
            text: "Fix the parser · claude@host-a · demo/fix/parser",
            title: "Fix the parser · claude@host-a · demo/fix/parser · dev-8db8 · ended, last signal 2 d ago",
        },
    ];
    for c in cases {
        let l = label(&c.facts);
        assert_eq!(l.name, c.name, "{}", c.what);
        assert_eq!(l.built, c.built, "{}", c.what);
        assert_eq!(l.text, c.text, "{}", c.what);
        assert_eq!(l.title, c.title, "{}", c.what);
        assert_eq!(l.handle, c.facts.handle, "{}", c.what);
    }
}

#[test]
fn the_parts_are_given_one_by_one() {
    let l = label(&Facts {
        branch: None,
        state: "no_process",
        ..full()
    });
    assert_eq!(l.agent, "claude@host-a");
    assert_eq!(l.place, "demo/no branch");
    assert_eq!(
        (l.tool.as_str(), l.machine.as_str(), l.project.as_str()),
        ("claude", "host-a", "demo")
    );
    assert_eq!(l.branch, "no branch");
    assert_eq!(l.state, "no process");
    assert_eq!(l.signal, "12 s ago");
}

#[test]
fn the_facts_of_a_registered_session() {
    let s = Session {
        handle: "dev-1".into(),
        machine: "host-a".into(),
        tool: "opencode".into(),
        roles: vec![],
        project: "demo".into(),
        issue: None,
        branch: Some("main".into()),
        worktree: None,
        session_id: None,
        transcript: None,
        name: None,
        registered_at: 0,
        last_seen: 0,
        left_at: Some(5),
        process_gone_at: None,
        steward: false,
        activity: None,
        ephemeral: false,
        alive_at: None,
    };
    let l = label(&Facts::of(&s, 10));
    assert_eq!(l.name, "opencode on host-a, demo/main");
    assert_eq!(l.state, "ended");
}
