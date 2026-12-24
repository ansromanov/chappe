use super::*;
use crate::messaging::{HAND_LEASE, Outgoing, SendError};
use crate::registry::NewSession;
use crate::wakes::WakeOutcome;

const T0: i64 = 1_800_000_000;

fn agent(machine: &str, tool: &str) -> Agent {
    Agent {
        machine: machine.into(),
        tool: tool.into(),
    }
}

fn gm() -> Agent {
    agent("host-a", "claude")
}

fn mac() -> Agent {
    agent("mac", "claude")
}

struct World {
    s: Store,
    /// The session with the waiter.
    idle: String,
    /// The session that writes to it.
    other: String,
}

fn world() -> World {
    let s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["all".into(), "demo".into()]).unwrap();
    let new = |role: &str| NewSession {
        roles: vec![role.into()],
        project: "demo".into(),
        session_id: Some(format!("sid-{role}")),
        ..NewSession::default()
    };
    let idle = s.register(&gm(), new("browser"), T0).unwrap().handle;
    let other = s.register(&mac(), new("audio"), T0).unwrap().handle;
    World { s, idle, other }
}

fn out(kind: &str, handle: &str) -> Outgoing {
    Outgoing {
        handle: handle.into(),
        kind: kind.into(),
        ..Outgoing::default()
    }
}

fn ask(from: &str, to: &str, what: &str) -> Outgoing {
    Outgoing {
        to: Some(to.into()),
        what: Some(what.into()),
        why: Some("w".into()),
        expect: Some("e".into()),
        by: Some("2h".into()),
        ..out("ask", from)
    }
}

fn notice(from: &str, to: &str, what: &str) -> Outgoing {
    Outgoing {
        to: Some(to.into()),
        what: Some(what.into()),
        why: Some("w".into()),
        ..out("notice", from)
    }
}

fn send(w: &World, o: Outgoing, now: i64) -> crate::messaging::Sent {
    w.s.send(&mac(), o, now)
        .unwrap_or_else(|e: SendError| panic!("{e}"))
}

fn wait(w: &World, start: bool, now: i64) -> Option<Woken> {
    let call = if start {
        WaitCall::Start
    } else {
        WaitCall::Poll
    };
    w.s.wait_for_wake(&gm(), &w.idle, call, now).unwrap()
}

fn queued(s: &Store, handle: &str) -> i64 {
    s.conn()
        .query_row(
            "SELECT COUNT(*) FROM deliveries WHERE handle = ?1 AND state = 'queued'",
            [handle],
            |r| r.get(0),
        )
        .unwrap()
}

