//! A message to a branch whose session left: it goes to the dormant claim, and the host of the
//! claim's machine is asked to resume the session. The whole path through the store, with a
//! clock the test moves.

use super::super::*;
use crate::dormant::DORMANT_SECS;
use crate::registry::{GONE_AFTER_SECS, NewSession};
use crate::wakes::WakeOutcome;

const T0: i64 = 1_800_000_000;
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const BRANCH: &str = "feat/login";
const TO: &str = "branch:demo/feat/login";

fn agent(machine: &str, tool: &str) -> Agent {
    Agent {
        machine: machine.into(),
        tool: tool.into(),
    }
}

fn dev() -> Agent {
    agent("host-a", "claude")
}

fn host() -> Agent {
    agent("host-a", "host")
}

fn bot() -> Agent {
    agent("ci", "lineworker")
}

fn store() -> Store {
    let mut s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["all".into(), "demo".into()]).unwrap();
    s.set_steward_tools(&["lineworker".into()], T0).unwrap();
    s
}

fn register(s: &Store, a: &Agent, role: &str, branch: Option<&str>, id: Option<&str>) -> String {
    let new = NewSession {
        roles: vec![role.into()],
        project: "demo".into(),
        branch: branch.map(str::to_string),
        worktree: id.map(|i| format!("/work/{i}")),
        session_id: id.map(str::to_string),
        transcript: id.map(|i| format!("/t/{i}.jsonl")),
        ..NewSession::default()
    };
    s.register(a, new, T0).unwrap().handle
}

fn steward_notice(from: &str, reason: &str, head: &str) -> Outgoing {
    Outgoing {
        handle: from.into(),
        kind: "notice".into(),
        to: Some(TO.into()),
        what: Some("the required check `tests` failed".into()),
        why: Some("lineworker waits for a green check".into()),
        link: Some("https://forge.example/acme/app/pull/7".into()),
        pull: Some("acme/app#7".into()),
        head: Some(head.into()),
        reason: Some(reason.into()),
        ..Outgoing::default()
    }
}

fn pending_wakes(s: &Store, handle: &str) -> i64 {
    s.conn()
        .query_row(
            "SELECT COUNT(*) FROM wakes WHERE handle = ?1 AND state = 'pending'",
            [handle],
            |r| r.get(0),
        )
        .unwrap()
}

fn target_of(s: &Store, id: i64) -> String {
    s.conn()
        .query_row("SELECT target FROM messages WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .unwrap()
}

#[test]
fn a_notice_to_a_branch_whose_session_left_resumes_that_session_until_the_claim_expires() {
    let s = store();
    let steward = register(&s, &bot(), "steward", None, None);
    let author = register(&s, &dev(), "dev", Some(BRANCH), Some("sid-login"));
    let left = T0 + 60;
    s.leave(&dev(), &author, left).unwrap();
    s.host_is_up("host-a", left + 100);

    let sent = s
        .send(
            &bot(),
            steward_notice(&steward, "checks-red", HEAD),
            left + 100,
        )
        .unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Dormant));
    assert_eq!(sent.wake, Some(WakeOutcome::Requested));
    let receivers: Vec<&str> = sent.receivers.iter().map(|r| r.handle.as_str()).collect();
    assert_eq!(receivers, [author.as_str()]);
    assert_eq!(target_of(&s, sent.id.unwrap()), TO);
    assert_eq!(pending_wakes(&s, &author), 1);

    // The host of the machine gets a job that resumes that session where it worked.
    let jobs = s.claim_wakes(&host(), left + 110).unwrap();
    assert_eq!(jobs.len(), 1);
    let job = &jobs[0];
    assert_eq!(job.handle, author);
    assert_eq!(job.session_id.as_deref(), Some("sid-login"));
    assert_eq!(job.worktree.as_deref(), Some("/work/sid-login"));
    assert_eq!(job.transcript.as_deref(), Some("/t/sid-login.jsonl"));
    assert_eq!(job.message_ids, [sent.id.unwrap()]);
    assert!(job.text.contains("the required check `tests` failed"));
}

