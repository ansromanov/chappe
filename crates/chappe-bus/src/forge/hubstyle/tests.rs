//! The facts of tasks read from payloads of GitHub and Gitea. The payloads in
//! `tests/fixtures/webhooks` are written from the forges' documentation, not recorded from live
//! deliveries (see the README there).

use serde_json::{Value, json};

use crate::forge::{Forge, GitHub, GitLab, Gitea};
use crate::tasks::facts::{ForgeState, TaskChange, TaskFact, TaskKind};

fn fixture(name: &str) -> Value {
    let text = match name {
        "github-issues-opened" => {
            include_str!("../../../tests/fixtures/webhooks/github-issues-opened.json")
        }
        "github-issues-closed" => {
            include_str!("../../../tests/fixtures/webhooks/github-issues-closed.json")
        }
        "github-pull_request-opened" => {
            include_str!("../../../tests/fixtures/webhooks/github-pull_request-opened.json")
        }
        "github-pull_request-closed-merged" => {
            include_str!("../../../tests/fixtures/webhooks/github-pull_request-closed-merged.json")
        }
        "gitea-issues-opened" => {
            include_str!("../../../tests/fixtures/webhooks/gitea-issues-opened.json")
        }
        "gitea-issues-closed" => {
            include_str!("../../../tests/fixtures/webhooks/gitea-issues-closed.json")
        }
        "gitea-pull_request-opened" => {
            include_str!("../../../tests/fixtures/webhooks/gitea-pull_request-opened.json")
        }
        _ => panic!("no fixture {name}"),
    };
    serde_json::from_str(text).unwrap()
}

#[allow(clippy::too_many_arguments)]
fn seen(
    forge: &str,
    repo: &str,
    number: i64,
    kind: TaskKind,
    title: &str,
    state: ForgeState,
    assignees: &[&str],
    labels: &[&str],
    closes: &[i64],
) -> Option<TaskChange> {
    let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect();
    Some(TaskChange::Seen(TaskFact {
        forge: forge.into(),
        repo: repo.into(),
        number,
        kind,
        title: title.into(),
        state,
        assignees: own(assignees),
        labels: own(labels),
        closes: closes.to_vec(),
    }))
}

#[test]
fn github_payloads_become_task_facts() {
    use ForgeState::*;
    use TaskKind::*;
    #[rustfmt::skip]
    let cases: &[(&str, &str, Option<TaskChange>)] = &[
        ("issues", "github-issues-opened",
         seen("github", "acme/app", 1347, Issue, "Found a bug", Open, &["bob"], &["bug", "good first issue"], &[])),
        ("issues", "github-issues-closed",
         seen("github", "acme/app", 1347, Issue, "Found a bug", Closed, &[], &[], &[])),
        ("pull_request", "github-pull_request-opened",
         seen("github", "acme/app", 1348, Pull, "Fix the bug", Open, &[], &["bug"], &[1347])),
        ("pull_request", "github-pull_request-closed-merged",
         seen("github", "acme/app", 1348, Pull, "Fix the bug", Merged, &[], &[], &[1347])),
        // The event name decides what is read, not the payload's shape.
        ("issue_comment", "github-issues-opened", None),
        ("release", "github-pull_request-opened", None),
    ];
    for (event, name, want) in cases {
        assert_eq!(GitHub.task(event, &fixture(name)), *want, "{event} {name}");
    }
}

#[test]
fn gitea_payloads_become_task_facts() {
    use ForgeState::*;
    use TaskKind::*;
    #[rustfmt::skip]
    let cases: &[(&str, &str, Option<TaskChange>)] = &[
        ("issues", "gitea-issues-opened",
         seen("gitea", "acme/web", 21, Issue, "Login page breaks on narrow screens", Open, &["bob", "carol"], &["kind/bug"], &[])),
        // Gitea sends `null` for an empty list.
        ("issues", "gitea-issues-closed",
         seen("gitea", "acme/web", 21, Issue, "Login page breaks on narrow screens", Closed, &[], &[], &[])),
        ("pull_request", "gitea-pull_request-opened",
         seen("gitea", "acme/web", 22, Pull, "Fix the login page (fixes #21)", Open, &[], &[], &[21])),
        // Gitea names assignment and labelling events apart; they carry the same issue.
        ("issue_assign", "gitea-issues-opened",
         seen("gitea", "acme/web", 21, Issue, "Login page breaks on narrow screens", Open, &["bob", "carol"], &["kind/bug"], &[])),
        ("pull_request_label", "gitea-pull_request-opened",
         seen("gitea", "acme/web", 22, Pull, "Fix the login page (fixes #21)", Open, &[], &[], &[21])),
    ];
    for (event, name, want) in cases {
        assert_eq!(Gitea.task(event, &fixture(name)), *want, "{event} {name}");
    }
}

#[test]
fn a_deleted_or_transferred_issue_is_gone() {
    for action in ["deleted", "transferred"] {
        let mut p = fixture("github-issues-opened");
        p["action"] = json!(action);
        assert_eq!(
            GitHub.task("issues", &p),
            Some(TaskChange::Gone {
                forge: "github".into(),
                repo: "acme/app".into(),
                number: 1347,
                kind: TaskKind::Issue,
            }),
            "{action}"
        );
    }
}

#[test]
fn what_is_not_a_task_is_none() {
    let issue = fixture("github-issues-opened");
    let mut no_repo = issue.clone();
    no_repo["repository"] = Value::Null;
    let mut no_number = issue.clone();
    no_number["issue"]["number"] = Value::Null;
    let mut odd_state = issue.clone();
    odd_state["issue"]["state"] = json!("draft");
    // Gitea's `issues` event for a pull request: its `pull_request` events carry it.
    let mut a_pull = fixture("gitea-issues-opened");
    a_pull["issue"]["pull_request"] = json!({"merged": false});
    for (name, forge, payload) in [
        ("no repository", &GitHub as &dyn Forge, &no_repo),
        ("no number", &GitHub, &no_number),
        ("an unknown state", &GitHub, &odd_state),
        ("an issue that is a pull request", &Gitea, &a_pull),
    ] {
        assert_eq!(forge.task("issues", payload), None, "{name}");
    }
    // GitLab keeps what it has: it feeds no board.
    assert_eq!(GitLab.task("issues", &issue), None);
}

#[test]
fn a_task_is_bounded() {
    let mut p = fixture("github-issues-opened");
    p["issue"]["title"] = json!("x".repeat(1000));
    let many: Vec<Value> = (0..50)
        .map(|n| json!({"login": format!("user-{n}")}))
        .collect();
    p["issue"]["assignees"] = Value::Array(many);
    let Some(TaskChange::Seen(f)) = GitHub.task("issues", &p) else {
        panic!("not seen");
    };
    assert_eq!(
        f.title.chars().count(),
        crate::tasks::facts::MAX_TITLE_CHARS
    );
    assert_eq!(f.assignees.len(), crate::tasks::facts::MAX_NAMES);
}
