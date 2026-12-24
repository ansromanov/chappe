use super::*;
use crate::message::Kind;
use crate::registry::NewSession;
use crate::storage::{AccountRow, AskOutcome, FormatRow, LimitRow, NewRecord, Tx, UsageRow};
use crate::store::Agent;

const DAY: i64 = 86_400;
const T: i64 = 20 * DAY;

fn row(at: i64, n: i64) -> UsageRow {
    UsageRow {
        machine: "m1".into(),
        tool: "claude".into(),
        session: "s-1".into(),
        model: "model-a".into(),
        at,
        account: "a1".into(),
        project: "demo".into(),
        input: n,
        cache_read: 10 * n,
        cache_write: n,
        output: n,
        calls: 1,
        direct: 1,
        ..UsageRow::default()
    }
}

fn read<T>(s: &Backend, f: impl FnOnce(&mut dyn Tx) -> Result<T>) -> T {
    s.atomic(f).unwrap()
}

contract_tests! {
    the_same_usage_twice_changes_nothing_and_a_larger_count_replaces => |s| {
        read(&s, |t| t.put_usage(&[row(T, 5)]));
        read(&s, |t| t.put_usage(&[row(T, 5)]));
        read(&s, |t| t.put_usage(&[row(T, 3)]));
        assert_eq!(read(&s, |t| t.usage_since(0))[0].input, 5);
        read(&s, |t| t.put_usage(&[row(T, 9)]));
        let rows = read(&s, |t| t.usage_since(0));
        assert_eq!((rows.len(), rows[0].input, rows[0].cache_read), (1, 9, 90));
        assert!(read(&s, |t| t.usage_since(T + 1)).is_empty());
    }
    a_subagent_of_a_registered_session_keeps_the_project_it_worked_in => |s| {
        let handle = seed_session(&s);
        let sub = |project: &str, model: &str| UsageRow {
            subagent: "dev".into(), project: project.into(), model: model.into(), ..row(T, 1)
        };
        read(&s, |t| t.put_usage(&[sub("elsewhere", "model-a"), sub("", "model-b")]));
        let mut got: Vec<_> = read(&s, |t| t.usage_since(0))
            .into_iter()
            .map(|r| (r.model, r.project, r.handle))
            .collect();
        got.sort();
        assert_eq!(got, vec![
            ("model-a".to_string(), "elsewhere".to_string(), handle.clone()),
            ("model-b".to_string(), "demo".to_string(), handle),
        ]);
    }
    the_parts_of_a_counter_are_kept_and_rolled_up => |s| {
        let part = |at| UsageRow { cache_write_1h: 2, direct_sub: 1, ..row(at, 3) };
        read(&s, |t| t.put_usage(&[part(T), part(T + 3600)]));
        read(&s, |t| t.put_usage(&[part(T)]));
        read(&s, |t| t.roll_up_usage(T + DAY));
        let got = read(&s, |t| t.usage_since(0));
        assert_eq!((got[0].cache_write_1h, got[0].direct_sub), (4, 2));
    }
    old_hours_become_one_day_once => |s| {
        read(&s, |t| t.put_usage(&[row(T, 1), row(T + 3600, 2), row(T + 7200, 3), row(T + DAY, 4)]));
        for _ in 0..2 {
            read(&s, |t| t.roll_up_usage(T + DAY));
        }
        let mut got: Vec<_> = read(&s, |t| t.usage_since(0)).iter().map(|r| (r.at, r.input)).collect();
        got.sort();
        assert_eq!(got, vec![(T, 6), (T + DAY, 4)]);
    }
    a_message_of_a_session_is_counted_and_its_usage_gets_the_handle => |s| {
        let handle = seed_session(&s);
        let other = seed_named(&s, "demo-claude-2", "s-2");
        read(&s, |t| {
            t.ensure_project("demo")?;
            t.add_message(&NewRecord { to_handle: Some(&other), ..NewRecord::plain("demo", "general", &handle, Kind::Ask, "x", T + 5) })?;
            // To nobody in particular, to the owner, to itself and from the owner: not between sessions.
            t.add_message(&NewRecord::plain("demo", "general", &handle, Kind::Notice, "x", T + 6))?;
            t.add_message(&NewRecord { to_handle: Some("owner"), ..NewRecord::plain("demo", "general", &handle, Kind::Owner, "x", T + 7) })?;
            t.add_message(&NewRecord { to_handle: Some(&handle), ..NewRecord::plain("demo", "general", &handle, Kind::Notice, "x", T + 8) })?;
            t.add_message(&NewRecord { to_handle: Some(&handle), ..NewRecord::plain("demo", "general", "owner", Kind::Owner, "x", T + 9) })?;
            t.put_usage(&[row(T, 1)])
        });
        let bus = read(&s, |t| t.bus_since(0));
        assert_eq!(bus.len(), 1);
        assert_eq!((bus[0].n, bus[0].at, bus[0].session.as_str()), (1, T, "s-1"));
        assert_eq!(read(&s, |t| t.usage_since(0))[0].handle, handle);
    }
    a_rolled_up_day_of_messages_that_are_still_kept_counts_once => |s| {
        let handle = seed_session(&s);
        let other = seed_named(&s, "demo-claude-2", "s-2");
        read(&s, |t| {
            t.ensure_project("demo")?;
            t.add_message(&NewRecord { to_handle: Some(&other), ..NewRecord::plain("demo", "general", &handle, Kind::Ask, "x", T + 5 * 3600) })
        });
        read(&s, |t| t.roll_up_usage(T + DAY));
        assert_eq!(read(&s, |t| t.bus_since(0)).iter().map(|b| b.n).sum::<i64>(), 1);
    }
    a_limit_keeps_its_newest_value_and_is_pruned => |s| {
        let limit = |permille, observed_at| LimitRow {
            account: "a1".into(), tool: "codex".into(), window: "seven_day".into(), at: T,
            used_permille: permille, resets_at: T + DAY, observed_at,
        };
        read(&s, |t| t.put_limits(&[limit(100, T + 10)]));
        read(&s, |t| t.put_limits(&[limit(50, T + 5)]));
        assert_eq!(read(&s, |t| t.limits_since(0)), vec![limit(100, T + 10)]);
        read(&s, |t| t.prune_limits(T + 1));
        assert!(read(&s, |t| t.limits_since(0)).is_empty());
    }
    accounts_formats_and_the_salt_are_kept => |s| {
        let account = |plan: &str| AccountRow { account: "a1".into(), tool: "claude".into(), plan: plan.into(), seen_at: T };
        read(&s, |t| t.put_accounts(&[account("max")]));
        read(&s, |t| t.put_accounts(&[account("")]));
        assert_eq!(read(&s, |t| t.accounts()), vec![account("max")]);
        let format = FormatRow { machine: "m1".into(), tool: "codex".into(), version: "9".into(), seen_at: T };
        read(&s, |t| t.put_formats(std::slice::from_ref(&format)));
        assert_eq!(read(&s, |t| t.formats_since(T)), vec![format]);
        assert_eq!(read(&s, |t| t.usage_salt("first")), "first");
        assert_eq!(read(&s, |t| t.usage_salt("second")), "first");
    }
    asks_refusals_and_failed_wakes_are_counted => |s| {
        read(&s, |t| {
            t.ensure_project("demo")?;
            let mut ask = NewRecord::plain("demo", "general", "owner", Kind::Ask, "x", T);
            ask.reply_by = Some(T + 1);
            t.add_message(&ask)?;
            Ok(())
        });
        assert_eq!(
            read(&s, |t| t.ask_outcomes(0, T + 100)),
            vec![AskOutcome { project: "demo".into(), asks: 1, answered: 0, expired: 1, late: 0 }]
        );
        assert!(read(&s, |t| t.refusals_since(0)).is_empty());
        assert!(read(&s, |t| t.failed_wakes_since(0)).is_empty());
    }
}

#[test]
fn every_usage_method_is_in_the_suite() {
    let suite = include_str!("usage.rs");
    for method in crate::storage::usage::METHODS {
        assert!(
            suite.contains(&format!("t.{method}(")),
            "{method} is not tested"
        );
    }
}

fn seed_session(s: &Backend) -> String {
    seed_named(s, "demo-claude-1", "s-1")
}

fn seed_named(s: &Backend, handle: &str, session: &str) -> String {
    let agent = Agent {
        machine: "m1".into(),
        tool: "claude".into(),
    };
    let new = NewSession {
        roles: vec!["dev".into()],
        project: "demo".into(),
        session_id: Some(session.into()),
        ..NewSession::default()
    };
    read(s, |t| t.insert_session(handle, &agent, &new, false, T));
    handle.into()
}
