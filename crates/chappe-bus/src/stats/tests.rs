use super::*;
use crate::messaging::Outgoing;
use crate::registry::NewSession;
use crate::store::Agent;

const T0: i64 = 1_800_000_000;
const DAY: i64 = 86_400;

fn agent(machine: &str, tool: &str) -> Agent {
    Agent {
        machine: machine.into(),
        tool: tool.into(),
    }
}

fn session(s: &Store, a: &Agent, role: &str) -> String {
    let new = NewSession {
        roles: vec![role.into()],
        project: "demo".into(),
        ..NewSession::default()
    };
    s.register(a, new, T0).unwrap().handle
}

fn store() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["all".into(), "demo".into()]).unwrap();
    s
}

fn ask(handle: &str, to: &str, what: &str) -> Outgoing {
    Outgoing {
        handle: handle.into(),
        kind: "ask".into(),
        to: Some(to.into()),
        what: Some(what.into()),
        why: Some("y".into()),
        expect: Some("z".into()),
        by: Some("30m".into()),
        ..Outgoing::default()
    }
}

#[test]
fn an_empty_database_gives_empty_numbers_not_errors() {
    let s = store();
    let st = s.stats(T0).unwrap();
    assert!(st.today.messages.is_empty() && st.week.messages.is_empty());
    assert_eq!(st.week.answers.count, 0);
    assert_eq!(st.week.answers.median, None);
    assert!(st.webhooks.is_empty() && st.wakes.is_empty() && st.pairs.is_empty());
}

#[test]
fn today_is_the_last_day_and_the_week_is_seven_of_them() {
    let s = store();
    let a = session(&s, &agent("host-a", "claude"), "dev");
    s.send(
        &agent("host-a", "claude"),
        Outgoing {
            handle: a.clone(),
            kind: "announce".into(),
            what: Some("old".into()),
            ..Outgoing::default()
        },
        T0,
    )
    .unwrap();
    let b = s
        .register(
            &agent("host-a", "claude"),
            NewSession {
                roles: vec!["dev".into()],
                project: "demo".into(),
                ..NewSession::default()
            },
            T0 + 3 * DAY,
        )
        .unwrap()
        .handle;
    s.send(
        &agent("host-a", "claude"),
        Outgoing {
            handle: b,
            kind: "announce".into(),
            what: Some("new".into()),
            ..Outgoing::default()
        },
        T0 + 3 * DAY,
    )
    .unwrap();
    let st = s.stats(T0 + 3 * DAY + 10).unwrap();
    let total = |p: &Period| p.messages.iter().map(|m| m.count).sum::<i64>();
    assert_eq!((total(&st.today), total(&st.week)), (1, 2));
    assert_eq!(st.week.messages[0].kind, "announce");
    assert_eq!(st.week.messages[0].project, "all");
    let later = s.stats(T0 + 8 * DAY).unwrap();
    assert_eq!(total(&later.week), 1, "the old one left the week");
}

#[test]
fn answers_and_deliveries_have_a_median_and_a_95th_percentile_and_asks_are_split() {
    let s = store();
    let (gm, mac) = (agent("host-a", "claude"), agent("mac", "codex"));
    let a = session(&s, &gm, "dev");
    let b = session(&s, &mac, "audio");
    let id = s
        .send(&gm, ask(&a, "@audio", "one"), T0 + 1)
        .unwrap()
        .id
        .unwrap();
    s.send(&gm, ask(&a, "@audio", "two"), T0 + 2).unwrap();
    s.send(
        &mac,
        Outgoing {
            handle: b.clone(),
            kind: "answer".into(),
            ask: Some(id),
            result: Some("ok".into()),
            ..Outgoing::default()
        },
        T0 + 121,
    )
    .unwrap();
    let st = s.stats(T0 + 200).unwrap();
    assert_eq!((st.today.asks, st.today.answered), (2, 1));
    assert_eq!(
        (
            st.today.answers.count,
            st.today.answers.median,
            st.today.answers.p95
        ),
        (1, Some(120), Some(120))
    );
    // The second ask runs out; it is counted expired once its time has passed and nobody answered.
    let st = s.stats(T0 + 2 + 30 * 60 + 1).unwrap();
    assert_eq!(st.today.expired, 1, "{:?}", st.today);
}

