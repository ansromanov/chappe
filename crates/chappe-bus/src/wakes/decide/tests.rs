use super::*;
const DEFAULT_WAKES_PER_HOUR: i64 = 2;

const T0: i64 = 1_800_000_000;

fn queued(id: i64, kind: Kind, sender: &str, at: i64) -> QueuedMessage {
    QueuedMessage {
        id,
        kind,
        sender: sender.into(),
        sender_name: None,
        agent: None,
        project: "p".into(),
        topic: "general".into(),
        text: format!("text {id}"),
        created_at: at,
        reply_by: None,
        answers_waiting_ask: false,
        open_offer: false,
        wakes: false,
        kept: false,
    }
}

fn facts() -> WakeFacts {
    WakeFacts {
        waiter: None,
        active: false,
        host_last_poll: Some(T0),
        open_wake: false,
        wakes_lately: 0,
        max_wakes: DEFAULT_WAKES_PER_HOUR,
        answer_waiting: false,
        claim_woken: false,
        blocked: false,
        unreachable: false,
    }
}

#[test]
fn a_waiter_is_live_for_a_while_after_it_asked() {
    let seen = |waiter_seen, idle_since, last_seen| {
        Some(WaiterSeen {
            waiter_seen,
            idle_since,
            last_seen,
        })
    };
    assert_eq!(live_waiter_idle(None, T0), None, "left or unknown");
    assert_eq!(
        live_waiter_idle(seen(None, None, T0), T0),
        None,
        "never asked"
    );
    let alive = T0 + WAITER_ALIVE - 1;
    assert_eq!(
        live_waiter_idle(seen(Some(T0), Some(T0), T0), alive),
        Some(true)
    );
    assert_eq!(
        live_waiter_idle(seen(Some(T0), Some(T0), T0), T0 + WAITER_ALIVE),
        None,
        "it stopped asking"
    );
    assert_eq!(
        live_waiter_idle(seen(Some(T0), Some(T0), T0 + 1), alive),
        Some(false),
        "a checkpoint after the turn ended"
    );
    assert_eq!(
        live_waiter_idle(seen(Some(T0), None, T0), alive),
        Some(false),
        "handed over"
    );
}

#[test]
fn only_a_recent_ask_or_answer_is_wake_worthy() {
    let now = T0 + 100;
    let ask = queued(1, Kind::Ask, "a", T0);
    assert!(is_wake_worthy(&ask, now));
    let late = QueuedMessage {
        reply_by: Some(now),
        ..ask.clone()
    };
    assert!(!is_wake_worthy(&late, now), "the sender stopped waiting");
    let waits = QueuedMessage {
        reply_by: Some(now + 1),
        ..ask.clone()
    };
    assert!(is_wake_worthy(&waits, now));
    let old = queued(2, Kind::Ask, "a", now - WORTHY_WITHIN);
    assert!(!is_wake_worthy(&old, now), "older than a day");
    let answer = queued(3, Kind::Answer, "a", T0);
    assert!(
        is_wake_worthy(&answer, now),
        "an answer wakes without --wait"
    );
    let awaited = QueuedMessage {
        answers_waiting_ask: true,
        ..answer
    };
    assert!(is_wake_worthy(&awaited, now));
    let old_answer = queued(5, Kind::Answer, "a", now - WORTHY_WITHIN);
    assert!(!is_wake_worthy(&old_answer, now), "older than a day");
    assert!(!is_wake_worthy(&queued(4, Kind::Announce, "a", T0), now));
    assert!(wake_worthy(&[queued(4, Kind::Announce, "a", T0), ask], now));
    assert!(!wake_worthy(&[], now));
}

#[test]
fn a_notice_wakes_only_while_it_is_an_open_offer_to_the_developers() {
    let now = T0 + 100;
    let notice = queued(1, Kind::Notice, "steward-1", T0);
    assert!(!is_wake_worthy(&notice, now), "a plain notice");
    let offer = QueuedMessage {
        open_offer: true,
        ..notice
    };
    assert!(is_wake_worthy(&offer, now));
    let old = QueuedMessage {
        created_at: now - WORTHY_WITHIN,
        ..offer
    };
    assert!(!is_wake_worthy(&old, now), "older than a day");
}

