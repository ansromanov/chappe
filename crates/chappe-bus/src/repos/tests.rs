use chappe_repo::Event;
use serde_json::json;

use super::*;
use crate::forge::{EVENTS, GiteaFeed};
use crate::policy::{MAX_PER_HOUR, Source};
use crate::store::Store;

const NOW: i64 = 1_800_000_000;

fn row(repo: &str, text: &str) -> RepoFileRow {
    RepoFileRow {
        forge: "gitea".into(),
        repo: repo.into(),
        file: ".chappe.yaml".into(),
        good: Some(text.into()),
        error: None,
        at: NOW,
    }
}

fn store(mode: Mode, rows: &[RepoFileRow]) -> Store {
    let mut store = Store::open_in_memory().unwrap();
    store.ensure_projects(&["all".into()]).unwrap();
    store.set_repositories_mode(mode);
    for r in rows {
        store.put_repo_file(r).unwrap();
    }
    store.reload_repositories().unwrap();
    store
}

fn release(repo: &str) -> serde_json::Value {
    json!({"action": "published", "release": {"tag_name": "v1", "html_url": "u"},
           "repository": {"full_name": repo}})
}

fn lines(store: &Store, project: &str) -> usize {
    store.recent_messages(project, EVENTS, 100).unwrap().len()
}

#[test]
fn in_opt_in_mode_only_a_repository_with_a_file_is_taken() {
    let s = store(Mode::OptIn, &[row("acme/web", "")]);
    s.gitea_event("release", "d1", &release("Acme/Web"), NOW)
        .unwrap();
    s.gitea_event("release", "d2", &release("acme/other"), NOW)
        .unwrap();
    assert_eq!(lines(&s, "web"), 1);
    assert_eq!(lines(&s, "other"), 0);
    let all = store(Mode::All, &[]);
    all.gitea_event("release", "d3", &release("acme/other"), NOW)
        .unwrap();
    assert_eq!(lines(&all, "other"), 1);
}

#[test]
fn the_file_names_the_project_and_the_events() {
    let s = store(
        Mode::All,
        &[row("acme/frontend", "project: shop\nevents: [release]\n")],
    );
    s.gitea_event("release", "d1", &release("acme/frontend"), NOW)
        .unwrap();
    assert_eq!(lines(&s, "shop"), 1);
    assert_eq!(lines(&s, "frontend"), 0);
    let merged = json!({"action": "closed", "repository": {"full_name": "acme/frontend", "default_branch": "main"},
        "pull_request": {"number": 1, "merged": true, "head": {"ref": "x"}, "base": {"ref": "main"}}});
    assert_eq!(
        s.gitea_event("pull_request", "d2", &merged, NOW).unwrap(),
        Vec::<String>::new()
    );
    assert!(s.claims().unwrap().is_empty());
}

#[test]
fn resources_add_and_limits_tighten_freely_and_loosen_up_to_the_maximum() {
    let base = Policy::default()
        .with_file(r#"{"resources":{"shop":["db"]},"messaging":{"max_per_hour":30},"repositories":{"max_messages_per_hour":50}}"#)
        .unwrap();
    let with = |rows: &[RepoFileRow]| {
        let s = store(Mode::All, rows);
        s.set_policy(base.clone());
        s.policy()
    };
    let p = with(&[row(
        "acme/shop",
        "resources: [staging-db, db]\nlimits: {messages_per_hour: 5}\n",
    )]);
    assert_eq!(p.resources("shop"), ["db", "staging-db"]);
    assert_eq!(
        p.lookup(Some("shop"), MAX_PER_HOUR),
        (5, Source::Repo("acme/shop".into()))
    );
    assert_eq!(p.get("other", MAX_PER_HOUR), 30);
    let p = with(&[row("acme/shop", "limits: {messages_per_hour: 40}")]);
    assert_eq!(p.get("shop", MAX_PER_HOUR), 40);
    let p = with(&[row("acme/shop", "limits: {messages_per_hour: 9000}")]);
    assert_eq!(p.get("shop", MAX_PER_HOUR), 50);
    // Two repositories of one project: the tighter one counts.
    let p = with(&[
        row("acme/shop", "limits: {messages_per_hour: 40}"),
        row("acme/api", "project: shop\nlimits: {messages_per_hour: 7}"),
    ]);
    assert_eq!(p.get("shop", MAX_PER_HOUR), 7);
}

#[test]
fn a_broken_file_keeps_the_last_good_version() {
    let mut broken = row("acme/web", "project: shop");
    broken.error = Some("line 2: unknown field".into());
    let mut never_good = row("acme/api", "");
    never_good.good = None;
    never_good.error = Some("line 1: no".into());
    let s = store(Mode::OptIn, &[broken, never_good]);
    let p = s.policy();
    assert_eq!(p.project_of("acme/web").as_deref(), Some("shop"));
    assert!(!p.accepts("acme/api", Event::Release));
    let errors = s.repository_errors().unwrap();
    assert_eq!(errors.len(), 2);
    assert_eq!(
        (errors[1].repo.as_str(), errors[1].file.as_str()),
        ("acme/web", ".chappe.yaml")
    );
    assert_eq!(s.hosts(NOW).unwrap().repositories, errors);
}

#[test]
fn notify_none_keeps_the_author_unaware() {
    let s = store(Mode::All, &[row("acme/web", "notify: {merged: none}")]);
    let p = s.policy();
    assert!(!p.notify("acme/web").merged() && p.notify("acme/web").red());
    assert!(p.notify("acme/other").merged());
}

#[test]
fn the_effective_values_say_where_each_comes_from() {
    let s = store(
        Mode::All,
        &[row(
            "acme/web",
            "project: shop\nlimits: {messages_per_hour: 5}",
        )],
    );
    let view = s.repository_view("acme/web").unwrap();
    assert_eq!(view.project.as_deref(), Some("shop"));
    let value = |name: &str| {
        let r = view.rows.iter().find(|r| r.name == name).unwrap();
        (r.value.clone(), r.source.clone())
    };
    assert_eq!(value("project"), ("shop".into(), ".chappe.yaml".into()));
    assert_eq!(value("events").1, "default");
    assert_eq!(
        value("limits.messages_per_hour"),
        ("5".into(), ".chappe.yaml of acme/web".into())
    );
    assert_eq!(value("notify.red"), ("author".into(), "default".into()));
}
