use super::*;
use crate::tasks::board::{Owner, ProjectTasks};

const NOW: i64 = 1_800_000_000;

fn row(number: i64, state: BoardState, owner: Option<Owner>) -> TaskRow {
    TaskRow {
        forge: "github".into(),
        repo: "acme/app".into(),
        number,
        title: "Fix <script>alert(1)</script> & co".into(),
        state,
        owner,
        assignees: vec![],
        labels: vec!["<b>bug</b>".into()],
        pulls: vec![12],
        updated_at: NOW - 120,
    }
}

fn view(receiving: bool, seen_since: Option<i64>, projects: Vec<ProjectTasks>) -> TasksView {
    TasksView {
        now: NOW,
        receiving,
        seen_since,
        projects,
    }
}

fn page(v: &TasksView, project: Option<&str>) -> String {
    tasks_page(&Nav::from(vec![]), v, project, &[])
}

#[test]
fn every_text_is_escaped_and_links_go_to_the_forge() {
    let owner = Owner {
        kind: OwnerKind::Claim,
        name: "<img src=x>".into(),
    };
    let v = view(
        true,
        Some(NOW - 86_400),
        vec![ProjectTasks {
            project: "app<x>".into(),
            tasks: vec![row(7, BoardState::Stale, Some(owner))],
        }],
    );
    let html = page(&v, None);
    assert!(!html.contains("<script>") && !html.contains("<img") && !html.contains("<b>bug"));
    assert!(
        html.contains("Fix &lt;script&gt;alert(1)&lt;/script&gt; &amp; co"),
        "{html}"
    );
    assert!(html.contains("&lt;img src=x&gt; (claim)"), "{html}");
    assert!(html.contains(r#"<a href="https://forge.example.com/acme/app/issues/7">#7</a>"#));
    assert!(html.contains(r#"<a href="https://forge.example.com/acme/app/issues/12">#12</a>"#));
    assert!(
        html.contains(r#"<a href="/tasks/app%3Cx%3E">app&lt;x&gt;</a>"#),
        "{html}"
    );
    assert!(html.contains("● stale"));
    assert!(html.contains("Seen since"), "{html}");
}

#[test]
fn a_session_owner_links_to_its_page_and_nobody_says_so() {
    let session = Owner {
        kind: OwnerKind::Session,
        name: "dev-a1".into(),
    };
    let v = view(
        true,
        Some(NOW),
        vec![ProjectTasks {
            project: "app".into(),
            tasks: vec![
                row(1, BoardState::Claimed, Some(session)),
                row(2, BoardState::Open, None),
            ],
        }],
    );
    let html = page(&v, Some("app"));
    assert!(html.contains(r#"<a href="/s/dev-a1">dev-a1</a>"#), "{html}");
    assert!(html.contains("<td>nobody</td>"), "{html}");
    assert!(html.contains("<h1>Tasks · app</h1>"), "{html}");
}

#[test]
fn an_empty_board_says_how_to_fill_it() {
    let off = page(&view(false, None, vec![]), None);
    assert!(off.contains("The webhook receivers are off"), "{off}");
    assert!(off.contains("CHAPPE_WEBHOOK_SECRET"), "{off}");
    assert!(off.contains("tick <b>Issues</b>"), "{off}");
    let on = page(&view(true, None, vec![]), None);
    assert!(
        on.contains("No issue seen yet") && on.contains("tick <b>Issues</b>"),
        "{on}"
    );
    assert!(!on.contains("receivers are off"));
    let other = page(&view(true, Some(NOW), vec![]), Some("web"));
    assert!(other.contains("No issue of this project"), "{other}");
}

#[test]
fn an_empty_board_says_what_arrived_last_and_what_is_missing() {
    let seen = [("acme/old", NOW - 7200), ("acme/app", NOW - 120)].map(|(repo, last_at)| {
        crate::stats::WebhookHealth {
            repo: repo.into(),
            forge: "github".into(),
            last_at,
            ok: 3,
            failed: 1,
        }
    });
    let v = view(true, None, vec![]);
    let html = tasks_page(&Nav::from(vec![]), &v, None, &seen);
    assert!(
        html.contains("Last delivery: acme/app (github), 2 min ago"),
        "{html}"
    );
    assert!(html.contains("no issue has been kept from them"), "{html}");
    assert!(
        page(&v, None).contains("No delivery in the last 7 days"),
        "{}",
        page(&v, None)
    );
}
