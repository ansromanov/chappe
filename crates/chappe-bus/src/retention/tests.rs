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
        assert_eq!(s.prune_messages(now, 48 * HOUR).unwrap(), 2);
        assert_eq!(total(&s, now), 3, "the week still counts the deleted lines");
        assert_eq!(s.prune_messages(now, 48 * HOUR).unwrap(), 0, "once");
    }

    #[test]
    fn a_retention_of_zero_deletes_nothing() {
        let s = store();
        assert_eq!(s.prune_messages(T0 + 500 * HOUR, 0).unwrap(), 0);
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
            s.prune_messages(T0 + 500 * HOUR, 48 * HOUR).unwrap(),
            3,
            "still all there"
        );
        let err = run(&["--force"], &s, 48 * HOUR, T0).unwrap_err();
        assert!(err.contains("chappe-bus prune"), "{err}");
    }
}
