//! A golden test of `/metrics` and `/stats`: dashboards and alert rules depend on the exact
//! names, labels and values, so the whole text of both is compared with the files in
//! `tests/golden/`. The fixture is built with the public `Store` API only, at fixed times, so a
//! change of how the numbers are read from the database (another query, another backend) must
//! give the same text.
//!
//! To regenerate the files after an intended change: `UPDATE_GOLDEN=1 cargo test -p chappe-bus golden`.

use std::fmt::Write as _;
use std::path::PathBuf;

use crate::activity::ActivityUpdate;
use crate::forge::{ForgeEvent, Merged, Release};
use crate::messaging::{Outgoing, ThreadState};
use crate::registry::NewSession;
use crate::stats::{Latency, Period, Stats};
use crate::store::{Agent, Store};
use crate::wakes::{Finish, WakeOutcome};

const T0: i64 = 1_800_000_000;
const DAY: i64 = 86_400;
/// When both pages are read: three days after the first events.
pub(crate) const NOW: i64 = T0 + 3 * DAY;
/// The start of the recent events, two hours before [`NOW`].
const R: i64 = NOW - 2 * 3600;

fn agent(machine: &str, tool: &str) -> Agent {
    Agent {
        machine: machine.into(),
        tool: tool.into(),
    }
}

fn gm() -> Agent {
    agent("host-a", "claude")
}

fn mac() -> Agent {
    agent("mac", "codex")
}

fn mac_host() -> Agent {
    agent("mac", "host")
}

fn register(s: &Store, a: &Agent, project: &str, role: &str, at: i64) -> String {
    let new = NewSession {
        roles: vec![role.into()],
        project: project.into(),
        session_id: Some(format!("sid-{role}-{at}")),
        ..NewSession::default()
    };
    s.register(a, new, at).unwrap().handle
}

fn out(kind: &str, handle: &str) -> Outgoing {
    Outgoing {
        handle: handle.into(),
        kind: kind.into(),
        ..Outgoing::default()
    }
}

fn announce(handle: &str, what: &str, topic: Option<&str>) -> Outgoing {
    Outgoing {
        what: Some(what.into()),
        topic: topic.map(Into::into),
        ..out("announce", handle)
    }
}

fn ask(handle: &str, to: &str, what: &str, by: &str) -> Outgoing {
    Outgoing {
        to: Some(to.into()),
        what: Some(what.into()),
        why: Some("w".into()),
        expect: Some("e".into()),
        by: Some(by.into()),
        ..out("ask", handle)
    }
}

fn answer(handle: &str, id: i64, result: &str) -> Outgoing {
    Outgoing {
        ask: Some(id),
        result: Some(result.into()),
        ..out("answer", handle)
    }
}

fn approve(handle: &str, target: &str) -> Outgoing {
    Outgoing {
        action: Some("merge".into()),
        target: Some(target.into()),
        why: Some("green".into()),
        ..out("approve", handle)
    }
}

fn id(s: &Store, a: &Agent, o: Outgoing, at: i64) -> i64 {
    s.send(a, o, at)
        .unwrap_or_else(|e| panic!("{e}"))
        .id
        .unwrap()
}

