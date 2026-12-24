use super::*;
use crate::storage::StoredTask;
use crate::tasks::facts::TaskFact;

const NOW: i64 = 1_800_000_000;
const HOUR: i64 = 3600;

/// A name, the forge's state, its last event, the hold, whether in review, and the state shown.
type StateCase<'a> = (
    &'a str,
    ForgeState,
    i64,
    Option<Hold<'a>>,
    bool,
    Option<BoardState>,
);
/// A name, the hold, the assignees and the owner.
type OwnerCase<'a> = (&'a str, Option<Hold<'a>>, &'a [String], Option<Owner>);
/// The number, the state and the pull requests of a row.
type RowSummary = (i64, BoardState, Vec<i64>);

fn claim(issue: i64, branch: &str, agent: Option<&str>, at: i64, merged: bool) -> Claim {
    Claim {
        repo: "acme/app".into(),
        issue,
        title: format!("Issue {issue}"),
        agent: agent.map(str::to_string),
        worktree: None,
        branch: Some(branch.into()),
        merged,
        at,
    }
}

fn session(handle: &str, branch: &str, last_seen: i64) -> Session {
    Session {
        handle: handle.into(),
        machine: "host-a".into(),
        tool: "claude".into(),
        roles: vec!["dev".into()],
        project: "app".into(),
        issue: None,
        branch: Some(branch.into()),
        worktree: None,
        session_id: None,
        transcript: None,
        name: None,
        registered_at: last_seen,
        last_seen,
        left_at: None,
        process_gone_at: None,
        steward: false,
        activity: None,
        ephemeral: false,
        alive_at: None,
    }
}

#[test]
fn the_state_of_an_issue() {
    let c = claim(1, "fix/a", Some("claude@host-a"), NOW - 2 * DAY_SECS, false);
    let fresh_claim = claim(1, "fix/a", None, NOW - HOUR, false);
    let live = session("dev-1", "fix/a", NOW - HOUR);
    let silent = session("dev-1", "fix/a", NOW - DAY_SECS - 1);
    let with = |claim, session| Some(Hold { claim, session });
    use BoardState::*;
    use ForgeState as F;
    #[rustfmt::skip]
    let cases: &[StateCase<'_>] = &[
        ("open, nobody", F::Open, NOW - 9 * DAY_SECS, None, false, Some(Open)),
        ("a live session holds it", F::Open, NOW, with(&c, Some(&live)), false, Some(Claimed)),
        ("its session is silent for a day", F::Open, NOW, with(&c, Some(&silent)), false, Some(Stale)),
        ("an old claim, no session", F::Open, NOW, with(&c, None), false, Some(Stale)),
        ("a fresh claim, no session yet", F::Open, NOW, with(&fresh_claim, None), false, Some(Claimed)),
        ("an open pull request closes it", F::Open, NOW, None, true, Some(InReview)),
        ("in review beats a stale claim", F::Open, NOW, with(&c, None), true, Some(InReview)),
        ("closed an hour ago", F::Closed, NOW - HOUR, None, false, Some(Closed)),
        ("closed, claims do not matter", F::Closed, NOW - HOUR, with(&c, Some(&live)), true, Some(Closed)),
        ("closed two days ago is not shown", F::Closed, NOW - 2 * DAY_SECS, None, false, None),
    ];
    for (name, state, updated, hold, review, want) in cases {
        assert_eq!(
            board_state(*state, *updated, *hold, *review, NOW),
            *want,
            "{name}"
        );
    }
}

#[test]
fn the_owner_of_an_issue() {
    let named = claim(1, "fix/a", Some("claude@host-a"), NOW, false);
    let unnamed = claim(1, "fix/a", None, NOW, false);
    let s = session("dev-7", "fix/a", NOW);
    let people = vec!["alice".to_string(), "bob".to_string()];
    let own = |kind, name: &str| {
        Some(Owner {
            kind,
            name: name.into(),
        })
    };
    let hold = |claim, session| Some(Hold { claim, session });
    #[rustfmt::skip]
    let cases: &[OwnerCase<'_>] = &[
        ("the session of the claim", hold(&named, Some(&s)), &people, own(OwnerKind::Session, "dev-7")),
        ("the agent the claim names", hold(&named, None), &people, own(OwnerKind::Claim, "claude@host-a")),
        ("a claim naming nobody falls to the assignees", hold(&unnamed, None), &people, own(OwnerKind::Assignee, "alice, bob")),
        ("no claim: the assignees", None, &people, own(OwnerKind::Assignee, "alice, bob")),
        ("nobody", None, &[], None),
    ];
    for (name, hold, assignees, want) in cases {
        assert_eq!(owner(*hold, assignees), *want, "{name}");
    }
}

