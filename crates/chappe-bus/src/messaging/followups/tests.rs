use super::*;
use crate::forge::Refresh;

const OLD: &str = "1111111111111111111111111111111111111111";
const NEW: &str = "2222222222222222222222222222222222222222";

fn notice(id: i64, head: &str) -> OpenNotice {
    OpenNotice {
        id,
        head: head.into(),
    }
}

fn line(event: PullEvent, notices: &[OpenNotice]) -> Option<(i64, String)> {
    decide(&event, notices).map(|f| (f.notice, f.text))
}

#[test]
fn a_take_and_a_return_are_told_under_the_latest_notice_only() {
    let both = [notice(3, OLD), notice(5, NEW)];
    let taken = |n| PullEvent::Taken {
        notice: n,
        by: "Ann (dev-1)".into(),
    };
    assert_eq!(
        line(taken(5), &both),
        Some((5, "Ann (dev-1) takes it".into()))
    );
    assert_eq!(line(taken(3), &both), None, "an older notice is left alone");
    assert_eq!(line(taken(5), &[]), None, "its thread is not open");
    let returned = |n, why| PullEvent::Returned { notice: n, why };
    assert_eq!(
        line(returned(5, FallbackReason::NobodyTook), &both),
        Some((5, "nobody took it; given to the owner".into()))
    );
    assert_eq!(
        line(returned(5, FallbackReason::TakerSilent), &both),
        Some((
            5,
            "the session that took it went silent; given to the owner".into()
        ))
    );
    assert_eq!(line(returned(3, FallbackReason::NobodyTook), &both), None);
}

#[test]
fn a_push_names_the_new_head_unless_the_notice_is_about_it() {
    let push = |head: &str| PullEvent::Pushed {
        head: head.into(),
        by: "ann".into(),
    };
    let notices = [notice(3, OLD)];
    assert_eq!(
        line(push(&NEW.to_uppercase()), &notices),
        Some((3, "new head 2222222 by ann".into()))
    );
    assert_eq!(line(push(OLD), &notices), None, "the head it was about");
    assert_eq!(line(push(NEW), &[]), None);
    // Under the latest of several.
    let two = [
        notice(3, OLD),
        notice(4, "3333333333333333333333333333333333333333"),
    ];
    assert_eq!(line(push(NEW), &two).map(|l| l.0), Some(4));
}

#[test]
fn a_merge_and_a_close_are_told_under_the_latest_notice() {
    let notices = [notice(3, OLD), notice(4, NEW)];
    assert_eq!(
        line(PullEvent::Merged, &notices),
        Some((4, "merged".into()))
    );
    assert_eq!(
        line(PullEvent::Closed, &notices),
        Some((4, "closed".into()))
    );
    assert_eq!(line(PullEvent::Merged, &[]), None);
    assert_eq!(line(PullEvent::Closed, &[]), None);
}

// The whole path, through the store and the webhooks.

use crate::forge::GiteaFeed;
use crate::message::{CHAPPE, OWNER};
use crate::registry::NewSession;
use serde_json::json;

const T0: i64 = 1_800_000_000;
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const HEAD2: &str = "fedcba9876543210fedcba9876543210fedcba98";

fn agent(machine: &str, tool: &str) -> Agent {
    Agent {
        machine: machine.into(),
        tool: tool.into(),
    }
}

fn bot() -> Agent {
    agent("ci", "lineworker")
}

fn store() -> Store {
    let mut s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["all".into(), "app".into()]).unwrap();
    s.set_steward_tools(&["lineworker".into()], T0).unwrap();
    s
}

fn on(s: &Store, a: &Agent, role: &str, branch: Option<&str>, name: Option<&str>) -> String {
    let new = NewSession {
        roles: vec![role.into()],
        project: "app".into(),
        branch: branch.map(str::to_string),
        name: name.map(str::to_string),
        ..NewSession::default()
    };
    s.register(a, new, T0).unwrap().handle
}

/// The steward's notice about acme/app#7 at `head`, offered to the developers; its id.
fn steward_notice(s: &Store, steward: &str, head: &str, at: i64) -> i64 {
    let o = Outgoing {
        handle: steward.into(),
        kind: "notice".into(),
        to: Some("branch:app/feat/nobody".into()),
        what: Some("the required check `tests` failed".into()),
        why: Some("nobody else follows the pull request".into()),
        link: Some("https://forge.example/acme/app/pull/7".into()),
        pull: Some("acme/app#7".into()),
        head: Some(head.into()),
        reason: Some("checks-red".into()),
        ..Outgoing::default()
    };
    s.send(&bot(), o, at).unwrap().id.unwrap()
}

fn take(handle: &str) -> TakeRequest {
    TakeRequest {
        handle: handle.into(),
        pull: "acme/app#7".into(),
        ..TakeRequest::default()
    }
}