#[test]
fn webhook_health_is_per_repository_with_the_last_delivery_and_the_failures() {
    let s = store();
    s.log_webhook("gitea", "acme/demo", "comment", "accepted", T0)
        .unwrap();
    s.log_webhook("gitea", "acme/demo", "merged", "error", T0 + 5)
        .unwrap();
    s.log_webhook("github", "acme/other", "run", "accepted", T0 + 9)
        .unwrap();
    s.log_webhook("github", "?", "unknown", "bad_signature", T0 + 10)
        .unwrap();
    let st = s.stats(T0 + 20).unwrap();
    let demo = st.webhooks.iter().find(|w| w.repo == "acme/demo").unwrap();
    assert_eq!((demo.last_at, demo.ok, demo.failed), (T0 + 5, 1, 1));
    let unknown = st.webhooks.iter().find(|w| w.repo == "?").unwrap();
    assert_eq!(unknown.failed, 1);
}

#[test]
fn wakes_are_counted_per_machine_and_outcome() {
    let s = store();
    s.log_wake("mac", "woken", T0).unwrap();
    s.log_wake("mac", "failed", T0 + 1).unwrap();
    s.log_wake("mac", "woken", T0 + 2).unwrap();
    let st = s.stats(T0 + 10).unwrap();
    assert_eq!(
        st.wakes
            .iter()
            .find(|w| w.outcome == "woken")
            .unwrap()
            .count,
        2
    );
    assert!(st.wakes.iter().all(|w| w.machine == "mac"));
}

#[test]
fn who_talks_to_whom_is_by_tool_never_by_handle() {
    let s = store();
    let (gm, mac) = (agent("host-a", "claude"), agent("mac", "codex"));
    let a = session(&s, &gm, "dev");
    let b = session(&s, &mac, "audio");
    s.send(&gm, ask(&a, "@audio", "one"), T0 + 1).unwrap();
    let st = s.stats(T0 + 5).unwrap();
    assert_eq!(st.pairs.len(), 1, "{:?}", st.pairs);
    assert_eq!(
        (
            st.pairs[0].from.as_str(),
            st.pairs[0].to.as_str(),
            st.pairs[0].count
        ),
        ("claude", "codex", 1)
    );
    assert!(!format!("{:?}", st.pairs).contains(&a) && !format!("{:?}", st.pairs).contains(&b));
}

#[test]
fn the_busiest_topics_and_the_rule_hits_are_listed() {
    let s = store();
    let gm = agent("host-a", "claude");
    let a = session(&s, &gm, "dev");
    for i in 0..3 {
        s.owner_dm(&a, &format!("n{i}"), T0 + i).unwrap();
    }
    let _ = s.send(
        &gm,
        Outgoing {
            handle: a,
            kind: "announce".into(),
            what: Some("-----BEGIN OPENSSH PRIVATE KEY-----".into()),
            ..Outgoing::default()
        },
        T0 + 9,
    );
    let st = s.stats(T0 + 20).unwrap();
    assert_eq!(st.week.topics[0].count, 3, "{:?}", st.week.topics);
    assert_eq!(st.week.rejections, vec![("secret".to_string(), 1)]);
}

#[test]
fn the_logs_are_pruned_after_thirty_days() {
    let s = store();
    s.log_webhook("gitea", "acme/demo", "comment", "accepted", T0)
        .unwrap();
    s.log_wake("mac", "woken", T0).unwrap();
    s.log_webhook("gitea", "acme/demo", "comment", "accepted", T0 + 31 * DAY)
        .unwrap();
    s.log_wake("mac", "woken", T0 + 31 * DAY).unwrap();
    let n = |t: &str| {
        s.conn()
            .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
    };
    assert_eq!((n("webhook_log"), n("wake_log")), (1, 1));
}