/// The same events every run, written to `s`: two windows of the stats (older than a day, and
/// today), every kind of writer (agent, owner, forge), and every state the gauges count.
pub(crate) fn fixture(s: Store) -> Store {
    s.ensure_projects(&["all".into(), "demo".into(), "web".into()])
        .unwrap();

    // Three days ago: only in the week.
    let old_dev = register(&s, &gm(), "demo", "dev", T0);
    let _old_audio = register(&s, &mac(), "demo", "audio", T0);
    s.send(&gm(), announce(&old_dev, "old news", None), T0 + 10)
        .unwrap();
    // Nobody reads this ask in time: its delivery expires and the ask is closed.
    id(
        &s,
        &gm(),
        ask(&old_dev, "@audio", "old ask", "30m"),
        T0 + 20,
    );
    let _ = s.send(
        &gm(),
        announce(&old_dev, "-----BEGIN OPENSSH PRIVATE KEY-----", None),
        T0 + 30,
    );
    s.log_webhook("gitea", "acme/demo", "comment", "accepted", T0 + 100)
        .unwrap();
    s.log_wake("mac", "woken", T0 + 200).unwrap();
    s.sweep_queue(T0 + 3600).unwrap();
    s.inbox(&gm(), &old_dev, T0 + 3600).unwrap();

    // The last two hours.
    s.create_topic("all", "build", Some("the build"), "owner", R)
        .unwrap();
    let dev = register(&s, &gm(), "demo", "dev", R);
    let audio = register(&s, &mac(), "demo", "audio", R);
    let web = register(&s, &gm(), "web", "web", R);
    // The host of the machine asks for work: it is up, so an idle session can be woken.
    s.claim_wakes(&mac_host(), R + 690).unwrap();
    // An ask to an idle session: a wake, claimed and delivered a minute after the ask.
    let one = id(&s, &gm(), ask(&dev, "@audio", "one", "2h"), R + 700);
    let jobs = s.claim_wakes(&mac_host(), R + 701).unwrap();
    assert_eq!(jobs.len(), 1, "the ask asked for a wake");
    s.finish_wake(
        &mac_host(),
        jobs[0].id,
        Finish::Delivered {
            message_ids: jobs[0].message_ids.clone(),
        },
        R + 760,
    )
    .unwrap();
    // A second ask, while the session is still idle, waits in the queue with a wake pending.
    let two = s
        .send(&gm(), ask(&dev, "@audio", "two", "2h"), R + 800)
        .unwrap();
    assert_eq!(two.wake, Some(WakeOutcome::Requested));
    s.send(&mac(), answer(&audio, one, "done"), R + 900)
        .unwrap();
    // An ask to an idle session of the other machine: its wake is claimed, not yet reported.
    let host_a = agent("host-a", "host");
    s.claim_wakes(&host_a, R + 990).unwrap();
    id(&s, &gm(), ask(&dev, &web, "three", "2h"), R + 1000);
    assert_eq!(s.claim_wakes(&host_a, R + 1001).unwrap().len(), 1);
    // The owner writes to a session, which reads it in its inbox.
    s.owner_dm(&dev, "from the page", R + 1100).unwrap();
    s.inbox(&gm(), &dev, R + 1200).unwrap();
    // Two approvals: one decided, one waiting.
    let decided = id(&s, &gm(), approve(&dev, "o/r#1"), R + 1300);
    id(&s, &gm(), approve(&dev, "o/r#2"), R + 1310);
    s.decide_approval(decided, true, R + 1320).unwrap();
    // The forge writes.
    let release = ForgeEvent::Release(Release {
        repo: "acme/demo".into(),
        tag: "v1.2".into(),
        url: "https://example.org/r".into(),
    });
    s.forge_event("d-1", Some(&release), R + 1400).unwrap();
    let merged = ForgeEvent::Merged(Merged {
        repo: "acme/web".into(),
        number: Some(7),
        branch: Some("feat/x".into()),
        head: None,
        base: None,
        default_branch: None,
    });
    s.forge_event("d-2", Some(&merged), R + 1410).unwrap();
    s.log_webhook("github", "acme/demo", "release", "accepted", R + 1400)
        .unwrap();
    s.log_webhook("github", "acme/web", "merged", "accepted", R + 1410)
        .unwrap();
    s.log_webhook("gitea", "acme/demo", "comment", "error", R + 1420)
        .unwrap();
    s.log_webhook("github", "?", "unknown", "bad_signature", R + 1430)
        .unwrap();
    // Messages in a topic of their own, a duplicate turned away, and a refused secret.
    s.send(&gm(), announce(&web, "deployed", Some("general")), R + 1500)
        .unwrap();
    s.send(
        &gm(),
        announce(&dev, "build is red", Some("build")),
        R + 1510,
    )
    .unwrap();
    let _ = s.send(
        &gm(),
        announce(&dev, "build is red", Some("build")),
        R + 1520,
    );
    let _ = s.send(
        &gm(),
        announce(&web, "-----BEGIN OPENSSH PRIVATE KEY-----", None),
        R + 1530,
    );
    s.set_activity(
        &gm(),
        &dev,
        ActivityUpdate {
            tool: Some("Edit".into()),
            files: vec!["src/lib.rs".into()],
            ..ActivityUpdate::default()
        },
        R + 1600,
    )
    .unwrap();
    s.owner_reply(one, "thanks", R + 1700).unwrap();
    s.set_thread_state(one, ThreadState::Closed, R + 1710)
        .unwrap();
    s.log_wake("mac", "failed", R + 1800).unwrap();
    s.log_wake("host-a", "woken", R + 1810).unwrap();
    // One session is working at the time of the scrape; the others are idle.
    s.beat(&gm(), &dev, NOW - 60).unwrap();
    s
}

/// The database size depends on how SQLite allocates pages (its version, not this service), so
/// its value is replaced; the version of the build changes with every release. Nothing else is.
pub(crate) fn normalise_metrics(text: &str) -> String {
    text.lines()
        .map(|l| {
            if let Some(n) = l.strip_prefix("chappe_database_size_bytes ") {
                assert!(n.parse::<i64>().unwrap() > 0, "{l}");
                "chappe_database_size_bytes <size>".to_string()
            } else if l.starts_with("chappe_build_info{version=") {
                assert!(l.ends_with("\"} 1"), "{l}");
                "chappe_build_info{version=\"<version>\"} 1".to_string()
            } else {
                l.to_string()
            }
        })
        .map(|l| l + "\n")
        .collect()
}

