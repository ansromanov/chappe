use super::*;
use crate::chat::NewMessage;
use crate::message::{Kind, OWNER};
use crate::registry::NewSession;
use crate::store::Agent;

const T0: i64 = 1_800_000_000;

fn devbox() -> Agent {
    Agent {
        machine: "host-a".into(),
        tool: "claude".into(),
    }
}

fn store() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["demo".into()]).unwrap();
    s
}

fn session(s: &Store) -> String {
    let new = NewSession {
        roles: vec!["dev".into()],
        project: "demo".into(),
        ..NewSession::default()
    };
    s.register(&devbox(), new, T0).unwrap().handle
}

/// A message written at the time the tests work in.
fn say(s: &Store, sender: &str, kind: Kind, text: &str) -> i64 {
    let id = s
        .add_message(&NewMessage {
            project: "demo",
            topic: "general",
            sender,
            kind,
            text,
        })
        .unwrap()
        .id;
    s.conn()
        .execute(
            "UPDATE messages SET created_at = ?2 WHERE id = ?1",
            params![id, T0],
        )
        .unwrap();
    id
}

fn keys(s: &Store, now: i64) -> Vec<String> {
    s.notifications(now)
        .unwrap()
        .into_iter()
        .map(|n| n.key)
        .collect()
}

#[test]
fn a_quiet_service_has_nothing_to_show() {
    let s = store();
    let h = session(&s);
    say(&s, &h, Kind::Announce, "starting");
    assert!(keys(&s, T0 + 5).is_empty());
    assert_eq!(s.unseen_notifications(T0 + 5).unwrap(), 0);
}

#[test]
fn a_question_to_the_owner_is_listed_until_the_owner_writes_in_its_topic() {
    let s = store();
    let h = session(&s);
    let id = say(&s, &h, Kind::Owner, "Which driver?\nTwo exist");
    let n = s.notifications(T0 + 5).unwrap();
    assert_eq!(n.len(), 1);
    assert_eq!(n[0].key, format!("owner:{id}"));
    assert!(n[0].text.contains("Which driver?") && !n[0].text.contains("Two exist"));
    assert_eq!(n[0].link, format!("/m/{id}"));
    say(&s, OWNER, Kind::Announce, "the first one");
    assert!(keys(&s, T0 + 6).is_empty());
}

#[test]
fn an_ask_closed_without_an_answer_is_listed_for_a_day() {
    let s = store();
    let h = session(&s);
    let id = say(&s, &h, Kind::Ask, "Need: x");
    s.conn()
        .execute(
            "INSERT INTO ask_closed (message_id, at) VALUES (?1, ?2)",
            params![id, T0 + 10],
        )
        .unwrap();
    assert_eq!(keys(&s, T0 + 11), [format!("closed:{id}")]);
    assert!(keys(&s, T0 + 10 + DAY + 1).is_empty());
}

#[test]
fn a_silent_host_with_sessions_is_listed_and_one_without_sessions_is_not() {
    let s = store();
    s.host_is_up("lonely", T0);
    session(&s);
    s.host_is_up("host-a", T0);
    let later = T0 + HOST_SILENT_SECS + 60;
    assert_eq!(keys(&s, later), [format!("host:host-a:{T0}")]);
    // A host that answers is fine again; when it goes quiet once more the item is new.
    s.host_is_up("host-a", later);
    assert!(keys(&s, later + 1).is_empty());
}