#[test]
fn the_hold_is_the_newest_unmerged_claim_and_its_most_recent_session() {
    let claims = [
        claim(1, "fix/old", None, NOW - 10, false),
        claim(1, "fix/new", None, NOW - 5, false),
        claim(1, "fix/merged", None, NOW, true),
        claim(2, "fix/other", None, NOW, false),
    ];
    let sessions = [
        session("dev-1", "fix/new", NOW - 50),
        session("dev-2", "fix/new", NOW - 20),
        session("dev-3", "fix/old", NOW),
    ];
    let h = hold_of("acme/app", 1, &claims, &sessions).unwrap();
    assert_eq!(h.claim.branch.as_deref(), Some("fix/new"));
    assert_eq!(h.session.unwrap().handle, "dev-2");
    assert!(hold_of("acme/other", 1, &claims, &sessions).is_none());
    // A claim whose branch was merged holds nothing.
    let merged = [claim(3, "fix/m", None, NOW, true)];
    assert!(hold_of("acme/app", 3, &merged, &sessions).is_none());
}

fn task(repo: &str, number: i64, kind: TaskKind, state: ForgeState, closes: &[i64]) -> StoredTask {
    StoredTask {
        fact: TaskFact {
            forge: "github".into(),
            repo: repo.into(),
            number,
            kind,
            title: format!("Task {number}"),
            state,
            assignees: vec![],
            labels: vec![],
            closes: closes.to_vec(),
        },
        first_seen: NOW - DAY_SECS,
        updated_at: NOW - HOUR,
    }
}

#[test]
fn the_board_groups_issues_by_project_and_lists_the_pulls_that_close_them() {
    use ForgeState as F;
    use TaskKind as K;
    let tasks = [
        task("acme/app", 3, K::Issue, F::Open, &[]),
        task("acme/app", 1, K::Issue, F::Open, &[]),
        task("acme/app", 2, K::Issue, F::Open, &[]),
        task("acme/app", 10, K::Pull, F::Open, &[1]),
        task("acme/app", 11, K::Pull, F::Merged, &[1, 3]),
        // The same number in another repository is another issue.
        task("acme/lib", 12, K::Pull, F::Open, &[2]),
        task("acme/lib", 2, K::Issue, F::Closed, &[]),
        task("other/App Two", 5, K::Issue, F::Open, &[]),
    ];
    let claims = [claim(2, "fix/two", None, NOW - HOUR, false)];
    let board = board(&tasks, &claims, &[], NOW);
    let summary: Vec<(String, Vec<RowSummary>)> = board
        .iter()
        .map(|p| {
            let rows = p
                .tasks
                .iter()
                .map(|t| (t.number, t.state, t.pulls.clone()))
                .collect();
            (p.project.clone(), rows)
        })
        .collect();
    use BoardState::*;
    assert_eq!(
        summary,
        vec![
            (
                "app".into(),
                vec![
                    (2, Claimed, vec![]),
                    (1, InReview, vec![10, 11]),
                    (3, Open, vec![11])
                ]
            ),
            ("app-two".into(), vec![(5, Open, vec![])]),
            ("lib".into(), vec![(2, Closed, vec![12])]),
        ]
    );
}

#[test]
fn an_issue_of_another_forge_is_not_closed_by_a_pull_of_this_one() {
    let mut pull = task("acme/app", 10, TaskKind::Pull, ForgeState::Open, &[1]);
    pull.fact.forge = "gitea".into();
    let tasks = [
        task("acme/app", 1, TaskKind::Issue, ForgeState::Open, &[]),
        pull,
    ];
    let b = board(&tasks, &[], &[], NOW);
    assert_eq!(b[0].tasks[0].state, BoardState::Open);
    assert!(b[0].tasks[0].pulls.is_empty());
}
