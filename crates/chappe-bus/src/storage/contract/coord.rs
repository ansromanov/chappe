//! The contract of [`CoordStore`]: each method once, on every backend.

use super::*;
use crate::storage::ForgeStore;
use crate::storage::coord::{
    BusLease, CoordStore, LeaseWait, METHODS, Mode, PullSeen, Quiet, QuietMember, RepoFileRow,
    WebhookUse,
};

const T0: i64 = 1_800_000_000;

impl Backend {
    fn coord(&self) -> &dyn CoordStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }

    fn hooks(&self) -> &dyn ForgeStore {
        match self {
            Backend::Sqlite(s) => s,
            Backend::Fake(s) => s,
            Backend::Postgres(p) => &p.pg,
        }
    }
}

fn lease(holder: &str, mode: Mode, until: i64) -> BusLease {
    BusLease {
        scope: "demo".into(),
        resource: "ci".into(),
        holder: holder.into(),
        mode,
        since: T0,
        until,
    }
}

fn wait(holder: &str, since: i64) -> LeaseWait {
    LeaseWait {
        scope: "demo".into(),
        resource: "ci".into(),
        holder: holder.into(),
        mode: Mode::Exclusive,
        secs: 60,
        since,
        give_up: since + 100,
    }
}

fn pull(number: i64, state: &str) -> PullSeen {
    PullSeen {
        repo: "acme/demo".into(),
        number,
        branch: "feat/x".into(),
        state: state.into(),
        at: T0,
    }
}

#[test]
fn every_coord_method_has_a_contract_test() {
    let source = include_str!("coord.rs");
    for method in METHODS {
        assert!(
            source.contains(&format!(".{method}(")),
            "no test calls {method}"
        );
    }
}

