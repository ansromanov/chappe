//! The contract of [`ActivityStore`]. Each test seeds a backend, then runs its checks once
//! called directly and once, on a fresh backend seeded the same way, inside `atomic`.

use super::wake::T0;
use super::*;
use crate::activity::Activity;
use crate::registry::NewSession;
use crate::storage::activity::METHODS;
use crate::storage::{ActivityStore, CollisionKey, RegistryStore, ReportedEdits, ToldCollision};
use crate::store::Agent;

const REPO: &str = "example.org/acme/app";

impl Backend {
    fn activities(&self) -> &dyn ActivityStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    /// Seeds this backend and runs `check` on it, then seeds a fresh one and runs `check`
    /// on it inside `atomic`.
    fn activity_ways(
        &self,
        seed: impl Fn(&Backend),
        check: impl Fn(&dyn RegistryStore, &dyn ActivityStore),
    ) {
        seed(self);
        check(self.registry(), self.activities());
        let fresh = self.fresh();
        seed(&fresh);
        fresh
            .atomic(|tx| {
                check(&*tx, &*tx);
                Ok(())
            })
            .unwrap();
    }

    /// Adds session `handle` of `project` on `branch`, last seen at `at`.
    fn session_in(
        &self,
        handle: &str,
        project: &str,
        branch: Option<&str>,
        steward: bool,
        at: i64,
    ) {
        let agent = Agent {
            machine: "host-a".into(),
            tool: "claude".into(),
        };
        let new = NewSession {
            roles: vec!["dev".into()],
            project: project.into(),
            branch: branch.map(str::to_string),
            ..NewSession::default()
        };
        self.registry()
            .insert_session(handle, &agent, &new, steward, at)
            .unwrap();
    }
}

fn record(repo: Option<&str>, files: &[&str], at: i64) -> Activity {
    Activity {
        tool: Some("Edit".into()),
        command: None,
        files: files.iter().map(|f| f.to_string()).collect(),
        repo: repo.map(str::to_string),
        root: Some("/w/one".into()),
        at,
    }
}

fn key<'a>(path: &'a str, a: &'a str, b: &'a str) -> CollisionKey<'a> {
    CollisionKey {
        repo: REPO,
        path,
        a,
        b,
    }
}

