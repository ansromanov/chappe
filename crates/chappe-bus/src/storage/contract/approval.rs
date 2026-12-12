//! The contract of [`ApprovalStore`]. Each test seeds a backend, then runs its checks once
//! called directly and once, on a fresh backend seeded the same way, inside `atomic`.

use super::wake::T0;
use super::*;
use crate::message::{GENERAL, Kind};
use crate::messaging::{Approval, ApprovalState};
use crate::storage::approval::METHODS;
use crate::storage::{ApprovalCounts, ApprovalStore, MessageStore, NewApproval, NewRecord};

impl Backend {
    fn approvals(&self) -> &dyn ApprovalStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
        }
    }

    /// Seeds this backend and runs `check` on it, then seeds a fresh one and runs `check`
    /// on it inside `atomic`. `check` gets the ids of the cards `seed` posted.
    fn approval_ways(
        &self,
        seed: impl Fn(&dyn MessageStore) -> Vec<i64>,
        check: impl Fn(&dyn ApprovalStore, &[i64]),
    ) {
        let cards = seed(self.messages());
        check(self.approvals(), &cards);
        let fresh = self.fresh();
        let cards = seed(fresh.messages());
        fresh
            .atomic(|tx| {
                check(&*tx, &cards);
                Ok(())
            })
            .unwrap();
    }
}

/// Three cards of approval requests in `demo/general`.
fn cards(m: &dyn MessageStore) -> Vec<i64> {
    m.ensure_project("demo").unwrap();
    (0..3)
        .map(|i| {
            m.add_message(&NewRecord::plain(
                "demo",
                GENERAL,
                "audio-1",
                Kind::Approve,
                "allow",
                T0 + i,
            ))
            .unwrap()
        })
        .collect()
}

fn request<'a>(id: i64, handle: &'a str, created_at: i64, expires_at: i64) -> NewApproval<'a> {
    NewApproval {
        id,
        handle,
        project: "demo",
        action: "merge",
        target: "acme/app#7",
        head: Some("abc"),
        created_at,
        expires_at,
    }
}

contract_tests! {
    approval_counts_count_pending_and_recent_requests => |s| {
        s.approval_ways(cards, |a, c| {
            assert_eq!(a.approval_counts("audio-1", T0 - 1).unwrap(), ApprovalCounts::default());
            a.add_approval(&request(c[0], "audio-1", T0 - 100, T0 + 3600)).unwrap();
            a.add_approval(&request(c[1], "audio-1", T0, T0 + 3600)).unwrap();
            a.add_approval(&request(c[2], "kernel-1", T0, T0 + 3600)).unwrap();
            assert_eq!(a.approval_counts("audio-1", T0 - 1).unwrap(), ApprovalCounts { pending: 2, lately: 1 });
            a.set_approval_state(c[1], ApprovalState::Denied, T0 + 1).unwrap();
            assert_eq!(
                a.approval_counts("audio-1", T0 - 1).unwrap(),
                ApprovalCounts { pending: 1, lately: 1 },
                "a decided request is not pending but still counts in its hour"
            );
        });
    }

    due_approvals_are_the_pending_ones_whose_time_has_come => |s| {
        s.approval_ways(cards, |a, c| {
            a.add_approval(&request(c[0], "audio-1", T0, T0 + 10)).unwrap();
            a.add_approval(&request(c[1], "audio-1", T0, T0 + 20)).unwrap();
            a.add_approval(&request(c[2], "kernel-1", T0, T0 + 5)).unwrap();
            assert!(a.due_approvals(T0 + 4).unwrap().is_empty());
            let due = a.due_approvals(T0 + 10).unwrap();
            assert_eq!(
                due.iter().map(|a| a.id).collect::<Vec<_>>(),
                [c[0], c[2]],
                "at its time, oldest first"
            );
            let Approval { handle, project, action, target, head, state, created_at, expires_at, .. } = due[0].clone();
            assert_eq!(
                (handle.as_str(), project.as_str(), action.as_str(), target.as_str(), head.as_deref()),
                ("audio-1", "demo", "merge", "acme/app#7", Some("abc"))
            );
            assert_eq!((state, created_at, expires_at), (ApprovalState::Pending, T0, T0 + 10));
            a.set_approval_state(c[0], ApprovalState::Expired, T0 + 10).unwrap();
            assert_eq!(a.due_approvals(T0 + 30).unwrap().iter().map(|a| a.id).collect::<Vec<_>>(), [c[1], c[2]]);
        });
    }

    a_request_inside_a_failed_atomic_leaves_nothing => |s| {
        let c = cards(s.messages());
        let err = s
            .atomic(|tx| {
                tx.add_approval(&request(c[0], "audio-1", T0, T0 + 10))?;
                Err::<(), _>(StoreError::NoSuchTopic)
            })
            .unwrap_err();
        assert!(matches!(err, StoreError::NoSuchTopic));
        assert!(s.approvals().due_approvals(T0 + 10).unwrap().is_empty(), "rolled back");
    }
}

/// ADR 0004: every trait method has a contract test.
#[test]
fn every_approval_store_method_has_a_contract_test() {
    let source = include_str!("../approval.rs");
    let start = source.find("pub trait ApprovalStore").unwrap();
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
    let tests = include_str!("approval.rs");
    let tests = &tests[tests.find("contract_tests! {").unwrap()..];
    let untested: Vec<&&str> = METHODS
        .iter()
        .filter(|m| !tests.contains(&format!(".{m}(")))
        .collect();
    assert!(untested.is_empty(), "no contract test calls {untested:?}");
}
