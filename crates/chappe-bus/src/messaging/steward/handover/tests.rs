//! Where a steward's notice goes, by reason and form of `to`: a table over the pure
//! [`address`](super::super::super::route::address) and
//! [`decide_route`](super::super::super::route::decide_route).

use super::super::super::*;

const T0: i64 = 1_800_000_000;
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

fn session(handle: &str, branch: Option<&str>, steward: bool) -> Session {
    Session {
        handle: handle.into(),
        machine: "host-a".into(),
        tool: if steward { "lineworker" } else { "claude" }.into(),
        roles: vec![if steward { "steward" } else { "dev" }.into()],
        project: "demo".into(),
        issue: None,
        branch: branch.map(str::to_string),
        worktree: None,
        session_id: None,
        transcript: None,
        name: None,
        registered_at: T0,
        last_seen: T0,
        left_at: None,
        process_gone_at: None,
        steward,
        activity: None,
        ephemeral: false,
        alive_at: None,
    }
}

fn fields(to: &str, reason: &str) -> Fields {
    let o = Outgoing {
        handle: "steward-1".into(),
        kind: "notice".into(),
        to: Some(to.into()),
        what: Some("the pull request is in conflict".into()),
        why: Some("it cannot merge".into()),
        pull: Some("acme/app#7".into()),
        head: Some(HEAD.into()),
        reason: Some(reason.into()),
        ..Outgoing::default()
    };
    Fields::clean(Kind::Notice, &o, 2000).unwrap()
}

/// What the route came to: (target, receivers, route field, note), or the refusal.
type Outcome = std::result::Result<
    (String, Vec<String>, Option<BranchRoute>, Option<String>),
    (&'static str, String),
>;

fn route(to: &str, reason: &str, facts: &RouteFacts) -> Outcome {
    let me = session("steward-1", None, true);
    let f = fields(to, reason);
    match decide_route(Kind::Notice, &me, &f, facts, T0) {
        Ok(r) => Ok((
            r.target,
            r.receivers.into_iter().map(|s| s.handle).collect(),
            r.branch_route,
            r.note,
        )),
        Err(SendError::Invalid(t)) => Err(("422", t)),
        Err(SendError::Unavailable(t)) => Err(("409", t)),
        Err(SendError::Refused(t)) => Err(("429", t)),
        Err(other) => panic!("{other:?}"),
    }
}

fn facts(sessions: Vec<Session>, session: Option<Session>) -> RouteFacts {
    RouteFacts {
        shown: false,
        topic_exists: true,
        project_exists: true,
        sessions,
        developers: vec![],
        dormant: None,
        issue_sessions: vec![],
        coordinators: vec![],
        any_coordinators: vec![],
        successors: vec![],
        session,
        ask: None,
    }
}

#[test]
fn a_hand_over_goes_to_the_owner_whoever_works_on_the_branch() {
    let author = session("dev-1", Some("feat/login"), false);
    let there = facts(vec![author.clone()], None);
    let nobody = facts(vec![], None);
    let meant = "Meant for: branch:demo/feat/login; a steward's hand-over goes to the owner";
    let owner = |note: Option<&str>| -> Outcome {
        Ok((
            "owner".into(),
            vec![],
            Some(BranchRoute::Owner),
            note.map(str::to_string),
        ))
    };
    let table: [(&str, &str, &RouteFacts, Outcome); 6] = [
        // The hand-over: always the owner, no receivers.
        ("owner", "handed-over", &nobody, owner(None)),
        ("owner", "handed-over", &there, owner(None)),
        (
            "branch:demo/feat/login",
            "handed-over",
            &there,
            owner(Some(meant)),
        ),
        (
            "branch:demo/feat/login",
            "handed-over",
            &nobody,
            owner(Some(meant)),
        ),
        // Another reason keeps its routing: the session on the branch, else the owner.
        (
            "branch:demo/feat/login",
            "not-merging",
            &there,
            Ok((
                "branch:demo/feat/login".into(),
                vec!["dev-1".into()],
                Some(BranchRoute::Session),
                None,
            )),
        ),
        (
            "branch:demo/feat/login",
            "not-merging",
            &nobody,
            Ok((
                "@coordinator".into(),
                vec![],
                Some(BranchRoute::Queued),
                Some("Meant for: branch:demo/feat/login, where nobody works now; queued for the coordinator".into()),
            )),
        ),
    ];
    for (to, reason, facts, want) in table {
        assert_eq!(route(to, reason, facts), want, "{reason} to {to}");
    }
}

#[test]
fn a_hand_over_takes_only_owner_or_a_branch_and_owner_takes_only_a_hand_over() {
    let author = session("dev-1", Some("feat/login"), false);
    let to_author = facts(vec![], Some(author));
    let refused = |r: Outcome, needle: &str| match r {
        Err(("422", t)) => assert!(t.contains(needle), "{t}"),
        other => panic!("expected 422 with {needle:?}, got {other:?}"),
    };
    // A hand-over to a handle, a role or a project.
    for to in ["dev-1", "@dev", "project:demo"] {
        refused(route(to, "handed-over", &to_author), "handed-over");
    }
    // `owner` for any other reason.
    for reason in ["checks-red", "main-red", "review-threads", "not-merging"] {
        refused(route("owner", reason, &to_author), "handed-over");
    }
    // The other reasons keep their routing to the author's handle.
    for reason in ["checks-red", "main-red", "review-threads", "not-merging"] {
        assert_eq!(
            route("dev-1", reason, &to_author),
            Ok(("dev-1".into(), vec!["dev-1".into()], None, None)),
            "{reason}"
        );
    }
    // A project that does not exist is 409 for a hand-over to a branch too.
    let no_project = RouteFacts {
        project_exists: false,
        ..facts(vec![], None)
    };
    match route("branch:nope/feat/x", "handed-over", &no_project) {
        Err(("409", t)) => assert!(t.contains("no project nope"), "{t}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_hand_over_has_its_own_line() {
    let f = fields("owner", "handed-over");
    let line = f.pull.as_ref().unwrap().line();
    assert_eq!(
        line,
        "acme/app#7 at 0123456789ab: the steward gives up on the pull request"
    );
}
