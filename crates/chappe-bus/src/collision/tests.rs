use super::*;
use crate::activity::ActivityUpdate;
use crate::registry::NewSession;
use crate::store::{Agent, Store};

const T0: i64 = 1_800_000_000;
const REPO: &str = "github.com/acme/core";

fn edit<'a>(
    handle: &'a str,
    worktree: &'a str,
    repo: Option<&'a str>,
    files: &'a [String],
) -> Edit<'a> {
    Edit {
        handle,
        worktree: Some(worktree),
        repo,
        files,
    }
}

fn files(list: &[&str]) -> Vec<String> {
    list.iter().map(|f| f.to_string()).collect()
}

#[test]
fn the_same_path_in_another_worktree_of_one_repository_collides() {
    let theirs = files(&["src/a.rs", "src/b.rs"]);
    let hits = find(
        &edit("me", "/w/one", Some(REPO), &[]),
        &files(&["src/a.rs"]),
        &[edit("you", "/w/two", Some(REPO), &theirs)],
    );
    assert_eq!(
        hits,
        [Hit {
            other: "you".into(),
            path: "src/a.rs".into()
        }]
    );
}

#[test]
fn the_same_worktree_is_one_workspace_not_a_collision() {
    let theirs = files(&["src/a.rs"]);
    let hits = find(
        &edit("me", "/w/one", Some(REPO), &[]),
        &files(&["src/a.rs"]),
        &[edit("you", "/w/one", Some(REPO), &theirs)],
    );
    assert!(hits.is_empty());
}

#[test]
fn another_repository_or_an_unknown_one_does_not_collide() {
    let theirs = files(&["README.md"]);
    let new = files(&["README.md"]);
    let other_repo = [edit(
        "you",
        "/w/two",
        Some("github.com/acme/other"),
        &theirs,
    )];
    assert!(find(&edit("me", "/w/one", Some(REPO), &[]), &new, &other_repo).is_empty());
    let unknown = [edit("you", "/w/two", None, &theirs)];
    assert!(find(&edit("me", "/w/one", Some(REPO), &[]), &new, &unknown).is_empty());
    assert!(
        find(
            &edit("me", "/w/one", None, &[]),
            &new,
            &[edit("you", "/w/two", Some(REPO), &theirs)]
        )
        .is_empty()
    );
}

#[test]
fn a_path_outside_the_repository_is_not_compared() {
    let theirs = files(&["/tmp/x.txt", "C:\\x\\y.txt"]);
    let hits = find(
        &edit("me", "/w/one", Some(REPO), &[]),
        &files(&["/tmp/x.txt", "C:\\x\\y.txt"]),
        &[edit("you", "/w/two", Some(REPO), &theirs)],
    );
    assert!(hits.is_empty());
}

#[test]
fn a_session_without_a_worktree_is_not_compared() {
    let theirs = files(&["a.rs"]);
    let mut you = edit("you", "/w/two", Some(REPO), &theirs);
    you.worktree = None;
    assert!(
        find(
            &edit("me", "/w/one", Some(REPO), &[]),
            &files(&["a.rs"]),
            &[you]
        )
        .is_empty()
    );
}

// The store side: one notice per pair and path an hour, to both sessions.

fn agent() -> Agent {
    Agent {
        machine: "laptop".into(),
        tool: "claude".into(),
    }
}

fn session(store: &Store, worktree: &str) -> String {
    let new = NewSession {
        roles: vec!["dev".into()],
        project: "demo".into(),
        name: Some(worktree.into()),
        worktree: Some(worktree.into()),
        ..NewSession::default()
    };
    store.register(&agent(), new, T0).unwrap().handle
}

fn edits(root: &str, path: &str) -> ActivityUpdate {
    ActivityUpdate {
        root: Some(root.into()),
        tool: Some("Edit".into()),
        files: vec![path.into()],
        repo: Some(REPO.into()),
        ..ActivityUpdate::default()
    }
}

