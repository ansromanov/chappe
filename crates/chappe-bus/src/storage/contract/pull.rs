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
    pub(super) fn pulls(&self) -> &dyn PullStore {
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
            assert!(p.open_offers().unwrap().is_empty());
            p.add_offer(&new_offer(n[0], key("acme/app#7", "checks-red"), T0)).unwrap();
            p.add_offer(&new_offer(n[1], key("acme/app#8", "not-merging"), T0 + 1)).unwrap();
            let open = p.open_offers().unwrap();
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
                    meant_for: None,
                }
            );
        });
    }

    the_first_take_wins_and_later_ones_read_it => |s| {
        s.pull_ways(notices, |p, n| {
            assert!(!p.take_offer(n[0], "dev-2", T0 + 5).unwrap(), "no such offer");
            p.add_offer(&new_offer(n[0], key("acme/app#7", "checks-red"), T0)).unwrap();
            assert!(p.take_offer(n[0], "dev-2", T0 + 5).unwrap());
            assert!(!p.take_offer(n[0], "dev-1", T0 + 6).unwrap(), "the second caller loses");
            assert!(!p.take_offer(n[0], "dev-2", T0 + 7).unwrap(), "taken already, even by itself");
            let first = PullTake { handle: "dev-2".into(), at: T0 + 5 };
            assert_eq!(p.open_offers().unwrap()[0].take, Some(first));
            // Another offer is taken on its own.
            p.add_offer(&new_offer(n[1], key("acme/app#7", "review-threads"), T0)).unwrap();
            assert!(p.take_offer(n[1], "dev-1", T0 + 8).unwrap());
        });
    }

    a_take_then_a_fallback_only_the_one_for_the_silent_taker_wins => |s| {
        s.pull_ways(notices, |p, n| {
            p.add_offer(&new_offer(n[0], key("acme/app#7", "checks-red"), T0)).unwrap();
            assert!(p.take_offer(n[0], "dev-2", T0 + 5).unwrap());
            assert!(!p.mark_fell_back(n[0], None, T0 + 900).unwrap(), "taken: not unclaimed");
            assert!(!p.mark_fell_back(n[0], Some("dev-1"), T0 + 900).unwrap(), "not that taker");
            assert!(p.open_offers().unwrap()[0].fell_back_at.is_none());
            assert!(p.mark_fell_back(n[0], Some("dev-2"), T0 + 8000).unwrap(), "the taker went silent");
            assert!(!p.mark_fell_back(n[0], Some("dev-2"), T0 + 8001).unwrap(), "once");
            assert!(p.open_offers().unwrap().is_empty());
        });
    }

    a_fallback_then_a_take_the_take_is_refused => |s| {
        s.pull_ways(notices, |p, n| {
            p.add_offer(&new_offer(n[0], key("acme/app#7", "checks-red"), T0)).unwrap();
            assert!(p.mark_fell_back(n[0], None, T0 + 900).unwrap());
            assert!(!p.mark_fell_back(n[0], None, T0 + 901).unwrap(), "once");
            assert!(!p.take_offer(n[0], "dev-1", T0 + 902).unwrap(), "it went to the owner");
            let (o, _) = p.offers_of("acme/app#7", "dev-1").unwrap().remove(0);
            assert_eq!((o.fell_back_at, o.take), (Some(T0 + 900), None));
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
            assert_eq!(p.withdraw_offer(n[0], Some("dev-2")).unwrap(), 1, "dev-1 had it queued");
            assert_eq!(p.withdraw_offer(n[0], Some("dev-2")).unwrap(), 0, "once");
            assert_eq!(p.withdraw_offer(n[1], Some("dev-1")).unwrap(), 0, "the keeper keeps it");
            assert_eq!(p.withdraw_offer(n[0], None).unwrap(), 1, "no keeper: dev-2's too");
        });
        // What the queues hold afterwards.
        let b = s.fresh();
        let m = b.messages();
        let n = notices(m);
        b.pulls().withdraw_offer(n[0], Some("dev-2")).unwrap();
        let queued = |h: &str| -> Vec<i64> { m.queued(h).unwrap().iter().map(|q| q.id).collect() };
        assert_eq!(queued("dev-1"), [n[1]]);
        assert_eq!(queued("dev-2"), [n[0]]);
        // With no keeper every queued copy goes; one already read stays read.
        let b = s.fresh();
        let m = b.messages();
        let n = notices(m);
        m.mark_delivered("dev-2", &[n[0]], T0 + 5).unwrap();
        assert_eq!(b.pulls().withdraw_offer(n[0], None).unwrap(), 1, "dev-1's only");
        let queued = |h: &str| -> Vec<i64> { m.queued(h).unwrap().iter().map(|q| q.id).collect() };
        assert_eq!(queued("dev-1"), [n[1]]);
        assert!(queued("dev-2").is_empty());
        assert_eq!(m.last_delivered("dev-2").unwrap(), Some(T0 + 5), "still read");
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
        assert!(s.pulls().open_offers().unwrap().is_empty(), "rolled back");
    }
    an_open_offer_is_marked_in_the_queue_until_taken_or_fallen_back => |s| {
        let n = notices(s.messages());
        let flags = |h: &str| -> Vec<(i64, bool)> {
            s.messages().queued(h).unwrap().iter().map(|m| (m.id, m.open_offer)).collect()
        };
        assert_eq!(flags("dev-1"), [(n[0], false), (n[1], false)], "a plain notice");
        let p = s.pulls();
        p.add_offer(&new_offer(n[0], key("acme/app#7", "checks-red"), T0)).unwrap();
        p.add_offer(&new_offer(n[1], key("acme/app#8", "checks-red"), T0)).unwrap();
        assert_eq!(flags("dev-1"), [(n[0], true), (n[1], true)]);
        assert_eq!(flags("dev-2"), [(n[0], true)]);
        assert!(p.take_offer(n[0], "dev-2", T0 + 1).unwrap());
        assert!(p.mark_fell_back(n[1], None, T0 + 2).unwrap());
        assert_eq!(flags("dev-1"), [(n[0], false), (n[1], false)], "taken, fell back");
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

/// On PostgreSQL, two connections race a take and a fallback (and two takes) of one offer
/// many times, each in a transaction of its own: exactly one of each pair wins. The backend
/// holds one connection per database, so the race runs the backend's own statements on two
/// connections of the test.
#[test]
fn concurrent_transitions_on_postgres_have_exactly_one_winner() {
    use crate::storage::postgres::pull::{mark_fell_back, take_offer};
    let Some(Backend::Postgres(PgBackend { pg, db })) = Backend::new_postgres() else {
        return;
    };
    pg.ensure_project("demo").unwrap();
    let (mut one, mut two) = (db.client(), db.client());
    for round in 0..40 {
        let id = pg
            .add_message(&NewRecord::plain(
                "demo",
                GENERAL,
                "steward-1",
                Kind::Notice,
                "red",
                T0,
            ))
            .unwrap();
        let pull = format!("acme/app#{round}");
        pg.add_offer(&new_offer(id, key(&pull, "checks-red"), T0))
            .unwrap();
        let barrier = std::sync::Barrier::new(2);
        let in_tx = |c: &mut ::postgres::Client, f: &dyn Fn(&mut ::postgres::Client) -> bool| {
            c.batch_execute("BEGIN").unwrap();
            barrier.wait();
            let won = f(c);
            c.batch_execute("COMMIT").unwrap();
            won
        };
        let (a, b) = std::thread::scope(|sc| {
            let a =
                sc.spawn(|| in_tx(&mut one, &|c| take_offer(c, id, "dev-1", T0 + 900).unwrap()));
            let b = sc.spawn(|| {
                in_tx(&mut two, &|c| match round % 2 {
                    0 => mark_fell_back(c, id, None, T0 + 900).unwrap(),
                    _ => take_offer(c, id, "dev-2", T0 + 900).unwrap(),
                })
            });
            (a.join().unwrap(), b.join().unwrap())
        });
        assert!(a ^ b, "round {round}: take {a}, other {b}");
        let (o, _) = pg.offers_of(&pull, "dev-1").unwrap().remove(0);
        assert_eq!(o.take.is_some(), a || round % 2 == 1, "round {round}");
        assert_eq!(
            o.fell_back_at.is_some(),
            round % 2 == 0 && b,
            "round {round}"
        );
    }
}
