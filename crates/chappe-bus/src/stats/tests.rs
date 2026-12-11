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
