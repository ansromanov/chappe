use super::money::{date, day_cents, parse_date, split};
use super::prices::Prices;
use super::report::{By, Data, Query, build};
use super::review::{Facts, Limits, findings};
use crate::storage::{AskOutcome, BusRow, FailedWakes, LeaseWait, LimitRow, Mode, UsageRow};

const DAY: i64 = 86_400;

fn day(text: &str) -> i64 {
    parse_date(text).unwrap() * DAY
}

#[test]
fn cents_add_up() {
    assert_eq!(split(100, &[1.0, 1.0, 1.0]), vec![34, 33, 33]);
    assert_eq!(split(10, &[0.0, 0.0]), vec![0, 0]);
    let shares = split(9999, &[0.3, 12.5, 7.0, 0.0001]);
    assert_eq!(shares.iter().sum::<i64>(), 9999);
}

#[test]
fn a_month_of_days_is_the_monthly_price() {
    assert_eq!(date(0), (1970, 1, 1));
    assert_eq!(parse_date("2028-02-29").map(date), Some((2028, 2, 29)));
    assert_eq!(parse_date("2027-02-29"), None);
    for month in ["2026-12", "2027-02", "2028-02"] {
        let first = day(&format!("{month}-01"));
        let total: i64 = (0..31)
            .map(|i| first + i * DAY)
            .filter(|at| date(at / DAY).1 == date(first / DAY).1)
            .map(|at| day_cents(9000, at))
            .sum();
        assert_eq!(total, 9000, "{month}");
    }
}

fn row(session: &str, account: &str, model: &str, at: i64, output: i64) -> UsageRow {
    UsageRow {
        machine: "m1".into(),
        tool: "claude".into(),
        session: session.into(),
        model: model.into(),
        at,
        account: account.into(),
        project: "demo".into(),
        handle: format!("h-{session}"),
        output,
        calls: 1,
        ..UsageRow::default()
    }
}

fn prices() -> Prices {
    Prices::parse(
        r#"{"currency":"EUR",
            "accounts":{"a1":{"label":"work","monthly":[{"from":"2026-01-01","price":93.0}]}},
            "models":[{"model":"big","from":"2026-01-01","input":10,"cache_read":1,"cache_write":10,"output":50},
                      {"model":"small","from":"2026-01-01","input":1,"cache_read":0.1,"cache_write":1,"output":5}]}"#,
    )
    .unwrap()
}

fn data() -> Data {
    let t = day("2026-12-10");
    let mut sub = row("s1", "a1", "small", t + 3600, 3_000_000);
    sub.subagent = "Explore".into();
    let mut unregistered = row("s3", "", "unknown-model", t, 10);
    unregistered.handle = String::new();
    Data {
        usage: vec![
            row("s1", "a1", "big", t, 1_000_000),
            sub,
            row("s2", "a1", "big", t, 333_333),
            unregistered,
        ],
        bus: vec![BusRow {
            machine: "m1".into(),
            tool: "claude".into(),
            session: "s1".into(),
            project: "demo".into(),
            handle: "h-s1".into(),
            at: t,
            n: 4,
        }],
        ..Data::default()
    }
}

fn query(by: By) -> Query {
    Query {
        by,
        since: day("2026-12-01"),
        now: day("2026-12-31") + 100,
        project: None,
        session: None,
    }
}

#[test]
fn every_dimension_has_the_same_sum_and_the_money_adds_up_to_the_month() {
    let mut sums = Vec::new();
    for by in By::ALL {
        let r = build(&data(), &prices(), &query(by));
        let shares: i64 = r.rows.iter().filter_map(|r| r.share_cents).sum();
        let unused: i64 = r.unused.iter().map(|u| u.cents).sum();
        assert_eq!(shares + unused, 9300, "{by:?}");
        sums.push((
            r.rows.iter().map(|r| r.output).sum::<i64>(),
            r.rows.iter().map(|r| r.bus).sum::<i64>(),
            r.total.output,
        ));
    }
    assert!(
        sums.iter().all(|s| *s == (4_333_343, 4, 4_333_343)),
        "{sums:?}"
    );
}

#[test]
fn a_session_shows_its_subagents_and_the_list_price() {
    let r = build(&data(), &prices(), &query(By::Session));
    let s1 = &r.rows[0];
    assert_eq!(s1.key, "h-s1");
    assert_eq!(
        (s1.output, s1.subagent_tokens, s1.bus),
        (4_000_000, 3_000_000, 4)
    );
    // 1M output at 50 and 3M at 5 per million.
    assert_eq!(s1.list_price, Some(65.0));
    let lost = r
        .rows
        .iter()
        .find(|r| r.key == "not registered (demo)")
        .unwrap();
    assert_eq!(lost.list_price, None, "no list price for an unknown model");
    assert!(lost.weight_assumed);
}

