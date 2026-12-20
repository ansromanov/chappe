use super::*;
use crate::forge::GiteaFeed;
use crate::message::OWNER;
use crate::registry::NewSession;
use serde_json::json;

const T0: i64 = 1_800_000_000;
const REPO: &str = "git.example/acme/app";
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

fn sess(handle: &str, branch: Option<&str>) -> Session {
    Session {
        handle: handle.into(),
        project: "app".into(),
        branch: branch.map(str::to_string),
        machine: "host".into(),
        tool: "claude".into(),
        roles: vec!["dev".into()],
        issue: None,
        worktree: None,
        session_id: None,
        transcript: None,
        name: None,
        registered_at: T0,
        last_seen: T0,
        left_at: None,
        process_gone_at: None,
        steward: false,
        activity: None,
    }
}

fn told(path: &str, a: &str, b: &str, at: i64) -> ToldCollision {
    ToldCollision {
        repo: REPO.into(),
        path: path.into(),
        a: a.into(),
        b: b.into(),
        at,
    }
}

fn merge<'a>(by: &'a Session) -> Merge<'a> {
    Merge {
        repo: "acme/app",
        number: Some(7),
        branch: "feat/x",
        key: HEAD,
        by,
    }
}

fn run(by: &Session, sessions: &[Session], collisions: &[ToldCollision]) -> Vec<Introduction> {
    introductions(&merge(by), sessions, collisions, T0 + 100)
}

fn recipients(i: &[Introduction]) -> Vec<(&str, Vec<&str>)> {
    i.iter()
        .map(|i| (i.other.as_str(), i.to.iter().map(String::as_str).collect()))
        .collect()
}

#[test]
fn both_sides_of_a_told_collision_are_introduced_with_the_paths_and_the_other_side() {
    let by = sess("a-1", Some("feat/x"));
    let other = sess("b-1", Some("feat/y"));
    let c = [
        told("src/z.rs", "a-1", "b-1", T0 + 10),
        told("src/a.rs", "a-1", "b-1", T0 + 20),
        told("src/a.rs", "a-1", "b-1", T0 + 30),
    ];
    let got = run(&by, &[other], &c);
    assert_eq!(recipients(&got), [("b-1", vec!["a-1", "b-1"])]);
    let text = &got[0].text;
    for part in [
        "a-1 merged branch feat/x, pull request #7 of acme/app",
        "b-1 (b-1, branch feat/y)",
        "src/a.rs, src/z.rs",
        "Agree in this thread who rebases first",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert_eq!(text.matches("src/a.rs").count(), 1, "a path once");
}

#[test]
fn at_most_five_paths_are_named_and_the_text_fits_a_message() {
    let by = sess("a-1", Some("feat/x"));
    let c: Vec<ToldCollision> = (0..9)
        .map(|i| {
            told(
                &format!("src/{}{i}.rs", "d/".repeat(40)),
                "a-1",
                "b-1",
                T0 + i,
            )
        })
        .collect();
    let got = run(&by, &[sess("b-1", Some("feat/y"))], &c);
    assert!(got[0].text.contains("and 4 more"), "{}", got[0].text);
    assert!(got[0].text.chars().count() <= MAX_TEXT_CHARS);
    assert_eq!(got[0].text.matches("src/").count(), MAX_PATHS);
}

#[test]
fn who_is_never_introduced() {
    let by = sess("a-1", Some("feat/x"));
    let c = |o: &str| [told("src/a.rs", "a-1", o, T0 + 10)];
    let steward = Session {
        steward: true,
        ..sess("s-1", Some("feat/s"))
    };
    let left = Session {
        left_at: Some(T0 + 50),
        ..sess("l-1", Some("feat/l"))
    };
    let silent = Session {
        last_seen: T0 - 100_000,
        ..sess("q-1", Some("feat/q"))
    };
    let elsewhere = Session {
        project: "lib".into(),
        ..sess("e-1", Some("feat/e"))
    };
    for other in [
        steward,
        left,
        silent,
        elsewhere,
        sess("n-1", None),
        sess("same-1", Some("feat/x")),
    ] {
        assert!(run(&by, std::slice::from_ref(&other), &c(&other.handle)).is_empty());
    }
    // No collision, an old one, another repository, and a stranger's pair.
    let other = sess("b-1", Some("feat/y"));
    assert!(run(&by, std::slice::from_ref(&other), &[]).is_empty());
    let old = [told("src/a.rs", "a-1", "b-1", T0 - DAY)];
    assert!(
        run(&by, std::slice::from_ref(&other), &old).is_empty(),
        "over a day ago"
    );
    let elsewhere = [ToldCollision {
        repo: "git.example/acme/other".into(),
        ..told("src/a.rs", "a-1", "b-1", T0 + 10)
    }];
    assert!(run(&by, std::slice::from_ref(&other), &elsewhere).is_empty());
    let strangers = [told("src/a.rs", "b-1", "c-1", T0 + 10)];
    assert!(run(&by, &[other], &strangers).is_empty());
}

#[test]
fn a_pair_is_introduced_once_per_merged_head() {
    let by = sess("a-1", Some("feat/x"));
    let other = sess("b-1", Some("feat/y"));
    let mut c = vec![told("src/a.rs", "a-1", "b-1", T0 + 10)];
    assert_eq!(run(&by, std::slice::from_ref(&other), &c).len(), 1);
    c.push(told(&format!("{MARK}{HEAD}"), "a-1", "b-1", T0 + 20));
    assert!(
        run(&by, std::slice::from_ref(&other), &c).is_empty(),
        "told for this head"
    );
    let again = Merge {
        key: "fedcba9876543210fedcba9876543210fedcba98",
        ..merge(&by)
    };
    assert_eq!(introductions(&again, &[other], &c, T0 + 100).len(), 1);
}

#[test]
fn an_ended_merging_session_is_not_written_to() {
    let by = Session {
        left_at: Some(T0 + 50),
        ..sess("a-1", Some("feat/x"))
    };
    let c = [told("src/a.rs", "a-1", "b-1", T0 + 10)];
    let got = run(&by, &[sess("b-1", Some("feat/y"))], &c);
    assert_eq!(recipients(&got), [("b-1", vec!["b-1"])]);
    assert!(
        got[0].text.contains("pull request #7"),
        "still names the merge"
    );
}

#[test]
fn the_repository_matches_by_owner_and_name_whatever_the_host() {
    assert!(same_repo("git.example/acme/app", "Acme/App"));
    assert!(same_repo("acme/app", "acme/app"));
    assert!(!same_repo("git.example/acme/app", "me/app2"));
    assert!(!same_repo("git.example/xacme/app", "acme/app"));
}

// The whole path, through the store and a merged webhook.

fn agent(machine: &str) -> Agent {
    Agent {
        machine: machine.into(),
        tool: "claude".into(),
    }
}

fn store() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.ensure_projects(&["all".into(), "app".into()]).unwrap();
    s
}

