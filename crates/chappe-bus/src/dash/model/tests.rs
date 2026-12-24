use super::*;
use crate::storage::Mode;

const NOW: i64 = 2_000_000_000;

fn th() -> Thresholds {
    Thresholds::of(&Policy::default())
}

fn session(handle: &str, project: &str, machine: &str) -> Session {
    Session {
        handle: handle.into(),
        machine: machine.into(),
        tool: "claude".into(),
        roles: vec!["dev".into()],
        project: project.into(),
        issue: None,
        branch: None,
        worktree: None,
        session_id: None,
        transcript: None,
        name: Some(format!("Name of {handle}")),
        registered_at: NOW - DAY,
        last_seen: NOW - 60,
        left_at: None,
        process_gone_at: None,
        steward: false,
        activity: None,
        ephemeral: false,
    }
}

fn message(id: i64, project: &str, from: &str, to: &str, kind: &str, ago: i64) -> DashMessage {
    DashMessage {
        id,
        project: project.into(),
        topic: "general".into(),
        kind: kind.into(),
        sender: from.into(),
        to_handle: Some(to.into()),
        text: "First line\nSecond line".into(),
        created_at: NOW - ago,
        deliveries: 1,
        ..DashMessage::default()
    }
}

fn read(mut m: DashMessage, after: i64) -> DashMessage {
    m.delivered = 1;
    m.handed_at = Some(m.created_at + after);
    m.delivered_at = Some(m.created_at + after);
    m
}

fn question(project: &str, ago: i64) -> OwnerQuestion {
    OwnerQuestion {
        id: 9,
        project: project.into(),
        topic: "general".into(),
        who: "Architect".into(),
        text: "Which?\nTwo exist".into(),
        at: NOW - ago,
    }
}

fn facts() -> Facts {
    Facts {
        now: NOW,
        ..Facts::default()
    }
}

fn pulse_of(f: &Facts, project: &str) -> Pulse {
    pulse(f, &th())
        .into_iter()
        .find(|p| p.project == project)
        .unwrap()
}

#[test]
fn a_question_waiting_long_enough_makes_a_project_stuck() {
    let mut f = facts();
    f.questions = vec![question("api", 2520)];
    let p = pulse_of_with_projects(&mut f, "api");
    assert_eq!(p.state, PulseState::Stuck);
    assert_eq!(
        p.headline,
        Headline::Waiting {
            who: "Architect".into(),
            since: NOW - 2520
        }
    );
    // A question asked a moment ago does not stop the work yet.
    f.questions = vec![question("api", 5)];
    assert_ne!(pulse_of(&f, "api").state, PulseState::Stuck);
}

fn pulse_of_with_projects(f: &mut Facts, project: &str) -> Pulse {
    f.projects = vec![project.into()];
    pulse_of(f, project)
}

#[test]
fn undelivered_messages_and_red_pulls_make_it_fail_and_show_red_hours() {
    let mut f = facts();
    f.sessions = vec![session("a", "api", "host-a")];
    let mut lost = message(1, "api", "a", "b", "ask", 3 * HOUR);
    lost.expired = 1;
    f.messages = vec![lost, read(message(2, "api", "a", "b", "ask", 60), 4)];
    let p = pulse_of(&f, "api");
    assert_eq!(p.state, PulseState::Failing);
    assert_eq!(p.headline, Headline::Undelivered(1));
    assert_eq!(
        (p.messages, p.asks, p.answered, p.undelivered),
        (2, 2, 0, 1)
    );
    assert_eq!(p.hours.len(), 24);
    assert_eq!(p.hours[23], (1, false));
    assert_eq!(p.hours[20], (1, true));
    f.messages = vec![];
    f.pulls = vec![DashPull {
        repo: "acme/api".into(),
        number: 7,
        branch: "x".into(),
        state: "red".into(),
        at: NOW,
    }];
    let p = pulse_of(&f, "api");
    assert_eq!(
        (p.state, p.headline, p.red_pulls, p.open_pulls),
        (PulseState::Failing, Headline::RedPull(7), 1, 1)
    );
}

#[test]
fn recent_work_is_working_and_old_is_quiet_and_the_latest_active_is_first() {
    let mut f = facts();
    let mut idle = session("z", "docs", "host-a");
    idle.last_seen = NOW - 2 * DAY;
    f.sessions = vec![idle, session("a", "web", "host-a")];
    f.messages = vec![read(message(1, "web", "a", "b", "notice", 240), 1)];
    let all = pulse(&f, &th());
    assert_eq!(
        all.iter().map(|p| p.project.as_str()).collect::<Vec<_>>(),
        ["web", "docs"]
    );
    assert_eq!(
        (all[0].state, all[1].state),
        (PulseState::Working, PulseState::Quiet)
    );
    assert_eq!(all[0].pair, Some(("Name of a".into(), "b".into(), 1)));
}

