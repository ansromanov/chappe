//! The contract of [`PullStore`]. Each test seeds a backend, then runs its checks once called
//! directly and once, on a fresh backend seeded the same way, inside `atomic`.

use super::wake::T0;
use super::*;
use crate::message::{GENERAL, Kind};
use crate::storage::pull::METHODS;
use crate::storage::{
    MessageStore, NewOffer, NewRecord, Offer, PullStore, PullTake, StewardNotice,
};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

impl Backend {
    fn pulls(&self) -> &dyn PullStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    /// Seeds this backend and runs `check` on it, then seeds a fresh one and runs `check`
    /// on it inside `atomic`. `check` gets the ids of the notices `seed` posted.
    fn pull_ways(
        &self,
        seed: impl Fn(&dyn MessageStore) -> Vec<i64>,
        check: impl Fn(&dyn PullStore, &[i64]),
    ) {
        let ids = seed(self.messages());
        check(self.pulls(), &ids);
        let fresh = self.fresh();
        let ids = seed(fresh.messages());
        fresh
            .atomic(|tx| {
                check(&*tx, &ids);
                Ok(())
            })
            .unwrap();
    }
}

/// Two notices of a steward in `demo/general`: the first queued for `dev-1` and `dev-2`, the
/// second for `dev-1` only.
fn notices(m: &dyn MessageStore) -> Vec<i64> {
    m.ensure_project("demo").unwrap();
    let ids: Vec<i64> = (0..2)
        .map(|i| {
            m.add_message(&NewRecord::plain(
                "demo",
                GENERAL,
                "steward-1",
                Kind::Notice,
                "a check is red",
                T0 + i,
            ))
            .unwrap()
        })
        .collect();
    m.queue_message(ids[0], &["dev-1".into(), "dev-2".into()])
        .unwrap();
    m.queue_message(ids[1], &["dev-1".into()]).unwrap();
    ids
}

fn key<'a>(pull: &'a str, reason: &'a str) -> StewardNotice<'a> {
    StewardNotice {
        agent: "lineworker@ci",
        pull,
        head: HEAD,
        reason,
    }
}

fn new_offer<'a>(id: i64, notice: StewardNotice<'a>, at: i64) -> NewOffer<'a> {
    NewOffer {
        message_id: id,
        notice,
        project: "demo",
        topic: GENERAL,
        sender: "steward-1",
        text: "a check is red\nMeant for: branch:demo/feat/x, where nobody works now",
        at,
    }
}

fn ids(offers: &[Offer]) -> Vec<i64> {
    offers.iter().map(|o| o.message_id).collect()
}

