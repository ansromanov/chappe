use super::*;

const CUT: i64 = 1000;

fn row(id: i64, created_at: i64) -> PruneRow {
    PruneRow {
        id,
        created_at,
        open: false,
        pinned: false,
        answers: None,
        reply_to: None,
        pulled: false,
    }
}

#[test]
fn only_what_is_older_than_the_cutoff_goes_highest_first() {
    let rows = [row(1, 10), row(2, 999), row(3, 1000), row(4, 5000)];
    assert_eq!(expired(&rows, CUT), [2, 1], "the cutoff itself stays");
    assert_eq!(expired(&[], CUT), Vec::<i64>::new());
}

#[test]
fn what_someone_waits_on_stays() {
    let open = PruneRow {
        open: true,
        ..row(1, 10)
    };
    let pinned = PruneRow {
        pinned: true,
        ..row(2, 10)
    };
    assert_eq!(expired(&[open, pinned, row(3, 10)], CUT), [3]);
}

#[test]
fn a_message_that_stays_keeps_what_it_refers_to() {
    // 3 answers 1 and is open; 4 replies to 2 and is pinned: both targets stay with them.
    let rows = [
        row(1, 10),
        row(2, 20),
        PruneRow {
            open: true,
            answers: Some(1),
            ..row(3, 30)
        },
        PruneRow {
            pinned: true,
            reply_to: Some(2),
            ..row(4, 40)
        },
        row(5, 50),
    ];
    assert_eq!(expired(&rows, CUT), [5]);
}

#[test]
fn references_are_followed_through_a_chain() {
    // 3 stays (open); it replies to 2, which answers 1: all three stay.
    let rows = [
        row(1, 10),
        PruneRow {
            answers: Some(1),
            ..row(2, 20)
        },
        PruneRow {
            open: true,
            reply_to: Some(2),
            ..row(3, 30)
        },
    ];
    assert!(expired(&rows, CUT).is_empty());
}

#[test]
fn an_answer_stays_with_the_ask_that_stays() {
    // 1 is an ask pinned by a newer reply; 2 answers it: deleting 2 would leave 1 unanswered.
    let rows = [
        PruneRow {
            pinned: true,
            ..row(1, 10)
        },
        PruneRow {
            answers: Some(1),
            ..row(2, 20)
        },
        row(3, 30),
    ];
    assert_eq!(expired(&rows, CUT), [3]);
}

#[test]
fn what_stays_pulls_in_both_directions_until_nothing_is_added() {
    // 4 is open and answers 3; 3 is pinned... 2 replies to nothing but answers 1; 1 is
    // referred to by 3 (reply_to): 4 keeps 3, 3 keeps 1 (reply_to), 1 keeps its answer 2.
    let rows = [
        row(1, 10),
        PruneRow {
            answers: Some(1),
            ..row(2, 20)
        },
        PruneRow {
            reply_to: Some(1),
            ..row(3, 30)
        },
        PruneRow {
            open: true,
            reply_to: Some(3),
            ..row(4, 40)
        },
        row(5, 50),
    ];
    assert_eq!(expired(&rows, CUT), [5]);
}

#[test]
fn a_reference_between_deleted_messages_deletes_the_newer_first() {
    let rows = [
        row(1, 10),
        PruneRow {
            answers: Some(1),
            ..row(2, 20)
        },
    ];
    assert_eq!(expired(&rows, CUT), [2, 1]);
}

mod store {
    use super::super::*;
    use crate::message::{GENERAL, Kind};
    use crate::storage::NewRecord;

    const T0: i64 = 1_800_000_000;
    const HOUR: i64 = 3_600;

    /// Three lines at T0, T0 + 1 h and T0 + 50 h.
    fn store() -> Store {
        let s = Store::open_in_memory().unwrap();
        s.ensure_projects(&["all".into(), "demo".into()]).unwrap();
        for at in [T0, T0 + HOUR, T0 + 50 * HOUR] {
            s.atomic(|tx| {
                tx.add_message(&NewRecord::plain(
                    "demo",
                    GENERAL,
                    "forge",
                    Kind::Notice,
                    "x",
                    at,
                ))
            })
            .unwrap();
        }
        s
    }

    fn total(s: &Store, now: i64) -> i64 {
        s.stats(now)
            .unwrap()
            .week
            .messages
            .iter()
            .map(|m| m.count)
            .sum()
    }

    #[test]
    fn messages_older_than_the_retention_go_and_the_numbers_stay() {
        let s = store();
        let now = T0 + 51 * HOUR;
        assert_eq!(s.prune_messages(now, 48 * HOUR).unwrap().deleted, 2);
        assert_eq!(total(&s, now), 3, "the week still counts the deleted lines");
        assert_eq!(s.prune_messages(now, 48 * HOUR).unwrap().deleted, 0, "once");
    }

    #[test]
    fn a_retention_of_zero_deletes_nothing() {
        let s = store();
        assert_eq!(
            s.prune_messages(T0 + 500 * HOUR, 0).unwrap(),
            Pruned::default()
        );
    }

