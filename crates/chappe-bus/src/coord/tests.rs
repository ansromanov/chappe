use super::Watched;
use super::*;
use crate::forge::{ForgeEvent, Merged, PullState, Pushed, Run, RunOutcome};
use crate::messaging::InboxItem;
use crate::registry::NewSession;
use crate::store::{Agent, Store};
use crate::wakes::WaitCall;

const T0: i64 = 1_800_000_000;

/// Sessions of different tools on different machines.
struct Bus {
    store: Store,
}

struct Who {
    agent: Agent,
    handle: String,
}

impl Bus {
    fn new() -> Bus {
        let store = Store::open_in_memory().unwrap();
        let base = store.policy().as_ref().clone();
        store.set_policy(
            base.with_file(r#"{"resources": {"demo": ["ci-image"]}}"#)
                .unwrap(),
        );
        store
            .log_webhook("github", "acme/demo", "ping", "accepted", T0)
            .unwrap();
        Bus { store }
    }

    fn join(&self, machine: &str, tool: &str, branch: &str) -> Who {
        let agent = Agent {
            machine: machine.into(),
            tool: tool.into(),
        };
        let new = NewSession {
            roles: vec!["dev".into()],
            project: "demo".into(),
            branch: Some(branch.into()),
            ..NewSession::default()
        };
        let handle = self.store.register(&agent, new, T0).unwrap().handle;
        Who { agent, handle }
    }

    fn lease(&self, who: &Who, resource: &str, mode: Mode, wait: Option<i64>, now: i64) -> Lent {
        let request = LeaseRequest {
            resource,
            mode,
            secs: 600,
            wait_secs: wait,
        };
        self.store
            .lease(&who.agent, &who.handle, request, now)
            .unwrap()
    }

    fn read(&self, who: &Who, now: i64) -> Vec<InboxItem> {
        self.store
            .inbox(&who.agent, &who.handle, now)
            .unwrap()
            .messages
    }

    fn texts(&self, who: &Who, now: i64) -> String {
        let all: Vec<String> = self
            .read(who, now)
            .into_iter()
            .map(|m| m.rendered)
            .collect();
        all.join("\n")
    }

    fn forge(&self, delivery: &str, event: ForgeEvent, now: i64) {
        self.store.forge_event(delivery, Some(&event), now).unwrap();
    }
}

#[test]
fn two_agents_on_two_machines_hand_over_a_resource_without_the_owner() {
    let bus = Bus::new();
    let a = bus.join("host-a", "claude", "feat/a");
    let b = bus.join("host-b", "codex", "feat/b");
    assert_eq!(
        bus.lease(&a, "ci-image", Mode::Exclusive, None, T0),
        Lent::Granted { until: T0 + 600 }
    );
    let refused = bus.lease(&b, "ci-image", Mode::Use, None, T0 + 1);
    assert!(
        matches!(&refused, Lent::Refused { why } if why.contains(&a.handle)),
        "{refused:?}"
    );
    let queued = bus.lease(&b, "ci-image", Mode::Exclusive, Some(1800), T0 + 2);
    assert!(matches!(queued, Lent::Queued { .. }), "{queued:?}");
    // The holder sees that someone waits.
    assert!(bus.texts(&a, T0 + 3).contains(&b.handle));
    // The receiver is idle: its waiter is woken when the resource is its own.
    let wait = |now, call| {
        bus.store
            .wait_for_wake(&b.agent, &b.handle, call, now)
            .unwrap()
    };
    assert_eq!(wait(T0 + 100, WaitCall::Start), None);
    assert!(
        bus.store
            .release(&a.agent, &a.handle, "ci-image", T0 + 101)
            .unwrap()
    );
    let woken = wait(T0 + 102, WaitCall::Poll).expect("woken");
    assert!(woken.text.contains("ci-image"), "{}", woken.text);
    let held = bus.store.bus_leases_of(Some("demo"), T0 + 103).unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(
        (held[0].holder.as_str(), held[0].mode),
        (b.handle.as_str(), Mode::Exclusive)
    );
}

#[test]
fn a_lease_expires_and_a_holder_that_leaves_releases_it() {
    let bus = Bus::new();
    let a = bus.join("host-a", "claude", "feat/a");
    let b = bus.join("host-b", "codex", "feat/b");
    bus.lease(&a, "ci-image", Mode::Exclusive, None, T0);
    assert_eq!(
        bus.lease(&b, "ci-image", Mode::Exclusive, None, T0 + 600),
        Lent::Granted { until: T0 + 1200 }
    );
    bus.store.leave(&b.agent, &b.handle, T0 + 601).unwrap();
    assert_eq!(
        bus.lease(&a, "ci-image", Mode::Exclusive, None, T0 + 602),
        Lent::Granted { until: T0 + 1202 }
    );
}

#[test]
fn an_unknown_resource_is_refused_with_the_names_and_a_machine_needs_no_declaring() {
    let bus = Bus::new();
    let a = bus.join("host-a", "claude", "feat/a");
    let request = LeaseRequest {
        resource: "ci-imgae",
        mode: Mode::Use,
        secs: 60,
        wait_secs: None,
    };
    let e = bus
        .store
        .lease(&a.agent, &a.handle, request, T0)
        .unwrap_err()
        .to_string();
    assert!(e.contains("ci-image"), "{e}");
    bus.store
        .sync_tokens(&[crate::store::TokenEntry {
            name: "host-z.host".into(),
            machine: "host-z".into(),
            tool: "host".into(),
            hash: [1; 32],
        }])
        .unwrap();
    assert!(matches!(
        bus.lease(&a, "host:host-z", Mode::Use, None, T0),
        Lent::Granted { .. }
    ));
}

#[test]
fn a_quiet_with_a_silent_session_ends_at_its_deadline_with_the_list() {
    let bus = Bus::new();
    let asker = bus.join("host-b", "codex", "feat/b");
    let ready = bus.join("host-a", "claude", "feat/1");
    let busy = bus.join("host-a", "codex", "feat/2");
    let silent = bus.join("host-a", "claude", "feat/3");
    let q = bus
        .store
        .quiet(&asker.agent, &asker.handle, "host-a", 900, "restart", T0)
        .unwrap();
    assert_eq!(q.asked.len(), 3);
    assert!(bus.texts(&silent, T0 + 1).contains("chappe quiet ready"));
    // No new exclusive lease on the machine meanwhile, except the asker's.
    assert!(matches!(
        bus.lease(&ready, "host:host-a", Mode::Exclusive, None, T0 + 2),
        Lent::Refused { .. }
    ));
    let answer = |who: &Who, busy_secs| {
        bus.store
            .quiet_answer(&who.agent, &who.handle, Some(q.id), busy_secs, T0 + 3)
            .unwrap()
    };
    answer(&ready, None);
    answer(&busy, Some(1200));
    bus.store.sweep_coordination(T0 + 899).unwrap();
    assert_eq!(bus.texts(&asker, T0 + 899), "", "not before the deadline");
    bus.store.sweep_coordination(T0 + 900).unwrap();
    let report = bus.texts(&asker, T0 + 900);
    assert!(
        report.contains(&format!("{} (no answer)", silent.handle)),
        "{report}"
    );
    assert!(
        report.contains(&format!("{} (busy until", busy.handle)),
        "{report}"
    );
    assert!(!report.contains(&ready.handle), "{report}");
    bus.store.sweep_coordination(T0 + 2000).unwrap();
    assert_eq!(bus.texts(&asker, T0 + 2000), "", "woken once");
}

#[test]
fn a_quiet_reports_at_once_when_all_are_ready() {
    let bus = Bus::new();
    let asker = bus.join("host-a", "codex", "feat/b");
    let other = bus.join("host-a", "claude", "feat/1");
    let q = bus
        .store
        .quiet(&asker.agent, &asker.handle, "host-a", 900, "restart", T0)
        .unwrap();
    assert_eq!(q.asked, std::slice::from_ref(&other.handle));
    bus.store
        .quiet_answer(&other.agent, &other.handle, None, None, T0 + 1)
        .unwrap();
    assert!(bus.texts(&asker, T0 + 2).contains("all ready"));
    let note = bus
        .store
        .restart_note("host-a", &other.handle, T0 + 1000)
        .unwrap()
        .expect("told after the restart");
    assert!(
        note.contains(&asker.handle) && note.contains("restart"),
        "{note}"
    );
}

fn pull(number: i64, branch: &str) -> ForgeEvent {
    ForgeEvent::Pull(PullState {
        repo: "acme/demo".into(),
        number: Some(number),
        branch: branch.into(),
        open: true,
        conflicting: false,
    })
}

fn merged(number: i64, branch: &str) -> ForgeEvent {
    ForgeEvent::Merged(Merged {
        repo: "acme/demo".into(),
        number: Some(number),
        branch: Some(branch.into()),
        head: Some("abc".into()),
        base: Some("main".into()),
        default_branch: Some("main".into()),
    })
}

fn run(branch: &str, outcome: RunOutcome) -> ForgeEvent {
    ForgeEvent::Run(Run {
        repo: "acme/demo".into(),
        branch: branch.into(),
        default_branch: "main".into(),
        outcome,
        workflow: "ci".into(),
        title: None,
        url: String::new(),
    })
}

#[test]
fn a_merged_pull_request_reaches_the_watcher_and_the_author_once() {
    let bus = Bus::new();
    let author = bus.join("host-a", "claude", "feat/x");
    let watcher = bus.join("host-b", "codex", "feat/y");
    bus.forge("1", pull(7, "feat/x"), T0);
    let watched = bus
        .store
        .watch(&watcher.agent, &watcher.handle, "acme/demo#7", T0)
        .unwrap();
    assert_eq!(watched, Watched::Waiting { quiet_since: None });
    let wait = |now, call| {
        bus.store
            .wait_for_wake(&watcher.agent, &watcher.handle, call, now)
            .unwrap()
    };
    assert_eq!(wait(T0 + 700, WaitCall::Start), None);
    bus.forge("2", merged(7, "feat/x"), T0 + 710);
    let woken = wait(T0 + 711, WaitCall::Poll).expect("within a minute");
    assert!(
        woken.text.contains("acme/demo#7 is merged"),
        "{}",
        woken.text
    );
    bus.store
        .ack_handed(
            &watcher.agent,
            &watcher.handle,
            &woken.message_ids,
            T0 + 712,
        )
        .unwrap();
    assert!(bus.texts(&author, T0 + 720).contains("merged"));
    bus.forge("3", merged(7, "feat/x"), T0 + 800);
    assert_eq!(bus.texts(&author, T0 + 2000), "");
    assert_eq!(bus.texts(&watcher, T0 + 2000), "");
    // Watching what is over already says so at once.
    let late = bus
        .store
        .watch(&watcher.agent, &watcher.handle, "acme/demo#7", T0 + 2001)
        .unwrap();
    assert_eq!(late, Watched::Already("merged".into()));
}

#[test]
fn a_red_run_is_told_once_until_the_branch_moves() {
    let bus = Bus::new();
    let author = bus.join("host-a", "claude", "feat/x");
    let watcher = bus.join("host-b", "codex", "feat/y");
    bus.forge("1", pull(7, "feat/x"), T0);
    bus.store
        .watch(&watcher.agent, &watcher.handle, "acme/demo#7", T0)
        .unwrap();
    bus.forge("2", run("feat/x", RunOutcome::Failed), T0 + 10);
    bus.forge("3", run("feat/x", RunOutcome::Failed), T0 + 11);
    assert_eq!(bus.texts(&author, T0 + 400).matches("red").count(), 1);
    assert!(bus.texts(&watcher, T0 + 400).contains("is red"));
    let pushed = ForgeEvent::Pushed(Pushed {
        repo: "acme/demo".into(),
        number: 7,
        branch: Some("feat/x".into()),
        head: "def".into(),
        author: "dev".into(),
    });
    bus.forge("4", pushed, T0 + 500);
    bus.forge("5", run("feat/x", RunOutcome::Failed), T0 + 600);
    assert!(bus.texts(&author, T0 + 1000).contains("red"));
    assert_eq!(
        bus.texts(&watcher, T0 + 1000),
        "",
        "a watch ends with its event"
    );
}

#[test]
fn a_conflicting_pull_request_is_told_to_its_author() {
    let bus = Bus::new();
    let author = bus.join("host-a", "claude", "feat/x");
    let conflicting = ForgeEvent::Pull(PullState {
        repo: "acme/demo".into(),
        number: Some(7),
        branch: "feat/x".into(),
        open: true,
        conflicting: true,
    });
    bus.forge("1", conflicting.clone(), T0);
    bus.forge("2", conflicting, T0 + 1);
    assert_eq!(bus.texts(&author, T0 + 2).matches("conflict").count(), 1);
}

#[test]
fn a_webhook_that_delivers_only_what_nobody_uses_is_on_the_hosts_page() {
    let bus = Bus::new();
    let log = |repo: &str, outcome: &str, n: usize| {
        for _ in 0..n {
            bus.store
                .log_webhook("gitea", repo, "other", outcome, T0)
                .unwrap();
        }
    };
    log("acme/pushonly", "ignored", 20);
    log("acme/few", "ignored", 19);
    // Extra events a forge sends along with the used ones do not count against a hook.
    log("acme/fine", "ignored", 100);
    log("acme/fine", "accepted", 1);
    let unused = bus.store.hosts(T0 + 1).unwrap().webhooks;
    assert_eq!(unused.len(), 1, "{unused:?}");
    assert_eq!(
        (unused[0].repo.as_str(), unused[0].ignored),
        ("acme/pushonly", 20)
    );
}

#[test]
fn of_two_requests_for_one_exclusive_lease_at_once_exactly_one_wins() {
    let bus = Bus::new();
    let a = bus.join("host-a", "claude", "feat/a");
    let b = bus.join("host-b", "codex", "feat/b");
    for round in 0..20 {
        let now = T0 + round * 1000;
        let results = std::thread::scope(|scope| {
            let threads: Vec<_> = [&a, &b]
                .map(|who| {
                    let bus = &bus;
                    scope.spawn(move || bus.lease(who, "ci-image", Mode::Exclusive, None, now))
                })
                .into_iter()
                .collect();
            threads
                .into_iter()
                .map(|t| t.join().unwrap())
                .collect::<Vec<_>>()
        });
        let granted = results
            .iter()
            .filter(|r| matches!(r, Lent::Granted { .. }))
            .count();
        assert_eq!(granted, 1, "{results:?}");
    }
}

#[test]
fn the_pages_a_request_changed_are_refreshed() {
    let bus = Bus::new();
    let a = bus.join("host-a", "claude", "feat/a");
    bus.lease(&a, "ci-image", Mode::Use, None, T0);
    let pages = bus.store.sweep_coordination(T0 + 1).unwrap();
    assert!(pages.contains(&"msg:demo/events".to_string()), "{pages:?}");
}

#[test]
fn a_queued_upgrade_of_a_holder_is_not_blocked_by_who_waits_behind_its_lease() {
    let bus = Bus::new();
    let a = bus.join("host-a", "claude", "feat/a");
    let b = bus.join("host-b", "codex", "feat/b");
    let c = bus.join("host-c", "claude", "feat/c");
    bus.lease(&a, "ci-image", Mode::Use, None, T0);
    bus.lease(&c, "ci-image", Mode::Use, None, T0);
    bus.lease(&b, "ci-image", Mode::Exclusive, Some(3600), T0 + 1);
    bus.lease(&a, "ci-image", Mode::Exclusive, Some(3600), T0 + 2);
    bus.store
        .release(&c.agent, &c.handle, "ci-image", T0 + 3)
        .unwrap();
    let held = bus.store.bus_leases_of(Some("demo"), T0 + 4).unwrap();
    assert_eq!(
        (held[0].holder.as_str(), held[0].mode),
        (a.handle.as_str(), Mode::Exclusive),
        "{held:?}"
    );
}

#[test]
fn a_red_run_without_an_open_pull_request_tells_nobody() {
    let bus = Bus::new();
    let author = bus.join("host-a", "claude", "feat/x");
    bus.forge("1", run("feat/x", RunOutcome::Failed), T0);
    assert_eq!(bus.texts(&author, T0), "", "no pull request is known");
    bus.forge("2", merged(7, "feat/x"), T0 + 1);
    bus.texts(&author, T0 + 2);
    bus.forge("3", run("feat/x", RunOutcome::Failed), T0 + 3);
    assert_eq!(bus.texts(&author, T0 + 1000), "");
}

#[test]
fn another_workflow_passing_does_not_make_a_red_pull_request_green() {
    let bus = Bus::new();
    let author = bus.join("host-a", "claude", "feat/x");
    let other = |workflow: &str, outcome| match run("feat/x", outcome) {
        ForgeEvent::Run(r) => ForgeEvent::Run(Run {
            workflow: workflow.into(),
            ..r
        }),
        e => e,
    };
    bus.forge("1", pull(7, "feat/x"), T0);
    bus.forge("2", other("tests", RunOutcome::Failed), T0 + 1);
    bus.forge("3", other("lint", RunOutcome::Passed), T0 + 2);
    let watched = |now| {
        bus.store
            .watch(&author.agent, &author.handle, "acme/demo#7", now)
            .unwrap()
    };
    assert_eq!(watched(T0 + 3), Watched::Already("red".into()));
    bus.forge("4", other("tests", RunOutcome::Passed), T0 + 4);
    assert_eq!(watched(T0 + 5), Watched::Waiting { quiet_since: None });
}
