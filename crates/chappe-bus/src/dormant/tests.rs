use super::*;

const T0: i64 = 1_800_000_000;
const DAY: i64 = 24 * 60 * 60;

fn session(handle: &str, registered_at: i64) -> Session {
    Session {
        handle: handle.into(),
        machine: "host-a".into(),
        tool: "claude".into(),
        roles: vec!["dev".into()],
        project: "demo".into(),
        issue: None,
        branch: Some("feat/login".into()),
        worktree: Some("/work/login".into()),
        session_id: Some(format!("sid-{handle}")),
        transcript: Some("/t/login.jsonl".into()),
        name: None,
        registered_at,
        last_seen: registered_at,
        left_at: None,
        process_gone_at: None,
        steward: false,
        activity: None,
        ephemeral: false,
        alive_at: None,
    }
}

fn left(handle: &str, registered_at: i64, left_at: i64) -> Session {
    Session {
        left_at: Some(left_at),
        last_seen: left_at,
        ..session(handle, registered_at)
    }
}

fn claim_handle(history: Vec<Session>, now: i64) -> Option<String> {
    claim_of(history, now).map(|s| s.handle)
}

#[test]
fn a_session_that_left_keeps_the_claim_for_a_day() {
    let history = vec![left("a-1", T0, T0 + 60)];
    assert_eq!(
        claim_handle(history.clone(), T0 + 61).as_deref(),
        Some("a-1")
    );
    assert_eq!(
        claim_handle(history.clone(), T0 + 60 + DAY - 1).as_deref(),
        Some("a-1")
    );
    assert_eq!(claim_handle(history, T0 + 60 + DAY), None, "expired");
}

#[test]
fn a_session_silent_for_a_day_ended_then_and_keeps_the_claim_a_day_more() {
    let silent = session("a-1", T0);
    let ended_at = T0 + GONE_AFTER_SECS;
    assert_eq!(ended_at_of(&silent), ended_at);
    assert_eq!(claim_handle(vec![silent.clone()], T0 + 100), None, "alive");
    assert_eq!(
        claim_handle(vec![silent.clone()], ended_at + DAY - 1).as_deref(),
        Some("a-1")
    );
    assert_eq!(claim_handle(vec![silent], ended_at + DAY), None);
}

#[test]
fn a_session_that_registers_on_the_branch_again_clears_the_claim() {
    let mut history = vec![left("a-1", T0, T0 + 60), session("a-2", T0 + 120)];
    assert_eq!(claim_handle(history.clone(), T0 + 200), None, "it is live");
    // And when the newer one leaves too, the claim is the newer one's.
    history[1] = left("a-2", T0 + 120, T0 + 300);
    assert_eq!(claim_handle(history, T0 + 400).as_deref(), Some("a-2"));
}

#[test]
fn a_newer_session_that_cannot_be_resumed_clears_the_older_claim() {
    let blank = Session {
        session_id: None,
        ..left("a-2", T0 + 120, T0 + 300)
    };
    assert_eq!(
        claim_handle(vec![left("a-1", T0, T0 + 60), blank], T0 + 400),
        None
    );
}

#[test]
fn a_claim_needs_the_session_id_and_the_worktree_to_resume_in() {
    for broken in [
        Session {
            session_id: None,
            ..left("a-1", T0, T0 + 60)
        },
        Session {
            worktree: None,
            ..left("a-1", T0, T0 + 60)
        },
    ] {
        assert_eq!(claim_handle(vec![broken], T0 + 100), None);
    }
}

#[test]
fn a_steward_holds_no_claim_and_nobody_on_the_branch_means_none() {
    let bot = Session {
        steward: true,
        ..left("bot-1", T0, T0 + 60)
    };
    assert_eq!(claim_handle(vec![bot], T0 + 100), None);
    assert_eq!(claim_handle(vec![], T0), None);
}

#[test]
fn a_session_that_may_come_back_is_not_a_claim() {
    // A process just found gone: not ended for ten minutes. After them it is, and its branch
    // is claimed as that of a session that left.
    let quiet = Session {
        process_gone_at: Some(T0 + 10),
        ..session("a-1", T0)
    };
    assert_eq!(
        claim_handle(
            vec![quiet.clone()],
            T0 + crate::registry::PROCESS_GONE_AFTER_SECS - 1
        ),
        None
    );
    assert_eq!(
        claim_handle(vec![quiet], T0 + 3 * 3600).as_deref(),
        Some("a-1")
    );
}

#[test]
fn only_a_claim_inside_its_window_is_resumable() {
    let s = left("a-1", T0, T0 + 60);
    assert!(resumable(&s, T0 + 100));
    assert!(!resumable(&s, T0 + 60 + DAY));
    assert!(!resumable(&session("a-1", T0), T0 + 100), "a live session");
}

#[test]
fn only_a_message_that_came_after_it_ended_resumes_the_session() {
    let s = left("a-1", T0, T0 + 60);
    assert!(claim_waits(&s, [T0 + 60], T0 + 100));
    assert!(claim_waits(&s, [T0 + 10, T0 + 90], T0 + 100));
    assert!(
        !claim_waits(&s, [T0 + 10], T0 + 100),
        "waiting when it left"
    );
    assert!(!claim_waits(&s, [], T0 + 100));
    assert!(!claim_waits(&s, [T0 + 90], T0 + 60 + DAY), "claim expired");
}

#[test]
fn only_an_open_pull_request_that_is_not_green_keeps_the_claim() {
    let pull = |open, green| Some(BranchPull { open, green });
    assert!(keeps_claim(pull(true, false)), "open and not green");
    assert!(!keeps_claim(pull(true, true)), "green: nothing to fix");
    assert!(!keeps_claim(pull(false, false)), "merged or closed");
    assert!(!keeps_claim(pull(false, true)));
    assert!(
        keeps_claim(None),
        "no pull request is known: the claim stays as it was"
    );
}