#[test]
fn without_a_price_the_money_is_empty_and_codex_direct_is_no_data() {
    let mut d = data();
    d.usage[0].tool = "codex".into();
    let r = build(&d, &Prices::default(), &query(By::Tool));
    assert!(r.rows.iter().all(|r| r.share_cents.is_none()));
    assert!(r.unused.is_empty());
    assert_eq!(
        r.rows.iter().find(|r| r.key == "codex").unwrap().direct,
        None
    );
    assert_eq!(
        r.rows.iter().find(|r| r.key == "claude").unwrap().direct,
        Some(0)
    );
}

#[test]
fn filters_keep_the_share_of_the_whole_day() {
    let mut q = query(By::Session);
    let all = build(&data(), &prices(), &q);
    q.session = Some("h-s2".into());
    let one = build(&data(), &prices(), &q);
    assert_eq!(one.rows.len(), 1);
    assert_eq!(
        one.rows[0].share_cents,
        all.rows
            .iter()
            .find(|r| r.key == "h-s2")
            .unwrap()
            .share_cents
    );
}

fn rules(f: &Facts) -> Vec<&'static str> {
    findings(f, &Limits::default())
        .iter()
        .map(|f| f.rule)
        .collect()
}

#[test]
fn a_session_that_reads_far_more_cache_than_the_median_is_found() {
    let t = day("2026-12-10");
    let mut d = Data::default();
    for (s, read) in [("s1", 100), ("s2", 100), ("s3", 1000)] {
        let mut r = row(s, "", "big", t, 1);
        r.calls = 30;
        r.cache_read = read * 30;
        d.usage.push(r);
    }
    let f = Facts {
        data: d,
        now: t + DAY,
        since: t - DAY,
        ..Facts::default()
    };
    let found = findings(&f, &Limits::default());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (found[0].rule, found[0].subject.as_str()),
        ("long-context", "h-s3")
    );
}

#[test]
fn asks_wakes_and_refusals_are_found_by_their_limits() {
    let f = Facts {
        asks: vec![
            AskOutcome {
                project: "demo".into(),
                asks: 4,
                answered: 1,
                expired: 3,
                late: 0,
            },
            AskOutcome {
                project: "quiet".into(),
                asks: 1,
                answered: 0,
                expired: 1,
                late: 0,
            },
        ],
        refusals: vec![
            ("demo".into(), "hour".into(), 2),
            ("demo".into(), "secret".into(), 2),
        ],
        failed_wakes: vec![FailedWakes {
            machine: "m1".into(),
            tool: "codex".into(),
            reason: "/secret/path".into(),
            n: 4,
        }],
        ..Facts::default()
    };
    assert_eq!(
        rules(&f),
        vec!["asks-unanswered", "wakes-failing", "refused-by-limit"]
    );
    let text = serde_json::to_string(&findings(&f, &Limits::default())).unwrap();
    assert!(!text.contains("secret/path"), "{text}");
}

#[test]
fn the_account_rules() {
    let t = day("2026-12-10");
    let week = |account: &str, used: i64, resets_at: i64| LimitRow {
        account: account.into(),
        tool: "codex".into(),
        window: "seven_day".into(),
        at: resets_at - 7200,
        used_permille: used,
        resets_at,
        observed_at: resets_at - 7200,
    };
    let now = t;
    let mut d = Data {
        limits: vec![week("full", 1000, now + DAY), week("free", 100, now + DAY)],
        ..Data::default()
    };
    for i in 1..=3 {
        d.limits.push(week("idle", 50, now - i * 7 * DAY + DAY));
    }
    let mut big = row("s1", "full", "big", t - DAY, 90);
    big.subagent = "Explore".into();
    let mut small = row("s2", "full", "small", t - DAY, 10);
    small.subagent = "Explore".into();
    small.calls = 5;
    d.usage = vec![big, small];
    let f = Facts {
        data: d,
        prices: prices(),
        now,
        since: now - 7 * DAY,
        ..Facts::default()
    };
    assert_eq!(
        rules(&f),
        vec![
            "account-full",
            "account-idle",
            "session-takes-the-day",
            "dear-model"
        ]
    );
}

#[test]
fn a_finding_tells_unregistered_sessions_apart() {
    let t = day("2026-12-10");
    let mut d = Data::default();
    for (s, read) in [("s1", 100), ("s2", 100), ("0123456789", 1000)] {
        let mut r = row(s, "", "big", t, 1);
        r.handle = String::new();
        r.calls = 30;
        r.cache_read = read * 30;
        d.usage.push(r);
    }
    let f = Facts {
        data: d,
        now: t + DAY,
        since: t - DAY,
        ..Facts::default()
    };
    let found = findings(&f, &Limits::default());
    assert_eq!(found[0].subject, "not registered (demo) 01234567");
}