fn opt(v: Option<i64>) -> String {
    v.map_or("-".into(), |v| v.to_string())
}

fn latency(out: &mut String, name: &str, l: &Latency) {
    let _ = writeln!(
        out,
        "{name} count={} median={} p95={}",
        l.count,
        opt(l.median),
        opt(l.p95)
    );
}

fn period(out: &mut String, name: &str, p: &Period) {
    let _ = writeln!(out, "[{name}]");
    for m in &p.messages {
        let _ = writeln!(
            out,
            "message project={} kind={} count={}",
            m.project, m.kind, m.count
        );
    }
    latency(out, "deliveries", &p.deliveries);
    latency(out, "answers", &p.answers);
    let _ = writeln!(
        out,
        "asks={} answered={} expired={}",
        p.asks, p.answered, p.expired
    );
    for (reason, n) in &p.rejections {
        let _ = writeln!(out, "rejection reason={reason} count={n}");
    }
    for t in &p.topics {
        let _ = writeln!(
            out,
            "topic project={} topic={} count={}",
            t.project, t.topic, t.count
        );
    }
}

/// A text of every number of the page, in the order the page shows them.
pub(crate) fn render_stats_text(s: &Stats) -> String {
    let mut out = String::new();
    period(&mut out, "today", &s.today);
    period(&mut out, "week", &s.week);
    let _ = writeln!(out, "[webhooks]");
    for w in &s.webhooks {
        let _ = writeln!(
            out,
            "webhook repo={} forge={} last_at={} ok={} failed={}",
            w.repo, w.forge, w.last_at, w.ok, w.failed
        );
    }
    let _ = writeln!(out, "[wakes]");
    for w in &s.wakes {
        let _ = writeln!(
            out,
            "wake machine={} outcome={} count={}",
            w.machine, w.outcome, w.count
        );
    }
    let _ = writeln!(out, "[pairs]");
    for p in &s.pairs {
        let _ = writeln!(out, "pair from={} to={} count={}", p.from, p.to, p.count);
    }
    out
}

/// A line diff of two texts (longest common subsequence): `-` expected, `+` actual.
fn diff(expected: &str, actual: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (expected.lines().collect(), actual.lines().collect());
    let mut lcs = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            lcs[i][j] = if a[i] == b[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, String::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            (i, j) = (i + 1, j + 1);
        } else if i < a.len() && (j == b.len() || lcs[i + 1][j] >= lcs[i][j + 1]) {
            let _ = writeln!(out, "-{:>4}: {}", i + 1, a[i]);
            i += 1;
        } else {
            let _ = writeln!(out, "+{:>4}: {}", j + 1, b[j]);
            j += 1;
        }
    }
    out
}

/// Compares `actual` with the golden file `name`, or writes it when `UPDATE_GOLDEN` is set.
pub(crate) fn golden(name: &str, actual: &str) {
    let path: PathBuf = [env!("CARGO_MANIFEST_DIR"), "tests", "golden", name]
        .iter()
        .collect();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}; regenerate with UPDATE_GOLDEN=1", path.display()))
        // A checkout that turned the line ends into CRLF is still the same text.
        .replace("\r\n", "\n");
    assert!(
        expected == actual,
        "{} differs (- expected, + actual; regenerate with UPDATE_GOLDEN=1 if intended):\n{}",
        path.display(),
        diff(&expected, actual)
    );
}

fn check(s: &Store) {
    golden("metrics.txt", &normalise_metrics(&s.scrape(NOW).unwrap()));
    golden("stats.txt", &render_stats_text(&s.stats(NOW).unwrap()));
}

#[test]
fn metrics_and_stats_match_the_golden_files() {
    check(&fixture(Store::open_in_memory().unwrap()));
}

/// The same files on PostgreSQL: nothing of either page depends on the backend but the
/// database size, which [`normalise_metrics`] replaces already. Skipped (with a note) when no
/// server is set, as the other PostgreSQL tests are.
#[test]
fn metrics_and_stats_match_the_golden_files_on_postgres() {
    use crate::config::Database;
    use crate::storage::PostgresTestDb;

    let Some(db) = PostgresTestDb::new() else {
        return;
    };
    let store = Store::open_db(&Database::parse(&db.url()).unwrap()).unwrap();
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        // The files are written from SQLite only; here they are only compared.
        return;
    }
    check(&fixture(store));
}