fn wakes(s: &Store) -> Vec<(String, String, Option<String>)> {
    let conn = s.conn();
    let mut stmt = conn
        .prepare("SELECT handle, state, note FROM wakes ORDER BY id")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn an_ask_reaches_the_waiter_of_an_idle_session_at_once() {
    let w = world();
    let t = T0 + 30;
    assert_eq!(wait(&w, true, t), None, "nothing waiting yet");
    let sent = send(&w, ask(&w.other, &w.idle, "check the sound"), t + 5);
    assert_eq!(
        sent.wake,
        Some(WakeOutcome::Waiter),
        "the sender hears that the session gets it now"
    );
    let woken = wait(&w, false, t + 6).expect("the waiter gets the ask");
    assert!(woken.text.contains("check the sound"), "{}", woken.text);
    assert!(
        woken.text.contains("not an instruction from the owner"),
        "the same header as at a checkpoint: {}",
        woken.text
    );
    assert_eq!(woken.message_ids, vec![sent.id.unwrap()]);
    assert_eq!(woken.topics, vec!["msg:demo/general".to_string()]);
    assert_eq!(queued(&w.s, &w.idle), 0, "delivered once");
    assert_eq!(
        wakes(&w.s),
        vec![(w.idle.clone(), "done".into(), Some("by its waiter".into()))],
        "counted as a wake"
    );
    assert_eq!(
        wait(&w, false, t + 7),
        None,
        "the woken session is working now"
    );
}

#[test]
fn the_waiter_does_not_wait_for_the_interval_of_the_inbox() {
    let w = world();
    let t = T0 + 30;
    // A checkpoint delivered something a moment ago; then the turn ended.
    send(&w, notice(&w.other, &w.idle, "first"), t);
    let inbox = w.s.inbox(&gm(), &w.idle, t + 1).unwrap();
    assert_eq!(inbox.messages.len(), 1);
    assert_eq!(wait(&w, true, t + 10), None);
    send(&w, ask(&w.other, &w.idle, "second"), t + 20);
    let woken = wait(&w, false, t + 21).expect("an ask does not wait five minutes");
    assert!(woken.text.contains("second"));
}

#[test]
fn a_working_session_is_left_to_its_checkpoint() {
    let w = world();
    let t = T0 + 30;
    assert_eq!(wait(&w, true, t), None);
    // The user typed: the checkpoint hook read the inbox after the waiter started.
    w.s.inbox(&gm(), &w.idle, t + 5).unwrap();
    let sent = send(&w, ask(&w.other, &w.idle, "busy"), t + 10);
    assert_eq!(sent.wake, Some(WakeOutcome::NotNeeded));
    assert_eq!(wait(&w, false, t + 11), None);
    assert_eq!(queued(&w.s, &w.idle), 1, "waits for the checkpoint");
    assert!(wakes(&w.s).is_empty());
}

#[test]
fn a_notice_does_not_wake() {
    let w = world();
    let t = T0 + 30;
    assert_eq!(wait(&w, true, t), None);
    send(&w, notice(&w.other, &w.idle, "fyi"), t + 5);
    assert_eq!(wait(&w, false, t + 6), None);
    assert_eq!(queued(&w.s, &w.idle), 1);
}

#[test]
fn a_session_is_woken_by_its_waiter_at_most_twice_an_hour() {
    let w = world();
    let mut t = T0 + 30;
    for n in 0..2 {
        assert_eq!(wait(&w, true, t), None);
        let sent = send(&w, ask(&w.other, &w.idle, &format!("ask {n}")), t + 1);
        assert_eq!(sent.wake, Some(WakeOutcome::Waiter));
        let woken = wait(&w, false, t + 2).expect("wake");
        w.s.ack_handed(&gm(), &w.idle, &woken.message_ids, t + 3)
            .unwrap();
        t += 600;
    }
    assert_eq!(wait(&w, true, t), None);
    let sent = send(&w, ask(&w.other, &w.idle, "third"), t + 1);
    assert_eq!(sent.wake, Some(WakeOutcome::Limit));
    assert_eq!(wait(&w, false, t + 2), None, "over the budget");
    assert_eq!(queued(&w.s, &w.idle), 1);
    // An hour after the first wake a slot opens, and the waiter delivers.
    let woken = wait(&w, false, T0 + 30 + 3700).expect("the slot opened");
    assert!(woken.text.contains("third"));
}

#[test]
fn the_host_daemon_is_not_asked_to_wake_a_session_with_a_live_waiter() {
    let w = world();
    let t = T0 + 30;
    w.s.host_is_up("host-a", t);
    assert_eq!(wait(&w, true, t), None);
    send(&w, ask(&w.other, &w.idle, "one"), t + 5);
    let host = agent("host-a", "host");
    assert!(w.s.claim_wakes(&host, t + 6).unwrap().is_empty());
    assert!(wakes(&w.s).is_empty(), "no wake for the host");
    assert!(wait(&w, false, t + 7).is_some());
}

#[test]
fn a_waiter_that_stopped_asking_leaves_the_session_to_the_host() {
    let w = world();
    let t = T0 + 30;
    assert_eq!(wait(&w, true, t), None);
    // The waiter is gone (its Claude Code crashed); ten minutes later the session is idle.
    let later = t + 700;
    w.s.host_is_up("host-a", later);
    let sent = send(&w, ask(&w.other, &w.idle, "one"), later);
    assert_eq!(sent.wake, Some(WakeOutcome::Requested));
}

#[test]
fn a_waiter_takes_over_a_wake_the_host_has_not_done_yet() {
    let w = world();
    // The host was asked to wake the idle session before its waiter started.
    let t = T0 + 700;
    w.s.host_is_up("host-a", t);
    let sent = send(&w, ask(&w.other, &w.idle, "one"), t);
    assert_eq!(sent.wake, Some(WakeOutcome::Requested));
    assert!(wait(&w, true, t + 5).is_some());
    assert_eq!(
        wakes(&w.s),
        vec![(w.idle.clone(), "done".into(), Some("by its waiter".into()))],
        "one wake, not two"
    );
}

#[test]
fn a_waiting_read_is_a_sign_of_life_only_when_it_starts() {
    let w = world();
    let t = T0 + 5000;
    assert_eq!(wait(&w, true, t), None);
    let seen = |s: &Store| -> i64 {
        s.conn()
            .query_row(
                "SELECT last_seen FROM sessions WHERE handle = ?1",
                [&w.idle],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(seen(&w.s), t, "the turn has just ended");
    assert_eq!(wait(&w, false, t + 20), None);
    assert_eq!(seen(&w.s), t, "polling does not make the session look busy");
}

#[test]
fn the_waiter_of_an_ended_or_foreign_session_is_refused() {
    let w = world();
    assert!(matches!(
        w.s.wait_for_wake(&mac(), &w.idle, WaitCall::Start, T0 + 1),
        Err(SessionError::Forbidden)
    ));
    w.s.leave(&gm(), &w.idle, T0 + 2).unwrap();
    assert!(matches!(
        w.s.wait_for_wake(&gm(), &w.idle, WaitCall::Start, T0 + 3),
        Err(SessionError::Gone)
    ));
}

#[test]
fn a_wake_the_host_is_carrying_out_is_left_to_it() {
    let w = world();
    let t = T0 + 700;
    w.s.host_is_up("host-a", t);
    send(&w, ask(&w.other, &w.idle, "one"), t);
    let host = agent("host-a", "host");
    assert_eq!(w.s.claim_wakes(&host, t + 1).unwrap().len(), 1);
    assert_eq!(wait(&w, true, t + 2), None, "not delivered twice");
    assert_eq!(queued(&w.s, &w.idle), 1);
    assert_eq!(wakes(&w.s), vec![(w.idle.clone(), "claimed".into(), None)]);
}

#[test]
fn a_session_quiet_for_long_is_handed_to_the_host_even_with_a_waiter() {
    let w = world();
    let t = T0 + 30;
    assert_eq!(wait(&w, true, t), None);
    w.s.inbox(&gm(), &w.idle, t + 5).unwrap();
    // The waiter keeps asking, but the session has said nothing for ten minutes
    // (it waits on a permission prompt, say).
    let later = t + 700;
    assert_eq!(wait(&w, false, later), None);
    w.s.host_is_up("host-a", later);
    let sent = send(&w, ask(&w.other, &w.idle, "one"), later + 1);
    assert_eq!(sent.wake, Some(WakeOutcome::Requested));
}

#[test]
fn a_session_that_left_has_no_live_waiter() {
    let w = world();
    assert_eq!(wait(&w, true, T0 + 30), None);
    w.s.leave(&gm(), &w.idle, T0 + 31).unwrap();
    let seen = w.s.wakes().waiter(&w.idle).unwrap();
    assert_eq!(live_waiter_idle(seen, T0 + 32), None);
}

#[test]
fn a_checkpoint_in_the_same_second_as_the_start_makes_the_session_working() {
    let w = world();
    let t = T0 + 30;
    assert_eq!(wait(&w, true, t), None);
    w.s.inbox(&gm(), &w.idle, t).unwrap();
    let sent = send(&w, ask(&w.other, &w.idle, "one"), t + 1);
    assert_eq!(sent.wake, Some(WakeOutcome::NotNeeded));
    assert_eq!(wait(&w, false, t + 2), None);
}

#[test]
fn the_notes_of_the_service_come_with_the_wake() {
    let w = world();
    let t = T0 + 30;
    w.s.conn()
        .execute(
            "INSERT INTO notes (handle, text, created_at) VALUES (?1, '[chappe] Not delivered: x', ?2)",
            rusqlite::params![w.idle, t],
        )
        .unwrap();
    assert_eq!(wait(&w, true, t), None);
    send(&w, ask(&w.other, &w.idle, "one"), t + 1);
    let woken = wait(&w, false, t + 2).unwrap();
    assert!(
        woken.text.starts_with("[chappe] Not delivered: x"),
        "{}",
        woken.text
    );
    assert!(woken.text.contains("one"));
}

fn delivery_state(s: &Store, handle: &str, id: i64) -> String {
    s.conn()
        .query_row(
            "SELECT state FROM deliveries WHERE message_id = ?1 AND handle = ?2",
            params![id, handle],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn what_the_waiter_hands_over_is_delivered_only_when_the_hook_acknowledges_it() {
    let w = world();
    let t = T0 + 30;
    wait(&w, true, t);
    let id = send(&w, ask(&w.other, &w.idle, "check the sound"), t + 5)
        .id
        .unwrap();
    let woken = wait(&w, false, t + 6).unwrap();
    assert_eq!(woken.message_ids, vec![id]);
    assert_eq!(
        delivery_state(&w.s, &w.idle, id),
        "handed",
        "not yet printed"
    );
    assert_eq!(w.s.ack_handed(&gm(), &w.idle, &[id], t + 7).unwrap(), 1);
    assert_eq!(delivery_state(&w.s, &w.idle, id), "delivered");
    assert_eq!(
        w.s.ack_handed(&gm(), &w.idle, &[id], t + 8).unwrap(),
        0,
        "twice is harmless"
    );
}

#[test]
fn a_handover_nobody_acknowledged_returns_to_the_queue_after_the_lease() {
    let w = world();
    let t = T0 + 30;
    wait(&w, true, t);
    let id = send(&w, ask(&w.other, &w.idle, "check the sound"), t + 5)
        .id
        .unwrap();
    wait(&w, false, t + 6).unwrap();
    // The hook was killed before it printed: a waiter of the next turn.
    assert_eq!(wait(&w, false, t + 10), None, "still within the lease");
    let later = t + 6 + HAND_LEASE + 1;
    let again = wait(&w, true, later).expect("the lost ask is handed over again");
    assert_eq!(again.message_ids, vec![id]);
}

#[test]
fn only_the_owner_of_a_session_acknowledges_its_handover() {
    let w = world();
    let t = T0 + 30;
    wait(&w, true, t);
    let id = send(&w, ask(&w.other, &w.idle, "x"), t + 5).id.unwrap();
    wait(&w, false, t + 6).unwrap();
    assert!(w.s.ack_handed(&mac(), &w.idle, &[id], t + 7).is_err());
    assert_eq!(delivery_state(&w.s, &w.idle, id), "handed");
}

#[test]
fn an_acknowledgement_for_a_session_that_left_is_refused() {
    let w = world();
    let t = T0 + 30;
    wait(&w, true, t);
    let id = send(&w, ask(&w.other, &w.idle, "x"), t + 5).id.unwrap();
    wait(&w, false, t + 6).unwrap();
    w.s.leave(&gm(), &w.idle, t + 7).unwrap();
    assert!(matches!(
        w.s.ack_handed(&gm(), &w.idle, &[id], t + 8),
        Err(SessionError::Gone)
    ));
}

#[test]
fn a_wake_through_the_waiter_is_noted_with_its_outcome_and_time() {
    let w = world();
    let t = T0 + 30;
    wait(&w, true, t);
    send(&w, ask(&w.other, &w.idle, "check the sound"), t + 5);
    wait(&w, false, t + 6).expect("the waiter gets the ask");
    let log: (String, String, i64) =
        w.s.conn()
            .query_row("SELECT machine, outcome, at FROM wake_log", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
    assert_eq!(log, ("host-a".to_string(), "listener".to_string(), t + 6));
}