#[test]
fn a_resource_others_wait_for_too_long_is_found() {
    let now = day("2026-12-10");
    let wait = |holder: &str, since: i64, give_up: i64| LeaseWait {
        scope: "demo".into(),
        resource: "ci".into(),
        holder: holder.into(),
        mode: Mode::Use,
        secs: 600,
        since,
        give_up,
    };
    let f = Facts {
        waits: vec![
            wait("h-long", now - 3600, now + 3600),
            wait("h-short", now - 60, now + 3600),
            wait("h-gave-up", now - 3600, now - 1),
        ],
        now,
        ..Facts::default()
    };
    let found = findings(&f, &Limits::default());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (found[0].rule, found[0].subject.as_str()),
        ("resource-wait", "demo ci")
    );
}

#[test]
fn the_shipped_prices_follow_the_price_list() {
    let p = Prices::default();
    // platform.claude.com pricing, USD per million tokens, read on 2026-12-24.
    for (model, want) in [
        ("claude-opus-5-6", (4.0, 0.2, 5.0, 8.0, 20.0)),
        ("claude-sonnet-5-6", (2.0, 0.1, 2.5, 4.0, 10.0)),
        ("claude-fable-5-1", (10.0, 0.25, 12.5, 20.0, 50.0)),
        ("claude-opus-5", (5.0, 0.5, 6.25, 10.0, 25.0)),
        ("claude-haiku-4-5-20251001", (1.0, 0.1, 1.25, 2.0, 5.0)),
    ] {
        let got = p.list(model, 0).unwrap_or_else(|| panic!("{model}"));
        let got = (
            got.input,
            got.cache_read,
            got.cache_write,
            got.one_hour(),
            got.output,
        );
        assert_eq!(got, want, "{model}");
    }
}

#[test]
fn an_hour_of_cache_costs_its_own_price() {
    let t = day("2026-12-10");
    let mut r = row("s1", "", "claude-opus-5-6", t, 0);
    r.cache_write = 1_000_000;
    r.cache_write_1h = 600_000;
    let d = Data {
        usage: vec![r],
        ..Data::default()
    };
    let got = build(&d, &Prices::default(), &query(By::Model));
    // 0.4M at 5 and 0.6M at 8.
    assert_eq!(got.total.list_price, Some(6.8));
    assert_eq!(
        (
            got.total.cache_write,
            got.total.cache_write_1h,
            got.total.total
        ),
        (1_000_000, 600_000, 1_000_000)
    );
}

#[test]
fn messages_to_subagents_are_shown_apart_from_direct_ones() {
    let t = day("2026-12-10");
    let mut r = row("s1", "", "big", t, 1);
    r.direct = 5;
    r.direct_sub = 3;
    let d = Data {
        usage: vec![r],
        ..Data::default()
    };
    let got = build(&d, &Prices::default(), &query(By::Session));
    assert_eq!(
        (got.total.direct, got.total.direct_subagent),
        (Some(2), Some(3))
    );
}

#[test]
fn like_findings_are_grouped() {
    let t = day("2026-12-10");
    let mut d = Data::default();
    for (s, read) in [
        ("s1", 100),
        ("s2", 100),
        ("s3", 100),
        ("s4", 100),
        ("s5", 100),
        ("u1", 900),
        ("u2", 1000),
    ] {
        let mut r = row(s, "", "big", t, 1);
        r.calls = 30;
        r.cache_read = read * 30;
        if s.starts_with('u') {
            r.handle = String::new();
        }
        d.usage.push(r);
    }
    let f = Facts {
        data: d,
        now: t + DAY,
        since: t - DAY,
        ..Facts::default()
    };
    let found = findings(&f, &Limits::default());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].subject, "not registered (demo)");
    assert_eq!(
        found[0].value,
        "up to 1000 cached tokens read per answer, 2 sessions"
    );
}

#[test]
fn what_is_older_than_the_window_is_not_found() {
    let now = day("2026-12-20");
    let week = |resets_at: i64| LimitRow {
        account: "idle".into(),
        tool: "codex".into(),
        window: "seven_day".into(),
        at: resets_at - 7200,
        used_permille: 50,
        resets_at,
        observed_at: resets_at - 7200,
    };
    // Three idle weeks, the last of which ended ten days ago.
    let d = Data {
        limits: (0..3).map(|i| week(now - 10 * DAY - i * 7 * DAY)).collect(),
        ..Data::default()
    };
    let mut f = Facts {
        data: d,
        now,
        since: now - 7 * DAY,
        ..Facts::default()
    };
    assert!(rules(&f).is_empty(), "{:?}", rules(&f));
    f.since = now - 30 * DAY;
    assert_eq!(rules(&f), vec!["account-idle"]);
}
