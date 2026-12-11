use super::*;
use crate::messaging::Outgoing;
use crate::registry::NewSession;
use crate::store::Agent;

const T0: i64 = 1_800_000_000;

fn host() -> Agent {
    Agent {
        machine: "host-a".into(),
        tool: "claude".into(),
    }
}

fn store() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["all".into(), "demo".into()]).unwrap();
    s
}

fn session(s: &Store, role: &str) -> String {
    let new = NewSession {
        roles: vec![role.into()],
        project: "demo".into(),
        ..NewSession::default()
    };
    s.register(&host(), new, T0).unwrap().handle
}

fn line(out: &str, start: &str) -> bool {
    out.lines().any(|l| l == start)
}

#[test]
fn messages_are_counted_by_project_kind_and_who_wrote_them() {
    let s = store();
    let me = session(&s, "dev");
    s.send(
        &host(),
        Outgoing {
            handle: me.clone(),
            kind: "announce".into(),
            what: Some("hello".into()),
            ..Outgoing::default()
        },
        T0 + 1,
    )
    .unwrap();
    s.owner_dm(&me, "from the page", T0 + 2).unwrap();
    let out = s.scrape(T0 + 3).unwrap();
    assert!(
        out.contains("# TYPE chappe_messages_total counter\n"),
        "{out}"
    );
    assert!(
        line(
            &out,
            "chappe_messages_total{project=\"all\",kind=\"announce\",source=\"agent\"} 1"
        ),
        "{out}"
    );
    assert!(
        line(
            &out,
            "chappe_messages_total{project=\"demo\",kind=\"announce\",source=\"owner\"} 1"
        ),
        "{out}"
    );
    assert!(!out.contains(&me), "a handle is never a label: {out}");
}

#[test]
fn a_refusal_is_counted_by_its_reason() {
    let s = store();
    let me = session(&s, "dev");
    let secret = Outgoing {
        handle: me,
        kind: "announce".into(),
        what: Some("-----BEGIN OPENSSH PRIVATE KEY-----".into()),
        ..Outgoing::default()
    };
    let _ = s.send(&host(), secret, T0 + 1);
    let out = s.scrape(T0 + 2).unwrap();
    assert!(
        line(
            &out,
            "chappe_rejections_total{project=\"demo\",reason=\"secret\"} 1"
        ),
        "{out}"
    );
}

#[test]
fn deliveries_sessions_wakes_and_approvals_are_gauges_by_state() {
    let s = store();
    let a = session(&s, "dev");
    let _b = session(&s, "audio");
    s.send(
        &host(),
        Outgoing {
            handle: a.clone(),
            kind: "ask".into(),
            to: Some("@audio".into()),
            what: Some("x".into()),
            why: Some("y".into()),
            expect: Some("z".into()),
            by: Some("30m".into()),
            ..Outgoing::default()
        },
        T0 + 1,
    )
    .unwrap();
    s.send(
        &host(),
        Outgoing {
            handle: a,
            kind: "approve".into(),
            action: Some("merge".into()),
            target: Some("o/r#1".into()),
            why: Some("green".into()),
            ..Outgoing::default()
        },
        T0 + 2,
    )
    .unwrap();
    let out = s.scrape(T0 + 3).unwrap();
    assert!(out.contains("# TYPE chappe_deliveries gauge\n"), "{out}");
    assert!(line(&out, "chappe_deliveries{state=\"queued\"} 1"), "{out}");
    assert!(
        line(&out, "chappe_sessions{state=\"active\",tool=\"claude\"} 2"),
        "{out}"
    );
    assert!(line(&out, "chappe_approvals{state=\"pending\"} 1"), "{out}");
}