fn notes(store: &Store, handle: &str) -> Vec<String> {
    store.inbox(&agent(), handle, T0 + 10_000).unwrap().notes
}

#[test]
fn both_sessions_get_one_note_and_the_pair_is_not_told_again_within_the_hour() {
    let store = Store::open_in_memory().unwrap();
    let a = session(&store, "/w/one");
    let b = session(&store, "/w/two");
    store
        .set_activity(&agent(), &a, edits("/w/one", "src/a.rs"), T0 + 1)
        .unwrap();
    assert!(notes(&store, &b).is_empty());
    store
        .set_activity(&agent(), &b, edits("/w/two", "src/a.rs"), T0 + 2)
        .unwrap();
    let (na, nb) = (notes(&store, &a), notes(&store, &b));
    assert_eq!(na.len(), 1, "{na:?}");
    assert_eq!(nb.len(), 1, "{nb:?}");
    assert!(
        na[0].contains("src/a.rs") && na[0].contains(&b),
        "{}",
        na[0]
    );
    assert!(
        nb[0].contains("src/a.rs") && nb[0].contains(&a),
        "{}",
        nb[0]
    );
    // The same path again within the hour: nothing.
    store
        .set_activity(&agent(), &a, edits("/w/one", "src/a.rs"), T0 + 600)
        .unwrap();
    assert!(notes(&store, &a).is_empty() && notes(&store, &b).is_empty());
    // After the hour, while both are still working: once more.
    store
        .set_activity(&agent(), &a, edits("/w/one", "src/a.rs"), T0 + 3600)
        .unwrap();
    store
        .set_activity(&agent(), &b, edits("/w/two", "src/a.rs"), T0 + 3650)
        .unwrap();
    assert_eq!(notes(&store, &a).len(), 1);
}

#[test]
fn an_ended_session_is_not_told() {
    let store = Store::open_in_memory().unwrap();
    let a = session(&store, "/w/one");
    let b = session(&store, "/w/two");
    store
        .set_activity(&agent(), &a, edits("/w/one", "x.rs"), T0 + 1)
        .unwrap();
    store.leave(&agent(), &a, T0 + 2).unwrap();
    store
        .set_activity(&agent(), &b, edits("/w/two", "x.rs"), T0 + 3)
        .unwrap();
    assert!(notes(&store, &b).is_empty());
}

#[test]
fn an_old_edit_of_an_idle_session_is_not_a_collision() {
    let store = Store::open_in_memory().unwrap();
    let a = session(&store, "/w/one");
    let b = session(&store, "/w/two");
    store
        .set_activity(&agent(), &a, edits("/w/one", "x.rs"), T0 + 1)
        .unwrap();
    // Five hours later the other session edits the same path.
    store
        .set_activity(&agent(), &b, edits("/w/two", "x.rs"), T0 + 5 * 3600)
        .unwrap();
    assert!(notes(&store, &a).is_empty() && notes(&store, &b).is_empty());
}

#[test]
fn a_told_collision_is_counted_once_per_pair_not_per_note() {
    let store = Store::open_in_memory().unwrap();
    let a = session(&store, "/w/one");
    let b = session(&store, "/w/two");
    store
        .set_activity(&agent(), &a, edits("/w/one", "src/a.rs"), T0 + 1)
        .unwrap();
    store
        .set_activity(&agent(), &b, edits("/w/two", "src/a.rs"), T0 + 2)
        .unwrap();
    let out = store.metrics().render();
    assert!(out.contains("chappe_collision_notes_total 1\n"), "{out}");
}

// The pure helpers and the read, decide, apply over the fake.

#[test]
fn a_pair_is_stored_lesser_handle_first_and_told_again_after_the_hour() {
    assert_eq!(pair("kernel-1", "audio-1"), ("audio-1", "kernel-1"));
    assert_eq!(pair("audio-1", "kernel-1"), ("audio-1", "kernel-1"));
    assert!(tell_again(None, T0));
    assert!(!tell_again(Some(T0), T0 + TELL_AGAIN_SECS - 1));
    assert!(tell_again(Some(T0), T0 + TELL_AGAIN_SECS));
}