#[test]
fn test_projects_are_left_out_of_everything() {
    let mut f = facts();
    f.projects = vec!["api".into(), "probe".into()];
    f.sessions = vec![session("a", "probe", "host-a")];
    f.messages = vec![message(1, "probe", "a", "b", "ask", 60)];
    f.questions = vec![question("probe", 3600)];
    let f = f.without_tests(&TestProjects::parse("probe").unwrap());
    assert!(f.sessions.is_empty() && f.messages.is_empty());
    assert!(needs(&f, &th()).is_empty());
    assert_eq!(
        pulse(&f, &th())
            .iter()
            .map(|p| p.project.as_str())
            .collect::<Vec<_>>(),
        ["api"]
    );
}

#[test]
fn what_needs_attention_is_listed_with_its_occasion() {
    let mut f = facts();
    f.questions = vec![question("api", 2520)];
    let mut lost = message(1, "api", "a", "b", "ask", 3600);
    lost.expired = 1;
    let mut late = read(message(2, "api", "a", "b", "ask", 3600), 3);
    late.reply_by = Some(NOW - 100);
    f.messages = vec![lost, late];
    f.leases = vec![BusLease {
        scope: "api".into(),
        resource: "editor".into(),
        holder: "a".into(),
        mode: Mode::Exclusive,
        since: NOW - 5 * HOUR,
        until: NOW + HOUR,
    }];
    let kinds: Vec<&str> = needs(&f, &th())
        .iter()
        .map(|n| match n {
            Need::Question { text, .. } => {
                assert_eq!(text, "Which?");
                "question"
            }
            Need::Undelivered { .. } => "lost",
            Need::Overdue { .. } => "late",
            Need::LongLease { .. } => "lease",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["question", "lost", "late", "lease"]);
}

#[test]
fn the_live_view_holds_the_last_messages_with_their_way_and_one_line() {
    let mut f = facts();
    for id in 1..=7 {
        f.messages
            .push(message(id, "api", "a", "b", "ask", 100 - id));
    }
    let mut answered = read(message(8, "api", "a", "b", "ask", 90), 4);
    answered.answered_at = Some(answered.created_at + 38);
    f.messages.push(answered);
    let l = live(&f, &th());
    assert_eq!(l.len(), 5);
    assert_eq!(l[0].id, 8);
    assert_eq!(l[0].line, "First line");
    assert_eq!(
        l[0].steps,
        [
            Step::Queued,
            Step::Delivered(4),
            Step::Read,
            Step::Answered(38)
        ]
    );
    assert_eq!(l[1].steps, [Step::Queued]);
}

#[test]
fn delivery_numbers_come_from_the_messages_of_the_window() {
    let mut f = facts();
    let mut slow = read(message(2, "api", "a", "b", "ask", 7200), 600);
    slow.answered_at = Some(slow.created_at + 700);
    let mut lost = message(3, "api", "a", "b", "notice", 7200);
    lost.expired = 1;
    f.messages = vec![
        read(message(1, "api", "a", "b", "notice", 7200), 5),
        slow,
        lost,
    ];
    f.wakes = vec![
        WakeCount {
            machine: "host-a".into(),
            outcome: "woken".into(),
            count: 9,
        },
        WakeCount {
            machine: "host-a".into(),
            outcome: "failed".into(),
            count: 1,
        },
    ];
    let d = delivery(&f, &th());
    assert_eq!(d.in_time, Some(33));
    assert_eq!((d.asks, d.answered, d.median), (1, 1, Some(700)));
    assert_eq!((d.woken, d.wake_tries), (9, 10));
    assert_eq!(d.why, [(Reason::SessionEnded, 1)]);
    assert_eq!(d.pairs.len(), 1);
    assert_eq!(d.days.len(), 7);
}

#[test]
fn notes_of_the_service_are_not_a_projects_pulse() {
    let mut f = facts();
    f.messages = vec![message(1, "all", "chappe", "b", "notice", 60)];
    f.messages[0].to_handle = None;
    assert!(
        pulse(&f, &th()).is_empty(),
        "the channel to everyone had no talk"
    );
}