#[test]
fn an_ask_that_ran_out_is_counted_closed_and_the_database_is_described() {
    let s = store();
    let out = s.scrape(T0).unwrap();
    assert!(out.contains("chappe_database_schema_version "), "{out}");
    assert!(
        out.contains("# TYPE chappe_database_size_bytes gauge\n"),
        "{out}"
    );
    assert!(
        !out.contains("chappe_asks_closed_total{"),
        "no rows, no series: {out}"
    );
    let me = session(&s, "dev");
    session(&s, "audio");
    let id = s
        .send(
            &host(),
            Outgoing {
                handle: me,
                kind: "ask".into(),
                to: Some("@audio".into()),
                what: Some("x".into()),
                why: Some("y".into()),
                expect: Some("z".into()),
                by: Some("30m".into()),
                ..Outgoing::default()
            },
            T0 + 1,
        )
        .unwrap()
        .id
        .unwrap();
    s.conn()
        .execute(
            "INSERT INTO ask_closed (message_id, at) VALUES (?1, ?2)",
            rusqlite::params![id, T0 + 5],
        )
        .unwrap();
    let out = s.scrape(T0 + 6 + 3600).unwrap();
    assert!(
        line(&out, "chappe_asks_closed_total{project=\"demo\"} 1"),
        "{out}"
    );
}

#[test]
fn a_scrape_is_read_once_in_ten_seconds() {
    let s = store();
    let me = session(&s, "dev");
    let first = s.scrape(T0).unwrap();
    s.owner_dm(&me, "hello", T0 + 1).unwrap();
    assert_eq!(s.scrape(T0 + 5).unwrap(), first, "cached");
    let later = s.scrape(T0 + 11).unwrap();
    assert!(
        line(
            &later,
            "chappe_messages_total{project=\"demo\",kind=\"announce\",source=\"owner\"} 1"
        ),
        "{later}"
    );
}

#[test]
fn delivery_and_answer_times_are_histograms_in_seconds() {
    let s = store();
    let me = session(&s, "dev");
    let audio = {
        let new = NewSession {
            roles: vec!["audio".into()],
            project: "demo".into(),
            ..NewSession::default()
        };
        let other = Agent {
            machine: "mac".into(),
            tool: "codex".into(),
        };
        (s.register(&other, new, T0).unwrap().handle, other)
    };
    let id = s
        .send(
            &host(),
            Outgoing {
                handle: me,
                kind: "ask".into(),
                to: Some("@audio".into()),
                what: Some("x".into()),
                why: Some("y".into()),
                expect: Some("z".into()),
                by: Some("30m".into()),
                ..Outgoing::default()
            },
            T0 + 1,
        )
        .unwrap()
        .id
        .unwrap();
    s.inbox(&audio.1, &audio.0, T0 + 10).unwrap();
    s.conn()
        .execute(
            "UPDATE deliveries SET state = 'delivered', delivered_at = ?2 WHERE message_id = ?1",
            rusqlite::params![id, T0 + 31],
        )
        .unwrap();
    s.send(
        &audio.1,
        Outgoing {
            handle: audio.0.clone(),
            kind: "answer".into(),
            ask: Some(id),
            result: Some("done".into()),
            ..Outgoing::default()
        },
        T0 + 121,
    )
    .unwrap();
    let out = s.scrape(T0 + 200).unwrap();
    assert!(
        out.contains("# TYPE chappe_delivery_seconds histogram\n"),
        "{out}"
    );
    // 30 s from send to delivery: not in 15 s, in 60 s.
    assert!(
        line(&out, "chappe_delivery_seconds_bucket{le=\"15\"} 0"),
        "{out}"
    );
    assert!(
        line(&out, "chappe_delivery_seconds_bucket{le=\"60\"} 1"),
        "{out}"
    );
    assert!(
        line(&out, "chappe_delivery_seconds_bucket{le=\"+Inf\"} 1"),
        "{out}"
    );
    assert!(line(&out, "chappe_delivery_seconds_sum 30"), "{out}");
    assert!(line(&out, "chappe_delivery_seconds_count 1"), "{out}");
    // 120 s from ask to answer.
    assert!(
        line(
            &out,
            "chappe_answer_seconds_bucket{project=\"demo\",le=\"60\"} 0"
        ),
        "{out}"
    );
    assert!(
        line(
            &out,
            "chappe_answer_seconds_bucket{project=\"demo\",le=\"300\"} 1"
        ),
        "{out}"
    );
    assert!(
        line(&out, "chappe_answer_seconds_count{project=\"demo\"} 1"),
        "{out}"
    );
}