fn on(s: &Store, machine: &str, branch: &str, name: &str) -> String {
    let new = NewSession {
        roles: vec!["dev".into()],
        project: "app".into(),
        branch: Some(branch.into()),
        name: Some(name.into()),
        ..NewSession::default()
    };
    s.register(&agent(machine), new, T0).unwrap().handle
}

fn collide(s: &Store, path: &str, one: &str, two: &str, at: i64) {
    let (a, b) = crate::collision::pair(one, two);
    let key = CollisionKey {
        repo: REPO,
        path,
        a,
        b,
    };
    s.atomic(|tx| tx.record_collision(&key, at)).unwrap();
}

fn merged(s: &Store, delivery: &str, head: &str, at: i64) -> Vec<String> {
    let payload = json!({
        "action": "closed",
        "repository": {"full_name": "acme/app"},
        "sender": {"login": "ann"},
        "pull_request": {
            "number": 7, "merged": true, "state": "closed",
            "head": {"ref": "feat/x", "sha": head},
        },
    });
    s.gitea_event("pull_request", delivery, &payload, at)
        .unwrap()
}

fn intros(s: &Store, handle: &str) -> Vec<(i64, String)> {
    s.atomic(|tx| tx.queued(handle))
        .unwrap()
        .into_iter()
        .filter(|m| m.sender == CHAPPE)
        .map(|m| (m.id, m.text))
        .collect()
}