contract_tests! {
    a_lease_is_replaced_by_its_holder_and_dropped => |s| {
        let c = s.coord();
        c.put_lease(&lease("b-1", Mode::Use, T0 + 10)).unwrap();
        c.put_lease(&lease("a-1", Mode::Use, T0 + 10)).unwrap();
        c.put_lease(&lease("a-1", Mode::Exclusive, T0 + 20)).unwrap();
        assert_eq!(
            c.bus_leases().unwrap(),
            [lease("a-1", Mode::Exclusive, T0 + 20), lease("b-1", Mode::Use, T0 + 10)]
        );
        assert!(c.drop_lease("demo", "ci", "a-1").unwrap());
        assert!(!c.drop_lease("demo", "ci", "a-1").unwrap());
        assert_eq!(c.bus_leases().unwrap().len(), 1);
    }

    waits_are_oldest_first_and_a_second_keeps_its_place => |s| {
        let c = s.coord();
        c.put_wait(&wait("b-1", T0 + 2)).unwrap();
        c.put_wait(&wait("a-1", T0 + 5)).unwrap();
        c.put_wait(&wait("b-1", T0 + 9)).unwrap();
        let order: Vec<(String, i64)> = c.lease_waits().unwrap().into_iter()
            .map(|w| (w.holder, w.since)).collect();
        assert_eq!(order, [("b-1".to_string(), T0 + 2), ("a-1".to_string(), T0 + 5)]);
        c.drop_wait("demo", "ci", "b-1").unwrap();
        assert_eq!(c.lease_waits().unwrap().len(), 1);
    }

    a_quiet_keeps_its_members_and_its_report => |s| {
        let c = s.coord();
        let quiet = Quiet {
            id: 0, host: "host-a".into(), asker: "a-1".into(), why: "restart".into(),
            at: T0, by_at: T0 + 100, reported_at: None,
        };
        let id = c.add_quiet(&quiet).unwrap();
        let member = |h: &str, ready, busy_until| QuietMember { handle: h.into(), ready, busy_until };
        c.put_quiet_member(id, &member("c-1", false, None)).unwrap();
        c.put_quiet_member(id, &member("b-1", false, Some(T0 + 50))).unwrap();
        c.put_quiet_member(id, &member("c-1", true, None)).unwrap();
        assert_eq!(
            c.quiet_members(id).unwrap(),
            [member("b-1", false, Some(T0 + 50)), member("c-1", true, None)]
        );
        c.report_quiet(id, T0 + 7).unwrap();
        assert_eq!(c.quiets(T0).unwrap(), [Quiet { id, reported_at: Some(T0 + 7), ..quiet }]);
        assert!(c.quiets(T0 + 100).unwrap().is_empty());
    }

    pull_requests_and_their_watchers => |s| {
        let c = s.coord();
        c.put_pull_seen(&pull(2, "open")).unwrap();
        c.put_pull_seen(&pull(1, "open")).unwrap();
        c.put_pull_seen(&pull(2, "red")).unwrap();
        assert_eq!(c.pull_seen("acme/demo", 2).unwrap(), Some(pull(2, "red")));
        assert_eq!(c.pull_seen("acme/demo", 3).unwrap(), None);
        assert_eq!(c.pulls_on("acme/demo", "feat/x").unwrap(), [pull(1, "open"), pull(2, "red")]);
        c.add_watch("acme/demo", 2, "b-1", T0).unwrap();
        c.add_watch("acme/demo", 2, "a-1", T0).unwrap();
        c.add_watch("acme/demo", 2, "a-1", T0 + 1).unwrap();
        assert_eq!(c.watchers("acme/demo", 2).unwrap(), ["a-1", "b-1"]);
        c.drop_watches("acme/demo", 2).unwrap();
        assert!(c.watchers("acme/demo", 2).unwrap().is_empty());
    }

    a_key_is_told_once_until_forgotten_or_purged => |s| {
        let c = s.coord();
        assert!(c.mark_told("k", T0).unwrap());
        assert!(!c.mark_told("k", T0 + 1).unwrap());
        c.forget_told("k").unwrap();
        assert!(c.mark_told("k", T0).unwrap());
        c.put_pull_seen(&pull(1, "open")).unwrap();
        c.put_wait(&wait("a-1", T0)).unwrap();
        c.add_watch("acme/demo", 1, "a-1", T0).unwrap();
        c.purge_coord(T0 + 1000).unwrap();
        assert!(c.mark_told("k", T0).unwrap());
        assert_eq!(c.pull_seen("acme/demo", 1).unwrap(), None);
        assert!(c.lease_waits().unwrap().is_empty());
        assert!(c.watchers("acme/demo", 1).unwrap().is_empty());
    }

    webhook_uses_count_what_was_used_and_what_was_ignored => |s| {
        for outcome in ["ignored", "ignored", "accepted", "error"] {
            s.hooks().log_webhook("gitea", "acme/demo", "other", outcome, T0).unwrap();
        }
        s.hooks().log_webhook("gitea", "acme/demo", "other", "ignored", T0 - 100).unwrap();
        assert_eq!(
            s.coord().webhook_uses(T0 - 1).unwrap(),
            [WebhookUse { forge: "gitea".into(), repo: "acme/demo".into(), used: 1, ignored: 2 }]
        );
    }

    a_repository_file_is_kept_replaced_and_dropped => |s| {
        let row = |repo: &str, good: Option<&str>, error: Option<&str>| RepoFileRow {
            forge: "github".into(),
            repo: repo.into(),
            file: ".chappe.yaml".into(),
            good: good.map(str::to_string),
            error: error.map(str::to_string),
            at: T0,
        };
        assert!(s.coord().repo_files().unwrap().is_empty());
        s.coord().put_repo_file(&row("acme/web", Some("project: web"), None)).unwrap();
        s.coord().put_repo_file(&row("acme/api", None, Some("line 1: bad"))).unwrap();
        s.coord().put_repo_file(&row("acme/web", Some("project: web"), Some("line 2: no"))).unwrap();
        assert_eq!(
            s.coord().repo_files().unwrap(),
            [row("acme/api", None, Some("line 1: bad")), row("acme/web", Some("project: web"), Some("line 2: no"))]
        );
        s.coord().drop_repo_file("gitea", "acme/api").unwrap();
        s.coord().drop_repo_file("github", "acme/api").unwrap();
        assert_eq!(s.coord().repo_files().unwrap().len(), 1);
    }
}