contract_tests! {
    set_activity_replaces_the_record_of_a_session => |s| {
        s.activity_ways(
            |s| s.session_in("audio-1", "demo", None, false, T0),
            |r, a| {
                assert_eq!(r.session("audio-1").unwrap().unwrap().activity, None);
                let first = Activity {
                    command: Some("cargo test".into()),
                    ..record(Some(REPO), &["src/b.rs", "src/a.rs"], T0 + 1)
                };
                a.set_activity("audio-1", &first).unwrap();
                assert_eq!(r.session("audio-1").unwrap().unwrap().activity, Some(first));
                let second = Activity {
                    tool: None,
                    repo: None,
                    root: None,
                    ..record(None, &[], T0 + 2)
                };
                a.set_activity("audio-1", &second).unwrap();
                assert_eq!(r.session("audio-1").unwrap().unwrap().activity, Some(second));
                a.set_activity("nobody-1", &record(Some(REPO), &[], T0)).unwrap();
                assert!(r.session("nobody-1").unwrap().is_none(), "no such session: nothing");
            },
        );
    }

    reported_edits_are_the_fresh_ones_of_live_sessions_of_the_project => |s| {
        s.activity_ways(
            |s| {
                s.session_in("kernel-1", "demo", Some("fix/a"), false, T0);
                s.session_in("audio-1", "demo", None, false, T0);
                s.session_in("norepo-1", "demo", None, false, T0);
                s.session_in("stale-1", "demo", None, false, T0);
                s.session_in("other-1", "else", None, false, T0);
                s.session_in("steward-1", "demo", None, true, T0);
                s.session_in("left-1", "demo", None, false, T0);
                s.session_in("silent-1", "demo", None, false, T0 - 100);
                let a = s.activities();
                for h in ["kernel-1", "audio-1", "other-1", "steward-1", "left-1", "silent-1"] {
                    a.set_activity(h, &record(Some(REPO), &["src/a.rs", "src/b.rs"], T0 + 1)).unwrap();
                }
                a.set_activity("norepo-1", &record(None, &["src/a.rs"], T0 + 1)).unwrap();
                a.set_activity("stale-1", &record(Some(REPO), &["src/a.rs"], T0 - 50)).unwrap();
                s.registry().end_session("left-1", T0 + 2).unwrap();
            },
            |_, a| {
                let edits = |handle: &str, branch: Option<&str>| ReportedEdits {
                    handle: handle.into(),
                    root: Some("/w/one".into()),
                    repo: Some(REPO.into()),
                    files: vec!["src/a.rs".into(), "src/b.rs".into()],
                    branch: branch.map(str::to_string),
                };
                assert_eq!(
                    a.reported_edits("demo", T0 - 10, T0 - 10).unwrap(),
                    [edits("audio-1", None), edits("kernel-1", Some("fix/a"))],
                    "by handle; not without a repository, stale, of another project, \
                     a steward, left or silent"
                );
                assert!(a.reported_edits("demo", T0 - 10, T0 + 1).unwrap().is_empty());
                assert!(a.reported_edits("demo", T0, T0 - 10).unwrap().is_empty());
            },
        );
    }

    collisions_are_recorded_renewed_and_forgotten => |s| {
        s.activity_ways(
            |_| {},
            |_, a| {
                assert_eq!(a.collision_told(&key("src/a.rs", "audio-1", "kernel-1")).unwrap(), None);
                a.record_collision(&key("src/a.rs", "audio-1", "kernel-1"), T0).unwrap();
                a.record_collision(&key("src/b.rs", "audio-1", "kernel-1"), T0 + 1).unwrap();
                assert_eq!(a.collision_told(&key("src/a.rs", "audio-1", "kernel-1")).unwrap(), Some(T0));
                assert_eq!(a.collision_told(&key("src/a.rs", "kernel-1", "audio-1")).unwrap(), None, "the pair in order");
                assert_eq!(
                    a.collision_told(&CollisionKey { repo: "example.org/acme/lib", ..key("src/a.rs", "audio-1", "kernel-1") }).unwrap(),
                    None,
                    "per repository"
                );
                a.record_collision(&key("src/a.rs", "audio-1", "kernel-1"), T0 + 10).unwrap();
                assert_eq!(a.collision_told(&key("src/a.rs", "audio-1", "kernel-1")).unwrap(), Some(T0 + 10), "renewed");
                a.forget_collisions(T0 + 1).unwrap();
                assert_eq!(a.collision_told(&key("src/b.rs", "audio-1", "kernel-1")).unwrap(), Some(T0 + 1), "kept at `before`");
                a.forget_collisions(T0 + 5).unwrap();
                assert_eq!(a.collision_told(&key("src/b.rs", "audio-1", "kernel-1")).unwrap(), None);
                assert_eq!(a.collision_told(&key("src/a.rs", "audio-1", "kernel-1")).unwrap(), Some(T0 + 10));
            },
        );
    }

    collisions_of_a_handle_are_listed_by_time_from_a_horizon => |s| {
        s.activity_ways(
            |_| {},
            |_, a| {
                assert_eq!(a.collisions_of("audio-1", T0).unwrap(), vec![]);
                a.record_collision(&key("src/b.rs", "audio-1", "kernel-1"), T0 + 2).unwrap();
                a.record_collision(&key("src/a.rs", "audio-1", "kernel-1"), T0 + 1).unwrap();
                a.record_collision(&key("src/c.rs", "kernel-1", "ui-1"), T0 + 3).unwrap();
                let told = |path: &str, a: &str, b: &str, at: i64| ToldCollision {
                    repo: REPO.into(),
                    path: path.into(),
                    a: a.into(),
                    b: b.into(),
                    at,
                };
                assert_eq!(
                    a.collisions_of("kernel-1", T0).unwrap(),
                    vec![
                        told("src/a.rs", "audio-1", "kernel-1", T0 + 1),
                        told("src/b.rs", "audio-1", "kernel-1", T0 + 2),
                        told("src/c.rs", "kernel-1", "ui-1", T0 + 3),
                    ],
                    "either side of the pair, oldest first"
                );
                assert_eq!(
                    a.collisions_of("audio-1", T0 + 2).unwrap(),
                    vec![told("src/b.rs", "audio-1", "kernel-1", T0 + 2)],
                    "from the horizon on"
                );
                assert_eq!(a.collisions_of("other-1", T0).unwrap(), vec![]);
            },
        );
    }

    introductions_are_recorded_per_pair_and_head_and_forgotten => |s| {
        s.activity_ways(
            |_| {},
            |_, a| {
                let head = "0123456789abcdef";
                assert_eq!(a.introduction_told("audio-1", "kernel-1", head).unwrap(), None);
                a.record_introduction("audio-1", "kernel-1", head, T0).unwrap();
                a.record_introduction("audio-1", "kernel-1", "fedcba", T0 + 1).unwrap();
                assert_eq!(a.introduction_told("audio-1", "kernel-1", head).unwrap(), Some(T0));
                assert_eq!(a.introduction_told("kernel-1", "audio-1", head).unwrap(), None, "the pair in order");
                assert_eq!(a.introduction_told("audio-1", "ui-1", head).unwrap(), None, "per pair");
                a.record_introduction("audio-1", "kernel-1", head, T0 + 10).unwrap();
                assert_eq!(a.introduction_told("audio-1", "kernel-1", head).unwrap(), Some(T0 + 10), "renewed");
                assert_eq!(a.collisions_of("audio-1", T0).unwrap(), vec![], "not a collision");
                a.forget_introductions(T0 + 1).unwrap();
                assert_eq!(a.introduction_told("audio-1", "kernel-1", "fedcba").unwrap(), Some(T0 + 1), "kept at `before`");
                a.forget_introductions(T0 + 5).unwrap();
                assert_eq!(a.introduction_told("audio-1", "kernel-1", "fedcba").unwrap(), None);
                assert_eq!(a.introduction_told("audio-1", "kernel-1", head).unwrap(), Some(T0 + 10));
            },
        );
    }

    a_collision_inside_a_failed_atomic_leaves_nothing => |s| {
        let err = s
            .atomic(|tx| {
                tx.record_collision(&key("src/a.rs", "audio-1", "kernel-1"), T0)?;
                Err::<(), _>(StoreError::NoSuchTopic)
            })
            .unwrap_err();
        assert!(matches!(err, StoreError::NoSuchTopic));
        assert_eq!(
            s.activities().collision_told(&key("src/a.rs", "audio-1", "kernel-1")).unwrap(),
            None,
            "rolled back"
        );
    }
}

/// ADR 0004: every trait method has a contract test.
#[test]
fn every_activity_store_method_has_a_contract_test() {
    let source = include_str!("../activity.rs");
    let start = source.find("pub trait ActivityStore").unwrap();
    let body = &source[start..start + source[start..].find("\n}").unwrap()];
    let declared: Vec<&str> = body
        .lines()
        .filter_map(|l| l.trim().strip_prefix("fn "))
        .map(|l| &l[..l.find(['(', '<']).unwrap()])
        .collect();
    assert_eq!(
        declared, METHODS,
        "METHODS lists the trait's methods in order"
    );
    let tests = include_str!("activity.rs");
    let tests = &tests[tests.find("contract_tests! {").unwrap()..];
    let untested: Vec<&&str> = METHODS
        .iter()
        .filter(|m| !tests.contains(&format!(".{m}(")))
        .collect();
    assert!(untested.is_empty(), "no contract test calls {untested:?}");
}