#[test]
fn a_working_session_is_not_woken() {
    let active = WakeFacts {
        active: true,
        ..facts()
    };
    assert_eq!(wake_decision(&active, T0), WakeOutcome::NotNeeded);
    let busy_waiter = WakeFacts {
        waiter: Some(false),
        ..active
    };
    assert_eq!(wake_decision(&busy_waiter, T0), WakeOutcome::NotNeeded);
}

#[test]
fn an_idle_session_with_a_live_waiter_gets_it_through_the_waiter() {
    let idle = WakeFacts {
        waiter: Some(true),
        host_last_poll: None,
        ..facts()
    };
    assert_eq!(wake_decision(&idle, T0), WakeOutcome::Waiter);
    let limit = WakeFacts {
        wakes_lately: DEFAULT_WAKES_PER_HOUR,
        ..idle
    };
    assert_eq!(wake_decision(&limit, T0), WakeOutcome::Limit);
    let waiting = WakeFacts {
        open_wake: true,
        ..limit
    };
    assert_eq!(
        wake_decision(&waiting, T0),
        WakeOutcome::Waiter,
        "a wake already asked for is the waiter's"
    );
}

#[test]
fn without_a_waiter_the_host_is_asked() {
    assert_eq!(wake_decision(&facts(), T0 + 1), WakeOutcome::Requested);
    let quiet_waiter = WakeFacts {
        waiter: Some(false),
        ..facts()
    };
    assert_eq!(
        wake_decision(&quiet_waiter, T0 + 1),
        WakeOutcome::Requested,
        "quiet for long: the host as before"
    );
    let no_host = WakeFacts {
        host_last_poll: None,
        ..facts()
    };
    assert_eq!(wake_decision(&no_host, T0), WakeOutcome::NoHost);
    assert_eq!(
        wake_decision(&facts(), T0 + HOST_ALIVE),
        WakeOutcome::NoHost,
        "the host stopped asking"
    );
    let pending = WakeFacts {
        open_wake: true,
        wakes_lately: DEFAULT_WAKES_PER_HOUR,
        ..facts()
    };
    assert_eq!(wake_decision(&pending, T0), WakeOutcome::Pending);
    let limit = WakeFacts {
        wakes_lately: DEFAULT_WAKES_PER_HOUR,
        ..facts()
    };
    assert_eq!(wake_decision(&limit, T0), WakeOutcome::Limit);
}

#[test]
fn the_senders_of_waiting_asks_are_told_once_each() {
    let queue = [
        queued(1, Kind::Ask, "kernel-1", T0),
        queued(2, Kind::Announce, "video-1", T0),
        queued(3, Kind::Ask, OWNER, T0),
        queued(4, Kind::Ask, "video-1", T0),
        queued(5, Kind::Ask, "kernel-1", T0),
    ];
    let (senders, asks) = senders_to_tell(&queue);
    assert_eq!(senders, ["kernel-1", "video-1"]);
    assert_eq!(asks, [1, 4, 5], "not the owner's");
}

#[test]
fn missed_wakes_are_the_sessions_with_something_wake_worthy() {
    let now = T0 + 10;
    let queue = [
        ("audio-1".to_string(), queued(1, Kind::Announce, "a", T0)),
        ("audio-1".to_string(), queued(2, Kind::Ask, "a", T0)),
        ("audio-1".to_string(), queued(3, Kind::Ask, "a", T0)),
        ("kernel-1".to_string(), queued(4, Kind::Announce, "a", T0)),
        ("video-1".to_string(), queued(5, Kind::Ask, "a", T0)),
    ];
    assert_eq!(missed_wakes(&queue, now), ["audio-1", "video-1"]);
}