#[test]
fn a_claim_is_resumed_once_and_a_second_notice_goes_to_the_owner() {
    let s = store();
    let steward = register(&s, &bot(), "steward", None, None);
    let author = register(&s, &dev(), "dev", Some(BRANCH), Some("sid-login"));
    let left = T0 + 60;
    s.leave(&dev(), &author, left).unwrap();
    s.host_is_up("host-a", left + 100);
    s.send(
        &bot(),
        steward_notice(&steward, "checks-red", HEAD),
        left + 100,
    )
    .unwrap();
    let job = s.claim_wakes(&host(), left + 110).unwrap().remove(0);
    s.finish_wake(
        &host(),
        job.id,
        crate::wakes::Finish::Delivered {
            message_ids: job.message_ids.clone(),
        },
        left + 120,
    )
    .unwrap();

    s.host_is_up("host-a", left + 4000);
    let again = s
        .send(
            &bot(),
            steward_notice(&steward, "not-merging", HEAD),
            left + 4000,
        )
        .unwrap();
    assert_eq!(again.route, Some(BranchRoute::Owner));
    assert!(again.receivers.is_empty());
    assert_eq!(target_of(&s, again.id.unwrap()), OWNER);
    assert_eq!(pending_wakes(&s, &author), 0);
}

#[test]
fn without_a_host_on_its_machine_the_notice_goes_to_the_owner_as_before() {
    let s = store();
    let steward = register(&s, &bot(), "steward", None, None);
    let author = register(&s, &dev(), "dev", Some(BRANCH), Some("sid-login"));
    s.leave(&dev(), &author, T0 + 60).unwrap();
    let sent = s
        .send(
            &bot(),
            steward_notice(&steward, "checks-red", HEAD),
            T0 + 100,
        )
        .unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Owner));
    assert_eq!(pending_wakes(&s, &author), 0);
    assert!(
        sent.text.contains("where nobody works now"),
        "{}",
        sent.text
    );
}

#[test]
fn after_the_claim_expires_a_notice_goes_to_the_project_as_today() {
    let s = store();
    let steward = register(&s, &bot(), "steward", None, None);
    let author = register(&s, &dev(), "dev", Some(BRANCH), Some("sid-login"));
    let left = T0 + 60;
    s.leave(&dev(), &author, left).unwrap();
    let late = left + DORMANT_SECS;
    s.host_is_up("host-a", late);
    let sent = s
        .send(&bot(), steward_notice(&steward, "checks-red", HEAD), late)
        .unwrap();
    // No developer to offer it to either, no coordinator live: queued for one, as without a claim.
    assert_eq!(sent.route, Some(BranchRoute::Queued));
    assert_eq!(pending_wakes(&s, &author), 0);
}

#[test]
fn a_session_that_registers_on_the_branch_again_takes_the_claim_over() {
    let s = store();
    let steward = register(&s, &bot(), "steward", None, None);
    let first = register(&s, &dev(), "dev", Some(BRANCH), Some("sid-1"));
    s.leave(&dev(), &first, T0 + 60).unwrap();
    let second = register(&s, &dev(), "dev", Some(BRANCH), Some("sid-2"));
    s.host_is_up("host-a", T0 + 100);
    let sent = s
        .send(
            &bot(),
            steward_notice(&steward, "checks-red", HEAD),
            T0 + 100,
        )
        .unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Session));
    let receivers: Vec<&str> = sent.receivers.iter().map(|r| r.handle.as_str()).collect();
    assert_eq!(receivers, [second.as_str()]);
    assert_eq!(pending_wakes(&s, &first), 0);
}

#[test]
fn a_session_silent_for_a_day_holds_the_claim_a_day_more() {
    let s = store();
    let steward = register(&s, &bot(), "steward", None, None);
    let author = register(&s, &dev(), "dev", Some(BRANCH), Some("sid-login"));
    let now = T0 + GONE_AFTER_SECS + 3600;
    s.host_is_up("host-a", now);
    let sent = s
        .send(&bot(), steward_notice(&steward, "checks-red", HEAD), now)
        .unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Dormant));
    assert_eq!(sent.receivers[0].handle, author);
}

#[test]
fn a_session_that_left_with_a_message_waiting_is_not_resumed_for_it() {
    // A wake asked for while it was there does not bring a session that left on purpose back.
    let s = store();
    let author = register(&s, &dev(), "dev", Some(BRANCH), Some("sid-login"));
    let other = register(
        &s,
        &agent("host-a", "codex"),
        "audio",
        None,
        Some("sid-audio"),
    );
    s.host_is_up("host-a", T0 + 700);
    let ask = Outgoing {
        handle: other.clone(),
        kind: "ask".into(),
        to: Some(author.clone()),
        what: Some("which schema?".into()),
        why: Some("w".into()),
        expect: Some("e".into()),
        by: Some("2h".into()),
        ..Outgoing::default()
    };
    let sent = s.send(&agent("host-a", "codex"), ask, T0 + 700).unwrap();
    assert_eq!(sent.wake, Some(WakeOutcome::Requested));
    s.leave(&dev(), &author, T0 + 800).unwrap();
    assert!(s.claim_wakes(&host(), T0 + 810).unwrap().is_empty());
}