    #[test]
    fn the_command_prunes_by_the_retention_or_everything_with_all() {
        let s = store();
        let now = T0 + 51 * HOUR;
        assert_eq!(
            run(&[], &s, 48 * HOUR, now).unwrap(),
            "deleted 2 message(s)\n"
        );
        assert_eq!(
            run(&["--all"], &s, 48 * HOUR, now).unwrap(),
            "deleted 1 message(s)\n"
        );
        assert_eq!(total(&s, now), 3);
    }

    #[test]
    fn the_command_without_a_retention_says_so_and_refuses_unknown_arguments() {
        let s = store();
        let out = run(&[], &s, 0, T0 + 500 * HOUR).unwrap();
        assert!(out.contains("retention is off"), "{out}");
        assert_eq!(
            s.prune_messages(T0 + 500 * HOUR, 48 * HOUR)
                .unwrap()
                .deleted,
            3,
            "still all there"
        );
        let err = run(&["--force"], &s, 48 * HOUR, T0).unwrap_err();
        assert!(err.contains("chappe-bus prune"), "{err}");
    }
}

mod batches {
    use super::super::*;
    use crate::message::{GENERAL, Kind};
    use crate::storage::NewRecord;

    const T0: i64 = 1_800_000_000;

    /// Asks with answers, notices, replies and one open ask, so batches split in awkward places.
    fn store() -> Store {
        let s = Store::open_in_memory().unwrap();
        s.ensure_projects(&["all".into(), "demo".into()]).unwrap();
        s.atomic(|tx| {
            let mut root = None;
            for i in 0..12 {
                let at = T0 + i * 10;
                let mut ask = NewRecord::plain("demo", GENERAL, "a-1", Kind::Ask, "x", at);
                ask.reply_by = Some(at + 5);
                ask.to_handle = Some("b-1");
                let ask_id = tx.add_message(&ask)?;
                if i % 2 == 0 {
                    let mut ans =
                        NewRecord::plain("demo", GENERAL, "b-1", Kind::Answer, "x", at + 1);
                    ans.answers = Some(ask_id);
                    tx.add_message(&ans)?;
                }
                let mut note =
                    NewRecord::plain("demo", GENERAL, "forge", Kind::Notice, "x", at + 2);
                note.reply_to = root;
                let id = tx.add_message(&note)?;
                root = root.or(Some(id));
            }
            let mut open = NewRecord::plain("demo", GENERAL, "a-1", Kind::Ask, "x", T0 + 200);
            open.reply_by = Some(T0 + 99_999);
            tx.add_message(&open)?;
            Ok(())
        })
        .unwrap();
        s
    }

    fn totals(s: &Store, now: i64) -> (String, crate::storage::MetricCounts) {
        let st = s.stats(now).unwrap();
        let mut m = s.atomic(|tx| tx.metric_counts()).unwrap();
        m.messages.sort();
        m.deliveries.clear();
        (
            format!(
                "{:?}",
                (
                    st.week.asks,
                    st.week.answered,
                    st.week.expired,
                    st.week.messages.len()
                )
            ),
            m,
        )
    }

    #[test]
    fn a_pulled_in_ask_does_not_move_the_cursor_past_older_messages() {
        let s = Store::open_in_memory().unwrap();
        s.ensure_projects(&["all".into(), "demo".into()]).unwrap();
        s.atomic(|tx| {
            let mut ask = NewRecord::plain("demo", GENERAL, "a-1", Kind::Ask, "x", T0);
            ask.reply_by = Some(T0 + 1);
            let ask = tx.add_message(&ask)?;
            for i in 1..8 {
                tx.add_message(&NewRecord::plain(
                    "demo",
                    GENERAL,
                    "forge",
                    Kind::Notice,
                    "x",
                    T0 + i,
                ))?;
            }
            let mut answer = NewRecord::plain("demo", GENERAL, "b-1", Kind::Answer, "x", T0 + 9);
            answer.answers = Some(ask);
            tx.add_message(&answer)?;
            Ok(())
        })
        .unwrap();
        let done = s.prune_before(T0 + 1_000, T0 + 500, 3).unwrap();
        assert_eq!(done.deleted, 9, "{done:?}");
        let left = s
            .atomic(|tx| tx.prune_rows(i64::MAX, T0 + 1_000, i64::MAX, 100))
            .unwrap();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn small_batches_give_the_same_totals_and_the_same_leftovers_as_one() {
        let now = T0 + 1_000;
        let (whole, many) = (store(), store());
        let before = totals(&whole, now);
        let a = whole.prune_before(now, now - 100, 10_000).unwrap();
        let b = many.prune_before(now, now - 100, 3).unwrap();
        assert_eq!(a, b);
        assert!(a.deleted > 20 && a.kept >= 1, "{a:?}");
        assert_eq!(totals(&whole, now), before, "the totals stay");
        assert_eq!(totals(&many, now), before);
        let left = |s: &Store| {
            s.atomic(|tx| tx.prune_rows(i64::MAX, now, i64::MAX, 10_000))
                .unwrap()
        };
        assert_eq!(left(&whole), left(&many));
    }
}