contract_tests! {
    offers_are_stored_read_back_and_listed_while_open => |s| {
        s.pull_ways(notices, |p, n| {
            assert!(p.open_offers(T0 - 1).unwrap().is_empty());
            p.add_offer(&new_offer(n[0], key("acme/app#7", "checks-red"), T0)).unwrap();
            p.add_offer(&new_offer(n[1], key("acme/app#8", "not-merging"), T0 + 1)).unwrap();
            let open = p.open_offers(T0 - 1).unwrap();
            assert_eq!(ids(&open), [n[0], n[1]], "oldest first");
            assert_eq!(
                open[0],
                Offer {
                    message_id: n[0],
                    agent: "lineworker@ci".into(),
                    pull: "acme/app#7".into(),
                    head: HEAD.into(),
                    reason: "checks-red".into(),
                    project: "demo".into(),
                    topic: GENERAL.into(),
                    sender: "steward-1".into(),
                    text: "a check is red\nMeant for: branch:demo/feat/x, where nobody works now".into(),
                    at: T0,
                    fell_back_at: None,
                    take: None,
                }
            );
            assert_eq!(ids(&p.open_offers(T0).unwrap()), [n[1]], "sent after `since` only");
        });
    }

    the_first_take_wins_and_later_ones_read_it => |s| {
        s.pull_ways(notices, |p, n| {
            let k = key("acme/app#7", "checks-red");
            p.add_offer(&new_offer(n[0], k, T0)).unwrap();
            let first = PullTake { handle: "dev-2".into(), at: T0 + 5 };
            assert_eq!(p.take_offer(&k, "dev-2", T0 + 5).unwrap(), first);
            assert_eq!(p.take_offer(&k, "dev-1", T0 + 6).unwrap(), first, "the second caller loses");
            assert_eq!(p.take_offer(&k, "dev-2", T0 + 7).unwrap(), first, "taking again changes nothing");
            assert_eq!(p.open_offers(T0 - 1).unwrap()[0].take, Some(first));
            // Another key is another notice.
            let other = key("acme/app#7", "review-threads");
            assert_eq!(p.take_offer(&other, "dev-1", T0 + 8).unwrap().handle, "dev-1");
        });
    }

    offers_of_a_pull_say_whether_each_was_queued_for_the_session => |s| {
        s.pull_ways(notices, |p, n| {
            assert!(p.offers_of("acme/app#7", "dev-1").unwrap().is_empty());
            p.add_offer(&new_offer(n[0], key("acme/app#7", "checks-red"), T0)).unwrap();
            p.add_offer(&new_offer(n[1], key("acme/app#7", "review-threads"), T0 + 1)).unwrap();
            let mine = |handle: &str| -> Vec<(i64, bool)> {
                p.offers_of("acme/app#7", handle)
                    .unwrap()
                    .into_iter()
                    .map(|(o, queued)| (o.message_id, queued))
                    .collect()
            };
            assert_eq!(mine("dev-1"), [(n[0], true), (n[1], true)]);
            assert_eq!(mine("dev-2"), [(n[0], true), (n[1], false)]);
            assert_eq!(mine("ops-1"), [(n[0], false), (n[1], false)]);
            assert!(p.offers_of("acme/app#8", "dev-1").unwrap().is_empty());
        });
    }

    a_withdrawn_offer_leaves_the_queues_of_the_others => |s| {
        s.pull_ways(notices, |p, n| {
            assert_eq!(p.withdraw_offer(n[0], "dev-2").unwrap(), 1, "dev-1 had it queued");
            assert_eq!(p.withdraw_offer(n[0], "dev-2").unwrap(), 0, "once");
            assert_eq!(p.withdraw_offer(n[1], "dev-1").unwrap(), 0, "the keeper keeps it");
        });
        // What the queues hold afterwards.
        let b = s.fresh();
        let m = b.messages();
        let n = notices(m);
        b.pulls().withdraw_offer(n[0], "dev-2").unwrap();
        let queued = |h: &str| -> Vec<i64> { m.queued(h).unwrap().iter().map(|q| q.id).collect() };
        assert_eq!(queued("dev-1"), [n[1]]);
        assert_eq!(queued("dev-2"), [n[0]]);
    }

    an_offer_falls_back_once => |s| {
        s.pull_ways(notices, |p, n| {
            assert!(!p.mark_fell_back(n[0], T0 + 900).unwrap(), "no such offer");
            p.add_offer(&new_offer(n[0], key("acme/app#7", "checks-red"), T0)).unwrap();
            assert!(p.mark_fell_back(n[0], T0 + 900).unwrap());
            assert!(!p.mark_fell_back(n[0], T0 + 1000).unwrap(), "once");
            assert!(p.open_offers(T0 - 1).unwrap().is_empty(), "no longer open");
            let (o, _) = p.offers_of("acme/app#7", "dev-1").unwrap().remove(0);
            assert_eq!(o.fell_back_at, Some(T0 + 900));
        });
    }

    an_offer_inside_a_failed_atomic_leaves_nothing => |s| {
        let n = notices(s.messages());
        let err = s
            .atomic(|tx| {
                tx.add_offer(&new_offer(n[0], key("acme/app#7", "checks-red"), T0))?;
                Err::<(), _>(StoreError::NoSuchTopic)
            })
            .unwrap_err();
        assert!(matches!(err, StoreError::NoSuchTopic));
        assert!(s.pulls().open_offers(T0 - 1).unwrap().is_empty(), "rolled back");
    }
}

/// ADR 0004: every trait method has a contract test.
#[test]
fn every_pull_store_method_has_a_contract_test() {
    let source = include_str!("../pull.rs");
    let start = source.find("pub trait PullStore").unwrap();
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
    let tests = include_str!("pull.rs");
    let tests = &tests[tests.find("contract_tests! {").unwrap()..];
    let untested: Vec<&&str> = METHODS
        .iter()
        .filter(|m| !tests.contains(&format!(".{m}(")))
        .collect();
    assert!(untested.is_empty(), "no contract test calls {untested:?}");
}