fn pull_event(open: bool) -> crate::forge::ForgeEvent {
    crate::forge::ForgeEvent::Pull(crate::forge::PullState {
        repo: "acme/demo".into(),
        number: None,
        conflicting: false,
        branch: BRANCH.into(),
        open,
    })
}

fn run_event(passed: bool) -> crate::forge::ForgeEvent {
    crate::forge::ForgeEvent::Run(crate::forge::Run {
        repo: "acme/demo".into(),
        branch: BRANCH.into(),
        default_branch: "main".into(),
        outcome: if passed {
            crate::forge::RunOutcome::Passed
        } else {
            crate::forge::RunOutcome::Failed
        },
        workflow: "ci".into(),
        title: None,
        url: "https://forge.example/run/1".into(),
    })
}

/// A branch whose session left, with the host of its machine up; the route of a notice.
fn route_after(events: &[crate::forge::ForgeEvent]) -> Option<BranchRoute> {
    let s = store();
    let steward = register(&s, &bot(), "steward", None, None);
    let author = register(&s, &dev(), "dev", Some(BRANCH), Some("sid-login"));
    let left = T0 + 60;
    s.leave(&dev(), &author, left).unwrap();
    s.host_is_up("host-a", left + 100);
    for (i, e) in events.iter().enumerate() {
        s.forge_event(&format!("d{i}"), Some(e), left + 10).unwrap();
    }
    s.send(
        &bot(),
        steward_notice(&steward, "checks-red", HEAD),
        left + 100,
    )
    .unwrap()
    .route
}

#[test]
fn the_claim_ends_when_its_pull_request_is_merged_or_closed() {
    use crate::forge::{ForgeEvent, Merged};
    let merged = ForgeEvent::Merged(Merged {
        repo: "acme/demo".into(),
        number: Some(7),
        branch: Some(BRANCH.into()),
        head: None,
        base: None,
        default_branch: None,
    });
    assert_eq!(route_after(&[pull_event(true)]), Some(BranchRoute::Dormant));
    assert_eq!(
        route_after(&[pull_event(true), merged]),
        Some(BranchRoute::Queued)
    );
    assert_eq!(
        route_after(&[pull_event(true), pull_event(false)]),
        Some(BranchRoute::Queued)
    );
}

#[test]
fn a_green_pull_request_has_no_claim_and_a_red_one_keeps_it() {
    let red = [pull_event(true), run_event(false)];
    assert_eq!(route_after(&red), Some(BranchRoute::Dormant));
    let green = [pull_event(true), run_event(false), run_event(true)];
    assert_eq!(route_after(&green), Some(BranchRoute::Queued));
}

#[test]
fn a_dormant_claim_comes_before_a_live_session_of_another_branch_on_the_same_issue() {
    let s = store();
    let steward = register(&s, &bot(), "steward", None, None);
    let author = register(&s, &dev(), "dev", Some("fix/login-229"), Some("sid-login"));
    let other = {
        let new = NewSession {
            roles: vec!["dev".into()],
            project: "demo".into(),
            branch: Some("feat/other-229".into()),
            issue: Some("#229".into()),
            ..NewSession::default()
        };
        s.register(&agent("host-b", "codex"), new, T0)
            .unwrap()
            .handle
    };
    let left = T0 + 60;
    s.leave(&dev(), &author, left).unwrap();
    s.host_is_up("host-a", left + 100);
    let mut notice = steward_notice(&steward, "checks-red", HEAD);
    notice.to = Some("branch:demo/fix/login-229".into());
    let sent = s.send(&bot(), notice, left + 100).unwrap();
    assert_eq!(sent.route, Some(BranchRoute::Dormant));
    let receivers: Vec<&str> = sent.receivers.iter().map(|r| r.handle.as_str()).collect();
    assert_eq!(receivers, [author.as_str()]);
    assert!(!receivers.contains(&other.as_str()));
}
