//! A golden test of `GET /tasks.json`: tooling depends on its shape, so the whole text is
//! compared with `tests/golden/tasks.json`, on SQLite and on PostgreSQL. The facts come in as
//! the receivers take them: GitHub and Gitea payloads (written from the forges' documentation),
//! claim comments, and a registered session.
//!
//! To regenerate after an intended change: `UPDATE_GOLDEN=1 cargo test -p chappe-bus golden`.

use serde_json::{Value, json};

use crate::forge::{Forge, GitHub, Gitea};
use crate::metrics::golden_tests::golden;
use crate::registry::NewSession;
use crate::store::{Agent, Store};

const NOW: i64 = 1_800_000_000;
const HOUR: i64 = 3600;
const DAY: i64 = 86_400;

fn payload(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn deliver(s: &Store, forge: &dyn Forge, event: &str, id: &str, p: &Value, at: i64) {
    let parsed = forge.parse(event, p);
    let task = forge.task(event, p);
    s.forge_delivery(id, parsed.as_ref(), task.as_ref(), at)
        .unwrap();
}

fn claim_comment(repo: &str, issue: i64, id: i64, agent: &str, branch: &str) -> Value {
    json!({
        "action": "created",
        "comment": {
            "id": id,
            "body": format!("<!-- agent-lock: claimed -->\n- agent: {agent}\n- branch: `{branch}`"),
        },
        "issue": {"number": issue, "title": "claimed"},
        "repository": {"full_name": repo},
    })
}

/// GitHub `acme/app`: issue 1347 in review (pull 1348 closes it), issue 7 claimed by a live
/// session, issue 8 claimed two days ago by a session gone silent, issue 9 open and assigned,
/// issue 5 closed an hour ago. Gitea `acme/web`: issue 21 claimed by an agent with no session,
/// issue 30 open. A pull request of a repository that names no project is not kept.
pub(crate) fn tasks_fixture(s: Store) -> Store {
    let gh = |name: &str| match name {
        "issue" => payload(include_str!(
            "../../tests/fixtures/webhooks/github-issues-opened.json"
        )),
        "pull" => payload(include_str!(
            "../../tests/fixtures/webhooks/github-pull_request-opened.json"
        )),
        _ => unreachable!(),
    };
    let gitea_issue = payload(include_str!(
        "../../tests/fixtures/webhooks/gitea-issues-opened.json"
    ));
    let start = NOW - 3 * DAY;
    deliver(&s, &GitHub, "issues", "d-1", &gh("issue"), start);
    deliver(
        &s,
        &GitHub,
        "pull_request",
        "d-2",
        &gh("pull"),
        NOW - 2 * HOUR,
    );
    let issue = |number: i64, title: &str, state: &str, assignee: Option<&str>| {
        let mut p = gh("issue");
        p["issue"]["number"] = json!(number);
        p["issue"]["title"] = json!(title);
        p["issue"]["state"] = json!(state);
        p["issue"]["labels"] = json!([]);
        p["issue"]["assignees"] = json!(assignee.map_or(vec![], |a| vec![json!({"login": a})]));
        p
    };
    for (n, title, state, assignee, at) in [
        (7, "Add <b>dark</b> mode & more", "open", None, start + HOUR),
        (8, "Retry the upload", "open", None, start + 2 * HOUR),
        (9, "Write the guide", "open", Some("carol"), NOW - DAY),
        (5, "Old crash", "closed", None, NOW - HOUR),
        (4, "Closed long ago", "closed", None, NOW - 2 * DAY),
    ] {
        deliver(
            &s,
            &GitHub,
            "issues",
            &format!("d-i{n}"),
            &issue(n, title, state, assignee),
            at,
        );
    }
    deliver(&s, &Gitea, "issues", "d-g1", &gitea_issue, NOW - DAY);
    let mut web30 = gitea_issue.clone();
    web30["issue"]["number"] = json!(30);
    web30["issue"]["title"] = json!("Tidy the footer");
    web30["issue"]["assignees"] = Value::Null;
    web30["issue"]["labels"] = Value::Null;
    deliver(&s, &Gitea, "issues", "d-g2", &web30, NOW - 5 * HOUR);
    let mut nameless = gh("pull");
    nameless["repository"]["full_name"] = json!("acme/---");
    deliver(&s, &GitHub, "pull_request", "d-x", &nameless, NOW);

    let claim = |id: &str, repo, issue, cid, agent, branch, at| {
        let c = claim_comment(repo, issue, cid, agent, branch);
        deliver(&s, &Gitea, "issue_comment", id, &c, at);
    };
    claim(
        "c-1",
        "acme/app",
        7,
        101,
        "claude@host-a",
        "feat/dark",
        NOW - 5 * HOUR,
    );
    claim(
        "c-2",
        "acme/app",
        8,
        102,
        "codex@host-b",
        "fix/upload",
        NOW - 2 * DAY,
    );
    claim(
        "c-3",
        "acme/web",
        21,
        103,
        "claude@host-b",
        "fix/login",
        NOW - HOUR,
    );

    let agent = |machine: &str, tool: &str| Agent {
        machine: machine.into(),
        tool: tool.into(),
    };
    let session = |a: &Agent, branch: &str, at: i64| {
        let new = NewSession {
            roles: vec!["dev".into()],
            project: "app".into(),
            branch: Some(branch.into()),
            ..NewSession::default()
        };
        s.register(a, new, at).unwrap();
    };
    session(&agent("host-a", "claude"), "feat/dark", NOW - 10 * 60);
    session(&agent("host-b", "codex"), "fix/upload", NOW - 30 * HOUR);
    s
}

/// Handles end in a random id; it is replaced. Nothing else is.
fn check_golden(s: &Store) {
    let mut view = s.task_board(NOW, true, None).unwrap();
    for task in view.projects.iter_mut().flat_map(|p| p.tasks.iter_mut()) {
        if let Some(owner) = task.owner.as_mut()
            && owner.kind == super::board::OwnerKind::Session
        {
            let role = owner.name.rsplit_once('-').unwrap().0;
            owner.name = format!("{role}-<id>");
        }
    }
    golden(
        "tasks.json",
        &(serde_json::to_string_pretty(&view).unwrap() + "\n"),
    );
}

#[test]
fn tasks_json_matches_the_golden_file() {
    check_golden(&tasks_fixture(Store::open_in_memory().unwrap()));
}

/// The same file on PostgreSQL. Skipped (with a note) when no server is set, as the other
/// PostgreSQL tests are.
#[test]
fn tasks_json_matches_the_golden_file_on_postgres() {
    use crate::config::Database;
    use crate::storage::PostgresTestDb;

    let Some(db) = PostgresTestDb::new() else {
        return;
    };
    let store = Store::open_db(&Database::parse(&db.url()).unwrap()).unwrap();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        // The file is written from SQLite only; here it is only compared.
        return;
    }
    check_golden(&tasks_fixture(store));
}

#[test]
fn one_project_alone_and_an_empty_board() {
    let s = tasks_fixture(Store::open_in_memory().unwrap());
    let web = s.task_board(NOW, true, Some("web")).unwrap();
    assert_eq!(web.projects.len(), 1);
    assert_eq!(web.projects[0].project, "web");
    let empty = Store::open_in_memory().unwrap();
    let view = empty.task_board(NOW, false, None).unwrap();
    assert_eq!(view.seen_since, None);
    assert!(view.projects.is_empty() && !view.receiving);
}
