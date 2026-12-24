use std::cell::RefCell;
use std::collections::BTreeMap;

use super::*;
use crate::repos::Mode;
use crate::store::Store;
use chappe_repo::Event;

const NOW: i64 = 1_800_000_000;

/// A forge in memory.
#[derive(Default)]
pub(crate) struct Fake {
    pub repos: Vec<RepoInfo>,
    /// `(repo, path)` to text.
    pub files: BTreeMap<(String, String), String>,
    pub hooks: RefCell<Vec<String>>,
    pub down: bool,
}

impl Fake {
    fn repo(mut self, name: &str, file: Option<(&str, &str)>) -> Fake {
        self.repos.push(RepoInfo {
            full_name: name.into(),
            default_branch: "main".into(),
            admin: true,
            archived: false,
        });
        if let Some((path, text)) = file {
            self.files.insert((name.into(), path.into()), text.into());
        }
        self
    }
}

impl RepoHost for Fake {
    fn forge(&self) -> &'static str {
        "gitea"
    }
    fn repositories(&self) -> Result<Vec<RepoInfo>, String> {
        match self.down {
            true => Err("down".into()),
            false => Ok(self.repos.clone()),
        }
    }
    fn file(&self, repo: &RepoInfo, path: &str) -> Result<Option<String>, String> {
        let key = (repo.full_name.clone(), path.to_string());
        Ok(self.files.get(&key).cloned())
    }
    fn hook(&self, repo: &RepoInfo, wanted: bool, apply: bool) -> Result<Option<String>, String> {
        let has = self.hooks.borrow().contains(&repo.full_name);
        if has == wanted {
            return Ok(None);
        }
        if apply {
            let mut hooks = self.hooks.borrow_mut();
            match wanted {
                true => hooks.push(repo.full_name.clone()),
                false => hooks.retain(|r| *r != repo.full_name),
            }
        }
        Ok(Some(format!(
            "{} webhook",
            if wanted { "create" } else { "delete" }
        )))
    }
}

fn store() -> Store {
    let mut s = Store::open_in_memory().unwrap();
    s.set_repositories_mode(Mode::OptIn);
    s
}

fn run(s: &Store, f: &Fake, apply: bool) -> Vec<String> {
    sync(s, f, apply, NOW).unwrap()
}

#[test]
fn a_plan_changes_nothing_and_an_apply_brings_in_line_and_is_idempotent() {
    let s = store();
    let f = Fake::default()
        .repo("Acme/Web", Some((".chappe.yaml", "")))
        .repo("acme/none", None);
    let plan = run(&s, &f, false);
    assert_eq!(
        plan,
        ["acme/web: add (.chappe.yaml)", "acme/web: create webhook"]
    );
    assert!(s.repo_files().unwrap().is_empty() && f.hooks.borrow().is_empty());
    assert_eq!(run(&s, &f, true), plan);
    assert!(s.policy().accepts("acme/web", Event::Release));
    assert_eq!(*f.hooks.borrow(), ["Acme/Web"]);
    assert!(run(&s, &f, true).is_empty());
}

#[test]
fn removing_the_file_removes_the_repository_and_its_hook() {
    let s = store();
    let mut f = Fake::default().repo("acme/web", Some(("chappe.yaml", "")));
    run(&s, &f, true);
    f.files.clear();
    assert_eq!(
        run(&s, &f, true),
        ["acme/web: remove", "acme/web: delete webhook"]
    );
    assert!(!s.policy().accepts("acme/web", Event::Release));
    assert!(f.hooks.borrow().is_empty());
}

#[test]
fn a_hook_somebody_else_made_is_not_deleted_from_a_repository_that_never_joined() {
    let s = store();
    let f = Fake::default().repo("acme/old", None);
    f.hooks.borrow_mut().push("acme/old".into());
    assert!(run(&s, &f, true).is_empty());
    assert_eq!(f.hooks.borrow().len(), 1);
}

#[test]
fn a_wrong_file_keeps_the_last_good_one_and_says_line_and_reason() {
    let s = store();
    let mut f = Fake::default().repo("acme/web", Some((".chappe.yaml", "project: shop")));
    run(&s, &f, true);
    f.files.insert(
        ("acme/web".into(), ".chappe.yaml".into()),
        "project: shop\ncolour: 1".into(),
    );
    let out = run(&s, &f, true);
    assert!(
        out[0].starts_with("acme/web: broken .chappe.yaml line 2:"),
        "{out:?}"
    );
    assert_eq!(s.policy().project_of("acme/web").as_deref(), Some("shop"));
    assert_eq!(
        s.repository_errors().unwrap()[0].error.split(':').next(),
        Some("line 2")
    );
    // Both names at once is an error too.
    f.files
        .insert(("acme/web".into(), "chappe.yaml".into()), "".into());
    assert!(run(&s, &f, true)[0].contains("both"));
    assert_eq!(s.policy().project_of("acme/web").as_deref(), Some("shop"));
}

#[test]
fn a_forge_that_cannot_be_read_removes_nothing_and_a_repository_no_longer_seen_goes() {
    let s = store();
    let mut f = Fake::default().repo("acme/web", Some((".chappe.yaml", "")));
    run(&s, &f, true);
    f.down = true;
    assert!(sync(&s, &f, true, NOW).is_err());
    assert_eq!(s.repo_files().unwrap().len(), 1);
    f.down = false;
    f.repos.clear();
    assert_eq!(run(&s, &f, true), ["acme/web: remove"]);
}

#[test]
fn an_archived_repository_is_left_alone() {
    let s = store();
    let mut f = Fake::default()
        .repo("acme/web", Some((".chappe.yaml", "")))
        .repo("acme/old", Some((".chappe.yaml", "")));
    f.repos[1].archived = true;
    assert_eq!(
        run(&s, &f, true),
        ["acme/web: add (.chappe.yaml)", "acme/web: create webhook"]
    );
    assert_eq!(*f.hooks.borrow(), ["acme/web"]);
}