#[test]
fn the_outcome_of_a_wake_maps_to_a_label_and_a_step() {
    let delivered = Finish::Delivered {
        message_ids: vec![4, 5],
    };
    let deferred = Finish::Deferred {
        reason: "busy".into(),
    };
    let failed = Finish::Failed {
        reason: "crashed".into(),
    };
    let unsupported = Finish::Unsupported {
        reason: "no command".into(),
    };
    let labels = [&delivered, &deferred, &failed, &unsupported].map(outcome_label);
    assert_eq!(labels, ["woken", "deferred", "failed", "unsupported"]);
    assert_eq!(
        finish_step(&delivered, 0, T0),
        FinishStep::Delivered(&[4, 5])
    );
    assert_eq!(
        finish_step(&deferred, 0, T0),
        FinishStep::Retry {
            attempts: 1,
            not_before: T0 + 60,
            note: "busy"
        }
    );
    assert_eq!(
        finish_step(&failed, MAX_FAILURES - 2, T0),
        FinishStep::Retry {
            attempts: MAX_FAILURES - 1,
            not_before: T0 + 60 * (MAX_FAILURES - 1),
            note: "crashed"
        }
    );
    assert_eq!(
        finish_step(&failed, MAX_FAILURES - 1, T0),
        FinishStep::GiveUp {
            attempts: MAX_FAILURES,
            reason: "crashed"
        }
    );
    assert_eq!(
        finish_step(&unsupported, 0, T0),
        FinishStep::Unsupported {
            reason: "no command"
        }
    );
}

#[test]
fn a_retry_backs_off_up_to_five_minutes() {
    let backoff: Vec<i64> = (1..=7).map(retry_backoff).collect();
    assert_eq!(backoff, [60, 120, 180, 240, 300, 300, 300]);
}

#[test]
fn a_host_report_marks_and_clears_missing_processes() {
    let record = |handle: &str, id: &str, gone: Option<i64>| ProcessRecord {
        handle: handle.into(),
        session_id: id.into(),
        process_gone_at: gone,
    };
    let records = [
        record("a", "sid-a", None),
        record("b", "sid-b", Some(T0 - 5)),
        record("c", "sid-c", None),
        record("d", "sid-d", Some(T0 - 5)),
    ];
    let alive = ["sid-a", "sid-b"].into_iter().collect();
    assert_eq!(
        process_changes(&records, &alive, T0),
        [("b".to_string(), None), ("c".to_string(), Some(T0))],
        "a missing one is marked the first time only"
    );
}

#[test]
fn the_waiter_takes_a_wake_the_host_has_not_taken() {
    let wake = |state| StoredWake {
        id: 7,
        handle: "a".into(),
        state,
        attempts: 0,
    };
    assert_eq!(
        waiter_step(
            Some(&wake(WakeState::Claimed)),
            0,
            DEFAULT_WAKES_PER_HOUR,
            false
        ),
        WaiterStep::LeaveToHost
    );
    assert_eq!(
        waiter_step(
            Some(&wake(WakeState::Pending)),
            DEFAULT_WAKES_PER_HOUR,
            DEFAULT_WAKES_PER_HOUR,
            false
        ),
        WaiterStep::TakeOver(7)
    );
    assert_eq!(
        waiter_step(
            None,
            DEFAULT_WAKES_PER_HOUR - 1,
            DEFAULT_WAKES_PER_HOUR,
            false
        ),
        WaiterStep::Record
    );
    assert_eq!(
        waiter_step(None, DEFAULT_WAKES_PER_HOUR, DEFAULT_WAKES_PER_HOUR, false),
        WaiterStep::Limit
    );
    assert_eq!(
        waiter_step(None, DEFAULT_WAKES_PER_HOUR, DEFAULT_WAKES_PER_HOUR, true),
        WaiterStep::Record,
        "an answer is not held back by the budget"
    );
    assert_eq!(
        waiter_step(None, 3, 4, false),
        WaiterStep::Record,
        "the budget is the configured one"
    );
}

