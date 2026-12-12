//! The contract of [`TaskStore`]. Each test runs its checks once called directly and once, on
//! a fresh backend, inside `atomic`.

use super::wake::T0;
use super::*;
use crate::storage::task::METHODS;
use crate::storage::{StoredTask, TaskStore};
use crate::tasks::facts::{ForgeState, TaskFact, TaskKind};

impl Backend {
    fn task_area(&self) -> &dyn TaskStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    /// Runs `check` on this backend, then on a fresh one inside `atomic`.
    fn task_ways(&self, check: impl Fn(&dyn TaskStore)) {
        check(self.task_area());
        self.fresh()
            .atomic(|tx| {
                check(&*tx);
                Ok(())
            })
            .unwrap();
    }
}

fn fact(forge: &str, repo: &str, number: i64, kind: TaskKind, state: ForgeState) -> TaskFact {
    TaskFact {
        forge: forge.into(),
        repo: repo.into(),
        number,
        kind,
        title: format!("Task {number}"),
        state,
        assignees: vec![],
        labels: vec![],
        closes: vec![],
    }
}

fn keys(t: &dyn TaskStore) -> Vec<(String, String, i64, TaskKind)> {
    t.tasks()
        .unwrap()
        .into_iter()
        .map(|t| (t.fact.forge, t.fact.repo, t.fact.number, t.fact.kind))
        .collect()
}

contract_tests! {
    a_task_keeps_its_last_facts_and_its_first_sighting => |s| {
        s.task_ways(|t| {
            assert_eq!(t.tasks().unwrap(), vec![]);
            let mut pull = fact("github", "acme/app", 7, TaskKind::Pull, ForgeState::Open);
            pull.title = "Fix <the> parser".into();
            pull.assignees = vec!["alice".into(), "bob".into()];
            pull.labels = vec!["bug, urgent".into(), "ui".into()];
            pull.closes = vec![3, 12];
            t.record_task(&pull, T0).unwrap();
            let mut merged = pull.clone();
            merged.state = ForgeState::Merged;
            merged.labels = vec![];
            t.record_task(&merged, T0 + 60).unwrap();
            assert_eq!(
                t.tasks().unwrap(),
                vec![StoredTask { fact: merged.clone(), first_seen: T0, updated_at: T0 + 60 }]
            );
        });
    }

    tasks_are_keyed_by_forge_repository_number_and_kind_and_sorted_so => |s| {
        s.task_ways(|t| {
            let rows = [
                ("gitea", "acme/app", 7, TaskKind::Issue),
                ("github", "acme/app", 7, TaskKind::Pull),
                ("github", "acme/app", 7, TaskKind::Issue),
                ("github", "Acme/app", 10, TaskKind::Issue),
                ("github", "acme/app", 10, TaskKind::Issue),
            ];
            for (forge, repo, number, kind) in rows {
                t.record_task(&fact(forge, repo, number, kind, ForgeState::Open), T0).unwrap();
            }
            let own = |(f, r, n, k): (&str, &str, i64, TaskKind)| (f.to_string(), r.to_string(), n, k);
            assert_eq!(
                keys(t),
                vec![
                    own(("gitea", "acme/app", 7, TaskKind::Issue)),
                    own(("github", "Acme/app", 10, TaskKind::Issue)),
                    own(("github", "acme/app", 7, TaskKind::Issue)),
                    own(("github", "acme/app", 7, TaskKind::Pull)),
                    own(("github", "acme/app", 10, TaskKind::Issue)),
                ]
            );
        });
    }

    a_task_that_left_is_forgotten => |s| {
        s.task_ways(|t| {
            t.record_task(&fact("github", "acme/app", 1, TaskKind::Issue, ForgeState::Open), T0).unwrap();
            t.record_task(&fact("github", "acme/app", 1, TaskKind::Pull, ForgeState::Open), T0).unwrap();
            t.forget_task("github", "acme/app", 1, TaskKind::Issue).unwrap();
            t.forget_task("gitea", "acme/app", 1, TaskKind::Pull).unwrap();
            assert_eq!(keys(t), vec![("github".into(), "acme/app".into(), 1, TaskKind::Pull)]);
        });
    }

    closed_tasks_are_forgotten_after_a_while_and_open_ones_stay => |s| {
        s.task_ways(|t| {
            let at = |n, state, when| {
                t.record_task(&fact("github", "acme/app", n, TaskKind::Issue, state), when).unwrap()
            };
            at(1, ForgeState::Open, T0);
            at(2, ForgeState::Closed, T0);
            at(3, ForgeState::Merged, T0);
            at(4, ForgeState::Closed, T0 + 100);
            t.forget_closed_tasks(T0 + 100).unwrap();
            let left: Vec<i64> = keys(t).into_iter().map(|k| k.2).collect();
            assert_eq!(left, vec![1, 4]);
        });
    }
}

/// ADR 0004: every trait method has a contract test.
#[test]
fn every_task_store_method_has_a_contract_test() {
    let source = include_str!("../task.rs");
    let start = source.find("pub trait TaskStore").unwrap();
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
    let tests = include_str!("task.rs");
    let tests = &tests[tests.find("contract_tests! {").unwrap()..];
    let untested: Vec<&&str> = METHODS
        .iter()
        .filter(|m| !tests.contains(&format!(".{m}(")))
        .collect();
    assert!(untested.is_empty(), "no contract test calls {untested:?}");
}