#[test]
fn a_merge_puts_both_sessions_into_one_thread_once_per_head() {
    let s = store();
    let ann = on(&s, "host-a", "feat/x", "Ann");
    let bob = on(&s, "host-b", "feat/y", "Bob");
    collide(&s, "src/lib.rs", &ann, &bob, T0 + 10);
    let pages = merged(&s, "d1", HEAD, T0 + 100);
    assert!(pages.contains(&"msg:app/general".to_string()), "{pages:?}");
    let (to_ann, to_bob) = (intros(&s, &ann), intros(&s, &bob));
    assert_eq!(to_ann.len(), 1);
    assert_eq!(to_ann, to_bob, "one message, queued to both");
    let (id, text) = &to_ann[0];
    assert!(
        text.contains("src/lib.rs") && text.contains("Bob"),
        "{text}"
    );
    let thread = s.thread(*id).unwrap().unwrap();
    let mut who = thread.participants();
    who.sort();
    let mut both = vec![ann.clone(), bob.clone()];
    both.sort();
    assert_eq!(
        who, both,
        "both are in the thread, the owner and chappe are not"
    );
    assert!(
        !thread
            .participants()
            .iter()
            .any(|h| h == OWNER || h == CHAPPE)
    );

    // Redelivery and the same head again change nothing; a new head introduces again.
    merged(&s, "d1", HEAD, T0 + 101);
    merged(&s, "d2", HEAD, T0 + 102);
    assert_eq!(intros(&s, &ann).len(), 1);
    merged(&s, "d3", &"f".repeat(40), T0 + 103);
    assert_eq!(intros(&s, &ann).len(), 2);
}

#[test]
fn the_idle_receivers_are_asked_to_be_woken_within_the_budget() {
    let s = store();
    let ann = on(&s, "host-a", "feat/x", "Ann");
    let bob = on(&s, "host-b", "feat/y", "Bob");
    collide(&s, "src/lib.rs", &ann, &bob, T0 + 10);
    // Ann merged and sits idle, Bob too; the host of each asked lately, so a wake can be asked.
    let at = T0 + 1000;
    for machine in ["host-a", "host-b"] {
        s.host_is_up(machine, at);
    }
    merged(&s, "d1", HEAD, at);
    let wakes = |h: &str| s.atomic(|tx| tx.wakes_since(h, T0)).unwrap();
    assert_eq!(wakes(&bob), 1);
    // The budget (two an hour) holds for a session introduced again and again.
    for (i, head) in ["1", "2", "3"].iter().enumerate() {
        merged(&s, &format!("w{i}"), &head.repeat(40), at + 1 + i as i64);
    }
    assert!(wakes(&bob) <= 2, "{}", wakes(&bob));
}

#[test]
fn an_ended_merging_session_leaves_the_notice_to_the_other_one() {
    let s = store();
    let ann = on(&s, "host-a", "feat/x", "Ann");
    let bob = on(&s, "host-b", "feat/y", "Bob");
    collide(&s, "src/lib.rs", &ann, &bob, T0 + 10);
    s.atomic(|tx| tx.end_session(&ann, T0 + 50)).unwrap();
    merged(&s, "d1", HEAD, T0 + 100);
    assert!(intros(&s, &ann).is_empty());
    assert_eq!(intros(&s, &bob).len(), 1);
}

#[test]
fn a_merge_without_a_collision_or_a_branch_session_writes_nothing() {
    let s = store();
    let ann = on(&s, "host-a", "feat/x", "Ann");
    let bob = on(&s, "host-b", "feat/y", "Bob");
    assert!(merged(&s, "d1", HEAD, T0 + 100).is_empty());
    s.atomic(|tx| tx.end_session(&bob, T0 + 50)).unwrap();
    collide(&s, "src/lib.rs", &ann, &bob, T0 + 10);
    merged(&s, "d2", &"e".repeat(40), T0 + 101);
    assert!(intros(&s, &ann).is_empty(), "the other side ended");
}

#[test]
fn a_notice_of_the_service_in_an_inbox_says_how_to_reply_in_its_thread() {
    let s = store();
    let ann = on(&s, "host-a", "feat/x", "Ann");
    let bob = on(&s, "host-b", "feat/y", "Bob");
    collide(&s, "src/lib.rs", &ann, &bob, T0 + 10);
    merged(&s, "d1", HEAD, T0 + 100);
    let id = intros(&s, &bob)[0].0;
    let item = s.inbox(&agent("host-b"), &bob, T0 + 200).unwrap();
    let shown = crate::messaging::render(&item.messages[0]);
    assert!(
        shown.contains(&format!("chappe reply --thread {id} ")),
        "{shown}"
    );
}