/// What the service wrote under the notice, oldest first.
fn written(s: &Store, root: i64) -> Vec<String> {
    s.thread(root)
        .unwrap()
        .unwrap()
        .replies
        .into_iter()
        .filter(|m| m.sender == CHAPPE)
        .map(|m| m.text)
        .collect()
}

fn hook(s: &Store, delivery: &str, action: &str, merged: bool, head: &str) -> Refresh {
    let payload = json!({
        "action": action,
        "repository": {"full_name": "acme/app"},
        "sender": {"login": "ann"},
        "pull_request": {
            "number": 7, "merged": merged, "state": "open",
            "head": {"ref": "feat/x", "sha": head},
        },
    });
    s.gitea_event("pull_request", delivery, &payload, T0 + 100)
        .unwrap()
}

#[test]
fn taking_an_offer_is_told_once_under_the_notice_and_wakes_and_queues_nobody() {
    let s = store();
    let steward = on(&s, &bot(), "steward", None, None);
    let dev = on(&s, &agent("host-a", "claude"), "dev", None, Some("Ann"));
    let id = steward_notice(&s, &steward, HEAD, T0);
    let taken = s
        .take_pull(&agent("host-a", "claude"), &take(&dev), T0 + 5)
        .unwrap();
    assert_eq!(taken.swept, ["msg:app/general"]);
    assert_eq!(written(&s, id), [format!("Ann ({dev}) takes it")]);
    // Again: the same take adds nothing.
    s.take_pull(&agent("host-a", "claude"), &take(&dev), T0 + 6)
        .unwrap();
    assert_eq!(written(&s, id).len(), 1);
    // Stored only: not queued for anyone; the thread has the same sessions as before.
    let reply = s.thread(id).unwrap().unwrap().replies[0].id;
    assert!(s.messages().delivery_handles(reply).unwrap().is_empty());
    let thread = s.thread(id).unwrap().unwrap();
    assert!(
        !thread
            .participants()
            .iter()
            .any(|h| h == CHAPPE || h == OWNER)
    );
}

#[test]
fn an_offer_that_goes_to_the_owner_is_told_under_the_notice() {
    let s = store();
    let steward = on(&s, &bot(), "steward", None, None);
    on(&s, &agent("host-a", "claude"), "dev", None, None);
    let id = steward_notice(&s, &steward, HEAD, T0);
    let later = T0 + DEADLINE_SECS;
    s.sweep_offers(later).unwrap();
    assert_eq!(written(&s, id), ["nobody took it; given to the owner"]);
    s.sweep_offers(later + 60).unwrap();
    assert_eq!(written(&s, id).len(), 1);
}

#[test]
fn a_push_a_merge_and_a_close_of_the_pull_request_are_told_once_each() {
    let s = store();
    let steward = on(&s, &bot(), "steward", None, None);
    let id = steward_notice(&s, &steward, HEAD, T0);
    // A push of the head the notice is about says nothing new.
    assert!(hook(&s, "d1", "synchronized", false, HEAD).is_empty());
    let refresh = hook(&s, "d2", "synchronized", false, HEAD2);
    assert_eq!(refresh, ["msg:app/general"]);
    // The same head again, by another delivery.
    hook(&s, "d3", "synchronized", false, HEAD2);
    hook(&s, "d4", "closed", true, HEAD2);
    hook(&s, "d5", "closed", true, HEAD2);
    assert_eq!(
        written(&s, id),
        ["new head fedcba9 by ann", "merged"],
        "one line per event and head"
    );
    let other = steward_notice(&s, &steward, "a".repeat(40).as_str(), T0 + 200);
    hook(&s, "d6", "closed", false, HEAD2);
    assert_eq!(written(&s, other), ["closed"]);
    assert_eq!(written(&s, id).len(), 2, "an older notice is left alone");
}

#[test]
fn a_push_is_told_by_the_session_of_the_branch_when_there_is_one() {
    let s = store();
    let steward = on(&s, &bot(), "steward", None, None);
    let dev = on(
        &s,
        &agent("host-a", "claude"),
        "dev",
        Some("feat/x"),
        Some("Ann"),
    );
    let id = steward_notice(&s, &steward, HEAD, T0);
    hook(&s, "d1", "synchronized", false, HEAD2);
    assert_eq!(
        written(&s, id),
        [format!("new head fedcba9 by Ann ({dev})")]
    );
}

#[test]
fn a_closed_thread_gets_no_follow_up() {
    let s = store();
    let steward = on(&s, &bot(), "steward", None, None);
    let id = steward_notice(&s, &steward, HEAD, T0);
    s.set_thread_state(id, ThreadState::Closed, T0 + 1).unwrap();
    hook(&s, "d1", "closed", true, HEAD);
    assert!(written(&s, id).is_empty());
}
