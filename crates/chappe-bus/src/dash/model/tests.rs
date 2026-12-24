use super::*;
use crate::policy::Policy;
use crate::storage::{ClosedAsk, Mode};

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
        alive_at: None,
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
    lost.reply_by = Some(NOW - HOUR);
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
    lost.reply_by = Some(NOW - 60);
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
    let mut lost = message(3, "api", "a", "b", "notice", 2 * DAY);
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

/// Fifty projects, almost no messages, many tokens: what the pages of a real service look like.
fn busy_without_talk() -> Facts {
    let mut f = facts();
    f.projects = (0..50).map(|n| format!("p{n:02}")).collect();
    f.activity = ["p00", "p01", "p02", "p03"]
        .iter()
        .enumerate()
        .flat_map(|(i, p)| {
            (0..3).map(move |h| Activity {
                project: (*p).into(),
                at: NOW - HOUR * (i as i64 * 2 + h),
                replies: 40,
                direct: 2,
            })
        })
        .collect();
    f.messages = vec![read(message(1, "p01", "a", "b", "notice", 120), 3)];
    f.events = vec![("p04".into(), NOW - HOUR)];
    f
}

#[test]
fn work_without_messages_is_activity_of_a_project() {
    let f = busy_without_talk();
    let p = pulse_of(&f, "p00");
    assert_eq!(p.state, PulseState::Working);
    assert_eq!(p.headline, Headline::Signal(NOW));
    assert_eq!(
        p.hours[23],
        (42, false),
        "replies and direct messages are in the bar"
    );
    assert_eq!(p.replies, 120);
    let p = pulse_of(&f, "p04");
    assert_eq!(
        p.state,
        PulseState::Working,
        "an event of a pull request counts"
    );
    assert_eq!(p.hours.iter().map(|h| h.0).sum::<usize>(), 1);
}

#[test]
fn home_shows_the_active_projects_and_folds_the_rest() {
    let f = busy_without_talk();
    let (active, quiet): (Vec<Pulse>, Vec<Pulse>) = split_active(pulse(&f, &th()), NOW, &th());
    assert_eq!((active.len(), quiet.len()), (5, 45));
    assert_eq!(active[0].project, "p00");
}

#[test]
fn writing_now_holds_recent_messages_of_agents_only() {
    let mut f = facts();
    f.messages = vec![
        message(1, "api", "a", "b", "notice", 7200),
        message(2, "api", "forge", "b", "notice", 60),
        message(3, "api", "chappe", "b", "notice", 30),
        message(4, "api", "a", "b", "notice", 100),
        message(5, "api", "a", "b", "notice", 40),
    ];
    assert_eq!(
        live(&f, &th()).iter().map(|l| l.id).collect::<Vec<_>>(),
        [5, 4]
    );
    assert_eq!(last_said(&f), Some(NOW - 40));
    f.messages.truncate(3);
    assert!(live(&f, &th()).is_empty());
    assert_eq!(last_said(&f), Some(NOW - 7200));
}

#[test]
fn the_window_is_whole_calendar_days_including_today() {
    let now = 20_000 * DAY + 5 * HOUR;
    assert_eq!(th().window_start(now), 19_994 * DAY);
    let mut f = facts();
    f.now = now;
    assert_eq!(delivery(&f, &th()).days.len(), 7);
}

#[test]
fn a_closed_ask_the_owner_has_not_seen_needs_attention_once() {
    let mut f = facts();
    f.closed = vec![ClosedAsk {
        id: 4,
        from: "a".into(),
        to: "b".into(),
        at: NOW - 100,
    }];
    assert!(matches!(
        needs(&f, &th())[..],
        [Need::Overdue { id: 4, .. }]
    ));
    let mut late = read(message(4, "api", "a", "b", "ask", 3600), 3);
    late.reply_by = Some(NOW - 100);
    f.messages = vec![late];
    assert_eq!(needs(&f, &th()).len(), 1, "not twice");
}

#[test]
fn a_delivery_withdrawn_before_its_time_is_not_lost() {
    let mut f = facts();
    let mut offer = message(1, "api", "a", "b", "ask", 30);
    offer.deliveries = 3;
    offer.expired = 2;
    offer.reply_by = Some(NOW + 600);
    f.messages = vec![offer.clone()];
    assert!(
        needs(&f, &th()).is_empty(),
        "one still waits and there is time"
    );
    offer.expired = 3;
    f.messages = vec![offer];
    assert!(needs(&f, &th()).is_empty(), "taken back, its time not over");
}

#[test]
fn what_the_owner_marked_seen_is_not_listed_again_and_a_dead_one_has_no_button() {
    let mut f = facts();
    let mut late = read(message(4, "api", "a", "b", "ask", 3600), 3);
    late.reply_by = Some(NOW - 100);
    let mut lost = message(5, "api", "a", "b", "ask", 3600);
    lost.expired = 1;
    lost.reply_by = Some(NOW - 100);
    let mut waiting = message(6, "api", "a", "b", "notice", 3600);
    waiting.reply_by = None;
    f.messages = vec![late, lost, waiting];
    let again: Vec<(i64, bool)> = needs(&f, &th())
        .iter()
        .filter_map(|n| match n {
            Need::Undelivered { id, again, .. } => Some((*id, *again)),
            _ => None,
        })
        .collect();
    assert_eq!(again, [(5, false), (6, true)]);
    f.seen = [4, 5].into_iter().collect();
    assert_eq!(needs(&f, &th()).len(), 1);
}

#[test]
fn a_window_of_a_day_or_less_is_rolling_hours_and_a_longer_one_whole_days() {
    const HOUR: i64 = 3600;
    let day = 86_400;
    let now = 100 * day + 5 * HOUR + 120;
    let mut th = th();
    th.stats_window = day;
    assert_eq!(th.window_start(now), 99 * day + 5 * HOUR);
    th.stats_window = 7 * day;
    assert_eq!(th.window_start(now), 94 * day);
}
