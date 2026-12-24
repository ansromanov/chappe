//! The contract of [`ForgeStore`]. Each test seeds a backend, then runs its checks once
//! called directly and once, on a fresh backend seeded the same way, inside `atomic`.

use super::wake::T0;
use super::*;
use crate::dormant::BranchPull;
use crate::forge::{Claim, Lease, LeaseKind};
use crate::registry::NewSession;
use crate::storage::forge::METHODS;
use crate::storage::{
    DueDigest, ForgeActivity, ForgeHorizon, ForgeStore, LeaseFacts, NewClaim, NewLease, StatsStore,
    WakeState,
};
use crate::store::Agent;

const REPO: &str = "acme/demo";
const DAY: i64 = 86_400;

impl Backend {
    pub(super) fn forge(&self) -> &dyn ForgeStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    /// Seeds this backend and runs `check` on it, then seeds a fresh one and runs `check`
    /// on it inside `atomic`.
    fn forge_ways(&self, seed: impl Fn(&Backend), check: impl Fn(&dyn ForgeStore)) {
        seed(self);
        check(self.forge());
        let fresh = self.fresh();
        seed(&fresh);
        fresh
            .atomic(|tx| {
                check(&*tx);
                Ok(())
            })
            .unwrap();
    }

    /// Adds session `handle` of `project` and a wake of it made at each of `wakes`.
    fn forge_session(&self, handle: &str, project: &str, wakes: &[i64]) {
        let agent = Agent {
            machine: "host-a".into(),
            tool: "claude".into(),
        };
        let new = NewSession {
            roles: vec!["dev".into()],
            project: project.into(),
            ..NewSession::default()
        };
        self.registry()
            .insert_session(handle, &agent, &new, false, T0)
            .unwrap();
        for at in wakes {
            self.wakes()
                .add_wake(handle, WakeState::Done, None, *at)
                .unwrap();
        }
    }
}

fn lease<'a>(
    issue: i64,
    comment_id: i64,
    kind: LeaseKind,
    agent: &'a str,
    until: i64,
) -> NewLease<'a> {
    NewLease {
        repo: REPO,
        issue,
        comment_id,
        title: "Resource: laptop",
        kind,
        agent,
        action: Some("reboot"),
        result: None,
        starts: None,
        until,
        created_at: T0,
    }
}

fn in_force(issue: i64, kind: LeaseKind, agent: &str, until: i64) -> Lease {
    Lease {
        repo: REPO.into(),
        issue,
        title: "Resource: laptop".into(),
        kind,
        agent: agent.into(),
        action: Some("reboot".into()),
        until,
    }
}

fn claim<'a>(comment_id: i64, agent: Option<&'a str>, branch: &'a str, at: i64) -> NewClaim<'a> {
    NewClaim {
        repo: REPO,
        issue: 9,
        comment_id,
        title: "Fix the thing",
        agent,
        worktree: Some("/w/x"),
        branch: Some(branch),
        at,
    }
}

fn held(branch: &str, merged: bool) -> Claim {
    Claim {
        repo: REPO.into(),
        issue: 9,
        title: "Fix the thing".into(),
        // Both checks look at the claim of comment 12, by codex@b at T0.
        agent: Some("codex@b".into()),
        worktree: Some("/w/x".into()),
        branch: Some(branch.into()),
        merged,
        at: T0,
    }
}

fn branches(f: &dyn ForgeStore) -> Vec<(String, bool)> {
    f.open_claims()
        .unwrap()
        .into_iter()
        .map(|c| (c.branch.unwrap_or_default(), c.merged))
        .collect()
}

const FAR: ForgeHorizon = ForgeHorizon {
    deliveries: 0,
    leases: 0,
    activity: 0,
};

