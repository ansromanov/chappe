//! What the `.chappe.yaml` files of the repositories say, as the service takes it: the files of
//! the default branches, read by `forges sync` and kept in the database (#313). The order is
//! built-in default, configuration of the service, file. A file cannot touch tokens or guards.

use std::collections::BTreeMap;
use std::sync::Arc;

use chappe_repo::{Event, Notify, RepoFile, parse};
use serde::Serialize;

use crate::forge::project_of;
use crate::policy::{MAX_PER_HOUR, Policy};
use crate::storage::RepoFileRow;
use crate::store::{Result, Store};

/// Whether a repository without a file is taken (`CHAPPE_REPOSITORIES`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    All,
    OptIn,
}

/// The files in force, by repository in lower case.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Repositories {
    mode: Mode,
    files: BTreeMap<String, (String, RepoFile)>,
}

impl Repositories {
    /// The last good version of each file; a repository whose file never was good is as one
    /// without a file.
    pub fn from_rows(mode: Mode, rows: &[RepoFileRow]) -> Repositories {
        let files = rows
            .iter()
            .filter_map(|r| {
                let file = parse(r.good.as_deref()?).ok()?;
                Some((r.repo.to_ascii_lowercase(), (r.file.clone(), file)))
            })
            .collect();
        Repositories { mode, files }
    }

    fn of(&self, repo: &str) -> Option<&(String, RepoFile)> {
        self.files.get(&repo.to_ascii_lowercase())
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Whether the repository takes part at all.
    pub fn joined(&self, repo: &str) -> bool {
        self.mode == Mode::All || self.of(repo).is_some()
    }

    pub fn accepts(&self, repo: &str, event: Event) -> bool {
        match self.of(repo) {
            Some((_, file)) => file.wants(event),
            None => self.mode == Mode::All,
        }
    }

    /// The project of a repository: what its file says, else its name.
    pub fn project_of(&self, repo: &str) -> Option<String> {
        self.of(repo)
            .and_then(|(_, f)| f.project.clone())
            .or_else(|| project_of(repo))
    }

    pub fn notify(&self, repo: &str) -> Notify {
        self.of(repo).map(|(_, f)| f.notify).unwrap_or_default()
    }

    fn of_project<'a>(&'a self, project: &'a str) -> impl Iterator<Item = (&'a str, &'a RepoFile)> {
        self.files
            .iter()
            .filter(move |(repo, _)| self.project_of(repo).as_deref() == Some(project))
            .map(|(repo, (_, file))| (repo.as_str(), file))
    }

    /// The tightest limit of messages the repositories of `project` set, and whose it is.
    pub fn per_hour(&self, project: &str) -> Option<(i64, String)> {
        self.of_project(project)
            .filter_map(|(repo, f)| Some((f.limits.messages_per_hour?, repo.to_string())))
            .min()
    }

    /// The resources the files of `project` add.
    pub fn resources(&self, project: &str) -> Vec<String> {
        self.of_project(project)
            .flat_map(|(_, f)| f.resources.iter().cloned())
            .collect()
    }
}

/// A file the service refuses, for the hosts page and `chappe doctor`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepoError {
    pub forge: String,
    pub repo: String,
    pub file: String,
    /// `line N: reason`.
    pub error: String,
}

/// One effective value of a repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepoValue {
    pub name: &'static str,
    pub value: String,
    pub source: String,
}

/// The effective values of one repository (`GET /v1/repository`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepoView {
    pub repo: String,
    /// Whether its events are taken.
    pub joined: bool,
    pub project: Option<String>,
    pub rows: Vec<RepoValue>,
    pub errors: Vec<RepoError>,
}

fn view(policy: &Policy, repo: &str) -> Vec<RepoValue> {
    let repos = policy.repositories();
    let found = repos.of(repo);
    let file = found.map(|(_, f)| f);
    let from_file = |set: bool| match (set, found) {
        (true, Some((name, _))) => name.clone(),
        _ => "default".to_string(),
    };
    let row = |name, value: String, source: String| RepoValue {
        name,
        value,
        source,
    };
    let project = repos.project_of(repo).unwrap_or_default();
    let notify = repos.notify(repo);
    let audience = |told: bool| if told { "author" } else { "none" }.to_string();
    let events: Vec<&str> = Event::ALL
        .into_iter()
        .filter(|e| repos.accepts(repo, *e))
        .map(Event::name)
        .collect();
    let (per_hour, source) = policy.lookup(Some(&project), MAX_PER_HOUR);
    let resources = policy.resources(&project).join(", ");
    let added = file.is_some_and(|f| !f.resources.is_empty());
    vec![
        row(
            "project",
            project,
            from_file(file.is_some_and(|f| f.project.is_some())),
        ),
        row(
            "events",
            events.join(", "),
            from_file(file.is_some_and(|f| f.events.is_some())),
        ),
        row(
            "resources",
            resources,
            if added {
                from_file(true)
            } else {
                "service".to_string()
            },
        ),
        row(
            "limits.messages_per_hour",
            per_hour.to_string(),
            source.label(),
        ),
        row(
            "notify.merged",
            audience(notify.merged()),
            from_file(file.is_some_and(|f| f.notify.merged.is_some())),
        ),
        row(
            "notify.red",
            audience(notify.red()),
            from_file(file.is_some_and(|f| f.notify.red.is_some())),
        ),
        row(
            "notify.conflict",
            audience(notify.conflict()),
            from_file(file.is_some_and(|f| f.notify.conflict.is_some())),
        ),
    ]
}

impl Store {
    pub fn repo_files(&self) -> Result<Vec<RepoFileRow>> {
        self.atomic(|tx| tx.repo_files())
    }

    pub fn put_repo_file(&self, row: &RepoFileRow) -> Result<()> {
        self.atomic(|tx| tx.put_repo_file(row))
    }

    pub fn drop_repo_file(&self, forge: &str, repo: &str) -> Result<()> {
        self.atomic(|tx| tx.drop_repo_file(forge, repo))
    }

    /// Takes the stored files into the policy. The service runs it every few seconds: `forges
    /// sync` may run as a process of its own.
    pub fn reload_repositories(&self) -> Result<()> {
        let rows = self.repo_files()?;
        let repos = Arc::new(Repositories::from_rows(self.repositories_mode(), &rows));
        let policy = self.policy();
        if **policy.repositories() != *repos {
            self.put_policy((*policy).clone().with_repositories(repos));
        }
        Ok(())
    }

    /// The files refused now, by forge and repository.
    pub fn repository_errors(&self) -> Result<Vec<RepoError>> {
        Ok(self
            .repo_files()?
            .into_iter()
            .filter_map(|r| {
                Some(RepoError {
                    forge: r.forge,
                    repo: r.repo,
                    file: r.file,
                    error: r.error?,
                })
            })
            .collect())
    }

    /// The effective values of `repo` (`owner/name`).
    pub fn repository_view(&self, repo: &str) -> Result<RepoView> {
        let repo = repo.to_ascii_lowercase();
        let policy = self.policy();
        let mut errors = self.repository_errors()?;
        errors.retain(|e| e.repo == repo);
        Ok(RepoView {
            joined: policy.repositories().joined(&repo),
            project: policy.repositories().project_of(&repo),
            rows: view(&policy, &repo),
            errors,
            repo,
        })
    }
}

#[cfg(test)]
mod tests;