mod page {
    use crate::web::testutil::*;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn the_page_shows_the_numbers_escapes_what_it_prints_and_is_linked_from_the_sidebar() {
        let (app, state) = app();
        state
            .store
            .log_webhook("gitea", "acme/<b>x</b>", "comment", "error", super::T0)
            .unwrap();
        state.store.log_wake("mac-1", "woken", super::T0).unwrap();
        let (status, _, body) = call(&app, get_req("/stats")).await;
        assert_eq!(status, StatusCode::OK);
        for needle in [
            "Stats",
            "Today",
            "Last 7 days",
            "Webhooks",
            "Wakes",
            "mac-1",
            "acme/&lt;b&gt;x&lt;/b&gt;",
        ] {
            assert!(body.contains(needle), "{needle}: {body}");
        }
        assert!(!body.contains("<b>x</b>"), "{body}");
        let (_, _, home) = call(&app, get_req("/")).await;
        assert!(home.contains(r#"href="/stats""#), "{home}");
    }
}

mod shape {
    use super::super::{MessageCount, Pair, TopicCount, WakeCount, WebhookHealth, period, shape};
    use crate::storage::{PeriodFacts, TrafficFacts};

    fn count(project: &str, kind: &str, count: i64) -> MessageCount {
        MessageCount {
            project: project.into(),
            kind: kind.into(),
            count,
        }
    }

    fn topic(project: &str, topic: &str, count: i64) -> TopicCount {
        TopicCount {
            project: project.into(),
            topic: topic.into(),
            count,
        }
    }

    #[test]
    fn a_period_is_ordered_by_count_and_name_with_percentiles_and_ten_topics() {
        let p = period(PeriodFacts {
            messages: vec![
                count("b", "ask", 1),
                count("a", "notice", 3),
                count("a", "ask", 1),
            ],
            delivery_times: vec![30, 10, 20],
            answer_times: vec![],
            asks: 4,
            answered: 2,
            expired: 1,
            rejections: vec![("loop".into(), 1), ("secret".into(), 2), ("hour".into(), 1)],
            topics: (0..12)
                .map(|i| topic("p", &format!("t{i:02}"), i % 3))
                .collect(),
        });
        assert_eq!(
            p.messages,
            [
                count("a", "notice", 3),
                count("a", "ask", 1),
                count("b", "ask", 1)
            ]
        );
        assert_eq!(
            (p.deliveries.count, p.deliveries.median, p.deliveries.p95),
            (3, Some(20), Some(30))
        );
        assert_eq!((p.answers.count, p.answers.median), (0, None));
        assert_eq!((p.asks, p.answered, p.expired), (4, 2, 1));
        assert_eq!(
            p.rejections,
            [
                ("secret".to_string(), 2),
                ("hour".into(), 1),
                ("loop".into(), 1)
            ]
        );
        assert_eq!(p.topics.len(), 10, "the busiest ten");
        assert_eq!(
            p.topics[..5],
            [
                topic("p", "t02", 2),
                topic("p", "t05", 2),
                topic("p", "t08", 2),
                topic("p", "t11", 2),
                topic("p", "t01", 1)
            ]
        );
    }

    #[test]
    fn the_logs_and_pairs_are_ordered_for_the_page() {
        let wake = |machine: &str, outcome: &str, count| WakeCount {
            machine: machine.into(),
            outcome: outcome.into(),
            count,
        };
        let pair = |from: &str, to: &str, count| Pair {
            from: from.into(),
            to: to.into(),
            count,
        };
        let hook = |repo: &str, forge: &str| WebhookHealth {
            repo: repo.into(),
            forge: forge.into(),
            last_at: 1,
            ok: 1,
            failed: 0,
        };
        let st = shape(
            PeriodFacts::default(),
            PeriodFacts::default(),
            TrafficFacts {
                webhooks: vec![hook("b", "gitea"), hook("a", "github"), hook("a", "gitea")],
                wakes: vec![
                    wake("mac", "failed", 1),
                    wake("box", "woken", 1),
                    wake("mac", "woken", 4),
                    wake("mac", "deferred", 1),
                ],
                pairs: vec![
                    pair("owner", "claude", 1),
                    pair("claude", "codex", 3),
                    pair("claude", "claude", 1),
                ],
            },
        );
        assert_eq!(
            st.webhooks,
            [hook("a", "gitea"), hook("a", "github"), hook("b", "gitea")]
        );
        assert_eq!(
            st.wakes,
            [
                wake("box", "woken", 1),
                wake("mac", "woken", 4),
                wake("mac", "deferred", 1),
                wake("mac", "failed", 1)
            ],
            "by machine, then the most frequent outcome"
        );
        assert_eq!(
            st.pairs,
            [
                pair("claude", "codex", 3),
                pair("claude", "claude", 1),
                pair("owner", "claude", 1)
            ]
        );
    }
}