contract_tests! {
    a_delivery_is_new_once_until_it_is_forgotten => |s| {
        s.forge_ways(
            |_| {},
            |f| {
                assert!(f.note_delivery("d1", T0).unwrap());
                assert!(!f.note_delivery("d1", T0 + 5).unwrap(), "redelivered");
                assert!(f.note_delivery("d2", T0 + 10).unwrap());
                f.forget_forge_before(&ForgeHorizon { deliveries: T0 + 10, ..FAR }).unwrap();
                assert!(f.note_delivery("d1", T0 + 20).unwrap(), "forgotten: new again");
                assert!(!f.note_delivery("d2", T0 + 20).unwrap(), "kept at the horizon");
            },
        );
    }

    leases_in_force_are_the_last_record_of_each_agent => |s| {
        s.forge_ways(
            |_| {},
            |f| {
                assert!(f.leases_in_force(T0).unwrap().is_empty());
                f.record_lease(&lease(480, 1, LeaseKind::Exclusive, "claude@a", T0 + 300)).unwrap();
                f.record_lease(&lease(481, 2, LeaseKind::Using, "codex@b", T0 + 100)).unwrap();
                f.record_lease(&lease(482, 3, LeaseKind::Using, "claude@a", T0 + 200)).unwrap();
                f.record_lease(&lease(482, 4, LeaseKind::Released, "claude@a", T0 + 900)).unwrap();
                f.record_lease(&lease(483, 5, LeaseKind::Using, "claude@a", T0 - 1)).unwrap();
                assert_eq!(
                    f.leases_in_force(T0).unwrap(),
                    [
                        in_force(481, LeaseKind::Using, "codex@b", T0 + 100),
                        in_force(480, LeaseKind::Exclusive, "claude@a", T0 + 300),
                    ],
                    "by until; not released, not run out"
                );
                assert_eq!(f.leases_in_force(T0 + 100).unwrap().len(), 1, "until is exclusive");
                // An edit replaces the record but not its issue.
                let edited = NewLease { issue: 999, title: "Laptop", action: None, ..lease(481, 2, LeaseKind::Exclusive, "codex@b", T0 + 400) };
                f.record_lease(&edited).unwrap();
                let got = f.leases_in_force(T0).unwrap();
                assert_eq!(
                    got[1],
                    Lease { title: "Laptop".into(), action: None, ..in_force(481, LeaseKind::Exclusive, "codex@b", T0 + 400) }
                );
                f.forget_comment(REPO, 1).unwrap();
                f.forget_comment("acme/other", 2).unwrap();
                assert_eq!(f.leases_in_force(T0).unwrap().len(), 1, "per repository and comment");
                f.forget_forge_before(&ForgeHorizon { leases: T0 + 401, ..FAR }).unwrap();
                assert!(f.leases_in_force(T0).unwrap().is_empty(), "run out before the horizon");
            },
        );
    }

    lease_facts_say_what_was_seen_and_held_before => |s| {
        s.forge_ways(
            |s| {
                let f = s.forge();
                f.record_lease(&lease(480, 10, LeaseKind::Using, "claude@a", T0)).unwrap();
                f.record_lease(&lease(480, 20, LeaseKind::Exclusive, "claude@a", T0)).unwrap();
                f.record_lease(&lease(480, 25, LeaseKind::Using, "codex@b", T0)).unwrap();
                f.record_lease(&lease(481, 26, LeaseKind::Using, "claude@a", T0)).unwrap();
            },
            |f| {
                assert_eq!(
                    f.lease_facts(REPO, 480, "claude@a", 30).unwrap(),
                    LeaseFacts { seen: false, before: Some(LeaseKind::Exclusive) },
                    "the latest earlier record of the agent in the issue"
                );
                assert_eq!(
                    f.lease_facts(REPO, 480, "claude@a", 20).unwrap(),
                    LeaseFacts { seen: true, before: Some(LeaseKind::Using) }
                );
                assert_eq!(f.lease_facts(REPO, 480, "claude@a", 10).unwrap(), LeaseFacts { seen: true, before: None });
                assert_eq!(f.lease_facts(REPO, 482, "claude@a", 40).unwrap(), LeaseFacts::default());
                assert_eq!(f.lease_facts("acme/other", 480, "claude@a", 20).unwrap(), LeaseFacts::default());
            },
        );
    }

    a_branch_pull_follows_its_events => |s| {
        s.forge_ways(
            |_| {},
            |f| {
                assert_eq!(f.branch_pull("demo", "fix/a").unwrap(), None);
                // Checks of a branch without a known pull request say nothing.
                f.note_branch_checks("demo", "fix/a", true).unwrap();
                assert_eq!(f.branch_pull("demo", "fix/a").unwrap(), None);
                f.note_branch_pull("demo", "fix/a", true, T0).unwrap();
                assert_eq!(
                    f.branch_pull("demo", "fix/a").unwrap(),
                    Some(BranchPull { open: true, green: false }),
                    "an opened pull request is not green until a run says so"
                );
                f.note_branch_checks("demo", "fix/a", true).unwrap();
                f.note_branch_pull("demo", "fix/a", true, T0 + 1).unwrap();
                assert_eq!(
                    f.branch_pull("demo", "fix/a").unwrap(),
                    Some(BranchPull { open: true, green: true }),
                    "another open event keeps what the checks said"
                );
                f.note_branch_pull("demo", "fix/a", false, T0 + 2).unwrap();
                assert_eq!(
                    f.branch_pull("demo", "fix/a").unwrap(),
                    Some(BranchPull { open: false, green: true })
                );
                assert_eq!(f.branch_pull("other", "fix/a").unwrap(), None, "per project");
                // What is old enough is forgotten with the other ledgers.
                let horizon = ForgeHorizon { deliveries: 0, leases: 0, activity: T0 + 3 };
                f.forget_forge_before(&horizon).unwrap();
                assert_eq!(f.branch_pull("demo", "fix/a").unwrap(), None);
            },
        );
    }

    claims_are_held_released_merged_and_forgotten => |s| {
        s.forge_ways(
            |_| {},
            |f| {
                f.record_claim(&claim(11, Some("claude@a"), "fix/a", T0 + 1)).unwrap();
                f.record_claim(&claim(10, None, "fix/b", T0 + 1)).unwrap();
                f.record_claim(&claim(12, Some("codex@b"), "fix/c", T0)).unwrap();
                assert_eq!(f.open_claims().unwrap()[0], held("fix/c", false), "oldest first");
                assert_eq!(
                    branches(f),
                    [("fix/c".into(), false), ("fix/b".into(), false), ("fix/a".into(), false)],
                    "then by comment"
                );
                // An edit replaces the fields but keeps when it was made.
                f.record_claim(&claim(12, Some("codex@b"), "fix/d", T0 + 50)).unwrap();
                assert_eq!(branches(f)[0], ("fix/d".into(), false));
                assert_eq!(f.mark_branch_merged(REPO, "fix/d").unwrap(), 1);
                assert_eq!(f.mark_branch_merged(REPO, "fix/d").unwrap(), 0, "only held ones");
                assert_eq!(f.mark_branch_merged("acme/other", "fix/a").unwrap(), 0);
                assert_eq!(f.open_claims().unwrap()[0], held("fix/d", true));
                // Releasing by another agent leaves its claim but frees the unnamed one.
                f.release_claims(REPO, 9, Some("someone@c")).unwrap();
                assert_eq!(branches(f), [("fix/d".into(), true), ("fix/a".into(), false)]);
                f.release_claims(REPO, 8, None).unwrap();
                f.release_claims("acme/other", 9, None).unwrap();
                assert_eq!(branches(f).len(), 2, "per repository and issue");
                f.release_claims(REPO, 9, Some("claude@a")).unwrap();
                assert_eq!(branches(f), [("fix/d".into(), true)], "a merged claim is not released");
                f.record_claim(&claim(13, None, "fix/e", T0 + 2)).unwrap();
                f.release_claims(REPO, 9, None).unwrap();
                assert_eq!(branches(f), [("fix/d".into(), true)], "no agent: all held");
                f.forget_comment(REPO, 12).unwrap();
                assert!(f.open_claims().unwrap().is_empty());
                f.record_claim(&claim(14, None, "fix/f", T0 + 3)).unwrap();
                f.record_claim(&claim(15, None, "fix/g", T0 + 4)).unwrap();
                f.forget_forge_before(&ForgeHorizon { leases: T0 + 4, ..FAR }).unwrap();
                assert_eq!(branches(f), [("fix/g".into(), false)], "made before the horizon");
            },
        );
    }

    the_state_of_main_is_kept_per_workflow => |s| {
        s.forge_ways(
            |_| {},
            |f| {
                assert!(f.red_workflows(REPO).unwrap().is_empty());
                f.set_main_state(REPO, "test", true, T0).unwrap();
                f.set_main_state(REPO, "build", true, T0).unwrap();
                f.set_main_state(REPO, "lint", false, T0).unwrap();
                f.set_main_state("acme/other", "test", true, T0).unwrap();
                assert_eq!(f.red_workflows(REPO).unwrap(), ["build", "test"], "by name");
                f.set_main_state(REPO, "test", false, T0 + 1).unwrap();
                assert_eq!(f.red_workflows(REPO).unwrap(), ["build"]);
            },
        );
    }

    digests_are_due_for_finished_days_with_activity => |s| {
        let day = T0 / DAY;
        s.forge_ways(
            |s| {
                let f = s.forge();
                let at = day * DAY + 100;
                f.count_activity(ForgeActivity::Merged, REPO, "572", "demo", at).unwrap();
                f.count_activity(ForgeActivity::Merged, REPO, "1000", "demo", at).unwrap();
                f.count_activity(ForgeActivity::Merged, REPO, "571", "demo", at).unwrap();
                f.count_activity(ForgeActivity::Merged, REPO, "571", "demo", at + DAY).unwrap();
                f.count_activity(ForgeActivity::Claimed, REPO, "10", "demo", at).unwrap();
                f.count_activity(ForgeActivity::Claimed, REPO, "11", "demo", at).unwrap();
                f.count_activity(ForgeActivity::Claimed, "acme/core", "12", "core", at).unwrap();
                f.count_activity(ForgeActivity::Merged, REPO, "573", "demo", at - DAY).unwrap();
                f.count_activity(ForgeActivity::Merged, REPO, "574", "demo", at - 9 * DAY).unwrap();
                f.count_activity(ForgeActivity::Merged, REPO, "575", "demo", at + DAY).unwrap();
            },
            |f| {
                let due = |project: &str, day: i64, merged: &[&str], claimed: usize| DueDigest {
                    project: project.into(),
                    day,
                    merged: merged.iter().map(|r| r.to_string()).collect(),
                    claimed,
                };
                assert_eq!(
                    f.due_digests(day + 1, day - 7).unwrap(),
                    [
                        due("demo", day - 1, &["573"], 0),
                        due("core", day, &[], 1),
                        due("demo", day, &["571", "572", "1000"], 2),
                    ],
                    "by day and project; references by number; a reference counted once"
                );
                f.record_digest("demo", day).unwrap();
                assert_eq!(f.due_digests(day + 1, day).unwrap(), [due("core", day, &[], 1)]);
                assert!(f.due_digests(day, day).unwrap().is_empty(), "not today");
            },
        );
    }

    activity_counts_are_merged_and_wakes_by_project => |s| {
        s.forge_ways(
            |s| {
                let f = s.forge();
                f.count_activity(ForgeActivity::Merged, REPO, "1", "demo", T0 + 1).unwrap();
                f.count_activity(ForgeActivity::Merged, REPO, "2", "demo", T0 + 2).unwrap();
                f.count_activity(ForgeActivity::Merged, REPO, "3", "demo", T0).unwrap();
                f.count_activity(ForgeActivity::Claimed, REPO, "4", "demo", T0 + 1).unwrap();
                f.count_activity(ForgeActivity::Merged, "acme/core", "5", "core", T0 + 1).unwrap();
                s.forge_session("audio-1", "demo", &[T0 + 1, T0]);
                s.forge_session("lab-1", "lab", &[T0 + 3]);
            },
            |f| {
                let counts = f.activity_counts(T0).unwrap();
                assert_eq!(counts.len(), 3);
                assert_eq!(counts["demo"], (2, 1), "after `since`; claims not counted");
                assert_eq!(counts["core"], (1, 0));
                assert_eq!(counts["lab"], (0, 1));
                f.forget_forge_before(&ForgeHorizon { activity: T0 + 2, ..FAR }).unwrap();
                assert_eq!(f.activity_counts(T0).unwrap()["demo"], (1, 1), "activity forgotten");
            },
        );
    }

    webhook_last_is_the_newest_delivery_of_a_repository_and_stays => |s| {
        let check = |f: &dyn ForgeStore| {
            assert_eq!(f.webhook_last("acme/app").unwrap(), None);
            f.log_webhook("gitea", "Acme/App", "comment", "accepted", T0).unwrap();
            f.log_webhook("gitea", "acme/other", "comment", "accepted", T0 + crate::stats::KEEP_LOGS_SECS * 2).unwrap();
            assert_eq!(f.webhook_last("acme/app").unwrap(), Some(T0), "older than a month, but the newest");
        };
        check(s.forge());
        s.fresh()
            .atomic(|tx| {
                check(&*tx);
                Ok(())
            })
            .unwrap();
    }

    log_webhook_keeps_a_month_of_deliveries => |s| {
        let check = |f: &dyn ForgeStore, st: &dyn StatsStore| {
            f.log_webhook("gitea", REPO, "comment", "accepted", T0).unwrap();
            f.log_webhook("gitea", REPO, "merged", "error", T0 + 1).unwrap();
            let later = T0 + crate::stats::KEEP_LOGS_SECS + 1;
            f.log_webhook("github", "?", "unknown", "bad_signature", later).unwrap();
            let mut seen: Vec<_> = st
                .traffic_since(0)
                .unwrap()
                .webhooks
                .into_iter()
                .map(|w| (w.repo, w.forge, w.last_at, w.ok, w.failed))
                .collect();
            seen.sort();
            assert_eq!(
                seen,
                [("?".to_string(), "github".to_string(), later, 0, 1), (REPO.to_string(), "gitea".to_string(), T0 + 1, 0, 1)],
                "a delivery older than the month is gone when the next one is kept"
            );
        };
        check(s.forge(), s.stats());
        s.fresh()
            .atomic(|tx| {
                check(&*tx, &*tx);
                Ok(())
            })
            .unwrap();
    }

    forge_writes_inside_a_failed_atomic_leave_nothing => |s| {
        let err = s
            .atomic(|tx| {
                tx.note_delivery("d1", T0)?;
                tx.record_lease(&lease(480, 1, LeaseKind::Using, "claude@a", T0 + 10))?;
                tx.record_claim(&claim(2, None, "fix/a", T0))?;
                tx.count_activity(ForgeActivity::Merged, REPO, "1", "demo", T0)?;
                tx.set_main_state(REPO, "test", true, T0)?;
                tx.record_digest("demo", T0 / DAY - 1)?;
                Err::<(), _>(StoreError::NoSuchTopic)
            })
            .unwrap_err();
        assert!(matches!(err, StoreError::NoSuchTopic));
        let f = s.forge();
        assert!(f.note_delivery("d1", T0).unwrap(), "rolled back");
        assert!(f.leases_in_force(T0).unwrap().is_empty());
        assert!(f.open_claims().unwrap().is_empty());
        assert!(f.activity_counts(0).unwrap().is_empty());
        assert!(f.red_workflows(REPO).unwrap().is_empty());
        assert!(f.due_digests(T0 / DAY + 1, 0).unwrap().is_empty());
    }
}

/// ADR 0004: every trait method has a contract test.
#[test]
fn every_forge_store_method_has_a_contract_test() {
    let source = include_str!("../forge.rs");
    let start = source.find("pub trait ForgeStore").unwrap();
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
    let tests = include_str!("forge.rs");
    let tests = &tests[tests.find("contract_tests! {").unwrap()..];
    let untested: Vec<&&str> = METHODS
        .iter()
        .filter(|m| !tests.contains(&format!(".{m}(")))
        .collect();
    assert!(untested.is_empty(), "no contract test calls {untested:?}");
}