#[test]
fn the_notice_names_the_path_the_other_session_and_its_branch() {
    let text = notice("src/a.rs", REPO, "kernel-1", Some("fix/a"));
    assert!(
        text.starts_with("Collision: the path `src/a.rs` of github.com/acme/core"),
        "{text}"
    );
    assert!(
        text.contains("kernel-1 (branch fix/a) in another worktree"),
        "{text}"
    );
    assert!(text.contains("chappe ask --to kernel-1 ..."), "{text}");
    assert!(!notice("src/a.rs", REPO, "kernel-1", None).contains("branch"));
}

mod over_the_fake {
    use super::*;
    use crate::activity::Activity;
    use crate::storage::fake::Fake;
    use crate::storage::{ActivityStore, MessageStore, RegistryStore};

    fn fake_session(fake: &Fake, handle: &str, root: &str, branch: Option<&str>) -> Session {
        let new = NewSession {
            roles: vec!["dev".into()],
            project: "demo".into(),
            branch: branch.map(str::to_string),
            ..NewSession::default()
        };
        fake.insert_session(handle, &agent(), &new, false, T0)
            .unwrap();
        fake.set_activity(
            handle,
            &Activity {
                tool: Some("Edit".into()),
                command: None,
                files: files(&["src/a.rs"]),
                repo: Some(REPO.into()),
                root: Some(root.into()),
                at: T0 + 1,
            },
        )
        .unwrap();
        fake.session(handle).unwrap().unwrap()
    }

    #[test]
    fn both_sessions_get_a_note_once_an_hour() {
        let fake = Fake::new();
        fake_session(&fake, "audio-1", "/w/one", None);
        let me = fake_session(&fake, "kernel-1", "/w/two", Some("fix/a"));
        let new = files(&["src/a.rs"]);
        let told = fake.atomic(|tx| tell_in(tx, &me, &new, T0 + 2)).unwrap();
        assert_eq!(told, 1);
        let a = fake.take_notes("audio-1", T0 + 3).unwrap();
        let k = fake.take_notes("kernel-1", T0 + 3).unwrap();
        assert!(
            a.len() == 1 && a[0].contains("kernel-1 (branch fix/a)"),
            "{a:?}"
        );
        assert!(k.len() == 1 && k[0].contains("audio-1 in another"), "{k:?}");
        assert_eq!(
            fake.atomic(|tx| tell_in(tx, &me, &new, T0 + 600)).unwrap(),
            0
        );
        assert_eq!(
            fake.atomic(|tx| tell_in(tx, &me, &[], T0 + 4000)).unwrap(),
            0,
            "no new path"
        );
    }

    #[test]
    fn a_failed_note_leaves_no_record_of_the_pair() {
        // The record and the notes are one transaction: a rollback leaves neither.
        let fake = Fake::new();
        fake_session(&fake, "audio-1", "/w/one", None);
        let me = fake_session(&fake, "kernel-1", "/w/two", None);
        let new = files(&["src/a.rs"]);
        let err = fake
            .atomic(|tx| {
                tell_in(tx, &me, &new, T0 + 2)?;
                Err::<(), _>(crate::store::StoreError::NoSuchTopic)
            })
            .unwrap_err();
        assert!(matches!(err, crate::store::StoreError::NoSuchTopic));
        assert!(fake.take_notes("audio-1", T0 + 3).unwrap().is_empty());
        assert_eq!(fake.atomic(|tx| tell_in(tx, &me, &new, T0 + 4)).unwrap(), 1);
    }
}

#[test]
fn a_told_pair_is_remembered_as_long_as_it_is_not_told_again() {
    assert_eq!(remember_for(3600), 24 * 3600);
    assert_eq!(remember_for(48 * 3600), 48 * 3600);
}