#[test]
fn handed_messages_are_rendered_and_their_topics_listed_once() {
    let queue = [
        queued(1, Kind::Ask, "a", T0),
        QueuedMessage {
            topic: "sound".into(),
            ..queued(2, Kind::Announce, "a", T0)
        },
        queued(3, Kind::Announce, "a", T0),
    ];
    let items = rendered(&queue);
    assert_eq!(items.len(), 3);
    for item in &items {
        assert_eq!(item.rendered, render(item));
        assert!(item.rendered.ends_with(&item.text) || item.kind == Kind::Ask);
    }
    assert_eq!(items[0].from, "a");
    assert_eq!(topics_of(&items), ["msg:p/general", "msg:p/sound"]);
}

#[test]
fn a_dormant_claim_is_woken_once() {
    // The same rules as for an idle session, and no second wake for the same claim: it is
    // resumed once, then a message to the branch goes to the owner.
    assert_eq!(wake_decision(&facts(), T0 + 1), WakeOutcome::Requested);
    let woken = WakeFacts {
        claim_woken: true,
        blocked: false,
        unreachable: false,
        ..facts()
    };
    assert_eq!(wake_decision(&woken, T0 + 1), WakeOutcome::Limit);
    let waiting = WakeFacts {
        open_wake: true,
        ..woken
    };
    assert_eq!(
        wake_decision(&waiting, T0 + 1),
        WakeOutcome::Pending,
        "the open wake carries the new message too"
    );
    let no_host = WakeFacts {
        host_last_poll: None,
        ..woken
    };
    assert_eq!(wake_decision(&no_host, T0), WakeOutcome::NoHost);
}

#[test]
fn a_host_that_stopped_polling_is_down_one_that_never_polled_is_unknown() {
    assert!(!host_down(Some(T0), T0 + HOST_DOWN_AFTER - 1));
    assert!(host_down(Some(T0), T0 + HOST_DOWN_AFTER));
    assert!(
        !host_down(None, T0 + HOST_DOWN_AFTER),
        "no daemon expected: not reported"
    );
}

#[test]
fn an_answer_is_woken_even_when_the_wake_budget_is_used() {
    let used = WakeFacts {
        wakes_lately: DEFAULT_WAKES_PER_HOUR,
        ..facts()
    };
    assert_eq!(
        wake_decision(&used, T0 + 1),
        WakeOutcome::Limit,
        "an ask waits"
    );
    let answer = WakeFacts {
        answer_waiting: true,
        ..used
    };
    assert_eq!(wake_decision(&answer, T0 + 1), WakeOutcome::Requested);
    let waiter = WakeFacts {
        waiter: Some(true),
        ..answer
    };
    assert_eq!(wake_decision(&waiter, T0 + 1), WakeOutcome::Waiter);
    let ended_claim = WakeFacts {
        claim_woken: true,
        blocked: false,
        unreachable: false,
        ..answer
    };
    assert_eq!(
        wake_decision(&ended_claim, T0 + 1),
        WakeOutcome::Limit,
        "a dormant claim is still resumed once"
    );
}

#[test]
fn the_wake_budget_is_the_configured_one() {
    let lately = |max_wakes| WakeFacts {
        wakes_lately: 2,
        max_wakes,
        ..facts()
    };
    assert_eq!(wake_decision(&lately(2), T0 + 1), WakeOutcome::Limit);
    assert_eq!(wake_decision(&lately(3), T0 + 1), WakeOutcome::Requested);
}

#[test]
fn only_a_live_answer_in_the_queue_is_an_answer_waiting() {
    let q = |k, at| queued(1, k, "a", at);
    assert!(answer_waiting(
        &[q(Kind::Ask, T0), q(Kind::Answer, T0)],
        T0 + 1
    ));
    assert!(!answer_waiting(&[q(Kind::Ask, T0)], T0 + 1));
    assert!(
        !answer_waiting(&[q(Kind::Answer, T0 - 90_000)], T0 + 1),
        "too old"
    );
}