#[test]
fn opening_the_list_marks_what_is_on_it_as_seen_and_a_new_occasion_is_new_again() {
    let s = store();
    let h = session(&s);
    say(&s, &h, Kind::Owner, "first question");
    assert_eq!(s.unseen_notifications(T0 + 5).unwrap(), 1);
    let shown = s.notifications(T0 + 5).unwrap();
    // An item that appears while the page is being made is not marked.
    say(&s, &h, Kind::Owner, "asked meanwhile");
    s.mark_notifications_seen(&shown, T0 + 5).unwrap();
    assert_eq!(s.unseen_notifications(T0 + 6).unwrap(), 1);
    s.mark_notifications_seen(&s.notifications(T0 + 6).unwrap(), T0 + 6)
        .unwrap();
    assert_eq!(s.unseen_notifications(T0 + 6).unwrap(), 0);
    assert!(s.notifications(T0 + 6).unwrap().iter().all(|n| n.seen));
    say(&s, &h, Kind::Owner, "second question");
    assert_eq!(s.unseen_notifications(T0 + 7).unwrap(), 1);
}

mod page {
    use crate::web::testutil::*;
    use axum::http::StatusCode;

    async fn register(app: &axum::Router) -> String {
        let (status, _, out) = call(
            app,
            api(
                "POST",
                "/v1/sessions",
                Some(TOKEN),
                Some(r#"{"roles":["dev"],"project":"demo"}"#),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{out}");
        let start = out.find(r#""handle":""#).unwrap() + 10;
        out[start..start + out[start..].find('"').unwrap()].to_string()
    }

    #[tokio::test]
    async fn a_question_to_the_owner_is_counted_until_the_owner_answers() {
        let (app, _) = app();
        let dev = register(&app).await;
        let (_, _, nav) = call(&app, get_req("/nav")).await;
        assert!(
            nav.contains("Notifications") && !nav.contains(r#"title="1 new""#),
            "{nav}"
        );
        let ask = format!(
            r#"{{"handle":"{dev}","kind":"owner","topic":"general","what":"which driver?","why":"two exist","expect":"a name"}}"#
        );
        let (status, _, out) =
            call(&app, api("POST", "/v1/messages", Some(TOKEN), Some(&ask))).await;
        assert_eq!(status, StatusCode::CREATED, "{out}");
        let (_, _, nav) = call(&app, get_req("/nav")).await;
        assert!(nav.contains(r#"title="1 new""#), "{nav}");
        let (status, _, page) = call(&app, get_req("/notifications")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            page.contains("which driver?") && page.contains(r#"<li class="new">"#),
            "{page}"
        );
        // A GET alone, as a check makes it, clears nothing.
        let (_, _, nav) = call(&app, get_req("/nav")).await;
        assert!(nav.contains(r#"title="1 new""#), "{nav}");
        // Looking at the list clears the badge; the item stays listed, as seen.
        let post = form_req("/notifications/read", "", Some("https://chappe-bus.test"));
        assert_eq!(call(&app, post).await.0, StatusCode::NO_CONTENT);
        let (_, _, nav) = call(&app, get_req("/nav")).await;
        // The question still waits, so the counter does: it clears when the owner answers.
        assert!(nav.contains(r#"title="1 new""#), "{nav}");
        let (_, _, page) = call(&app, get_req("/notifications")).await;
        assert!(page.contains(r#"<li class="seen">"#), "{page}");
        let reply = form_req(
            "/p/demo/general/post",
            "text=the+first",
            Some("https://chappe-bus.test"),
        );
        assert_eq!(call(&app, reply).await.0, StatusCode::SEE_OTHER);
        let (_, _, nav) = call(&app, get_req("/nav")).await;
        assert!(!nav.contains(r#"title="1 new""#), "{nav}");
    }
}

mod approvals {
    use super::*;
    use crate::messaging::Outgoing;

    #[test]
    fn a_pending_approval_is_listed_once_not_as_a_question_and_leaves_when_decided() {
        let s = store();
        let h = session(&s);
        let card = s
            .send(
                &crate::store::Agent {
                    machine: "host-a".into(),
                    tool: "claude".into(),
                },
                Outgoing {
                    handle: h.clone(),
                    kind: "approve".into(),
                    action: Some("merge".into()),
                    target: Some("o/r#7".into()),
                    why: Some("green".into()),
                    ..Outgoing::default()
                },
                T0,
            )
            .unwrap()
            .id
            .unwrap();
        assert_eq!(keys(&s, T0 + 1), [format!("approve:{card}")]);
        let item = &s.notifications(T0 + 1).unwrap()[0];
        assert!(item.text.contains("approve: merge o/r#7") && item.link == format!("/t/{card}"));
        s.decide_approval(card, true, T0 + 2).unwrap();
        assert!(keys(&s, T0 + 3).is_empty());
        // One that runs out unanswered leaves the list too.
        let second = s
            .send(
                &crate::store::Agent {
                    machine: "host-a".into(),
                    tool: "claude".into(),
                },
                Outgoing {
                    handle: h,
                    kind: "approve".into(),
                    action: Some("release".into()),
                    target: Some("v1".into()),
                    why: Some("ready".into()),
                    ..Outgoing::default()
                },
                T0 + 4,
            )
            .unwrap()
            .id
            .unwrap();
        assert_eq!(keys(&s, T0 + 5), [format!("approve:{second}")]);
        assert!(keys(&s, T0 + 4 + 3600).is_empty());
    }
}

// The pure decision: which conditions are listed, and how.

mod decide {
    use super::*;
    use crate::messaging::{Approval, ApprovalState};
    use crate::storage::{ClosedAsk, OwnerQuestion, SilentHost};

    fn approval(id: i64, expires_at: i64) -> Approval {
        Approval {
            id,
            handle: "audio-1".into(),
            project: "demo".into(),
            action: "merge".into(),
            target: "o/r#7".into(),
            head: None,
            state: ApprovalState::Pending,
            created_at: T0 + 4,
            expires_at,
        }
    }

    fn facts() -> Facts {
        Facts {
            questions: vec![OwnerQuestion {
                id: 3,
                project: "demo".into(),
                topic: "general".into(),
                who: "Graphics".into(),
                text: format!("{}\nsecond line", "q".repeat(130)),
                at: T0 + 1,
            }],
            closed: vec![ClosedAsk {
                id: 5,
                from: "audio-1".into(),
                to: "?".into(),
                at: T0 + 3,
            }],
            silent_hosts: vec![SilentHost {
                machine: "host-a".into(),
                last_poll: T0,
            }],
            pending: vec![approval(7, T0 + 100), approval(8, T0 + 10)],
        }
    }

    #[test]
    fn each_condition_has_its_key_text_and_link_newest_first() {
        let n = notifications_of(facts(), &HashSet::new(), T0 + 10);
        let keys: Vec<&str> = n.iter().map(|n| n.key.as_str()).collect();
        assert_eq!(
            keys,
            ["approve:7", "closed:5", "owner:3", "host:host-a:1800000000",],
            "newest first; not a request whose time is up"
        );
        let owner = n.iter().find(|n| n.key == "owner:3").unwrap();
        assert_eq!(
            owner.text,
            format!("Graphics asks you in demo/general: {}", "q".repeat(120))
        );
        assert_eq!(owner.link, "/m/3");
        let closed = n.iter().find(|n| n.key == "closed:5").unwrap();
        assert_eq!(
            closed.text,
            "Request #5 of audio-1 to ? was closed without an answer"
        );
        let approve = n.iter().find(|n| n.key == "approve:7").unwrap();
        assert_eq!(
            (approve.text.as_str(), approve.link.as_str()),
            ("audio-1 asks you to approve: merge o/r#7", "/t/7")
        );
        assert!(n.iter().all(|n| !n.seen));
    }

    #[test]
    fn an_item_whose_key_was_seen_is_seen() {
        let seen: HashSet<String> = ["closed:5".to_string()].into();
        let n = notifications_of(facts(), &seen, T0 + 10);
        assert_eq!(
            n.iter()
                .filter(|n| n.seen)
                .map(|n| n.key.as_str())
                .collect::<Vec<_>>(),
            ["closed:5"]
        );
        assert!(notifications_of(Facts::default(), &seen, T0).is_empty());
    }
}
