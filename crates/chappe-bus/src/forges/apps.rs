//! Several GitHub Apps read as one forge. A private App installs only on the account that owns
//! it, so each account has its own. One `sync` sees them all: a repository that one App does
//! not list is not gone while another does.

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use super::github::GitHubApp;
use super::{RepoHost, RepoInfo};

pub struct GitHubApps {
    /// The name each App is told apart by in errors (its directory), and the App.
    apps: Vec<(String, GitHubApp)>,
    /// Which App listed each repository last.
    owners: Mutex<BTreeMap<String, usize>>,
}

impl GitHubApps {
    pub fn new(apps: Vec<(String, GitHubApp)>) -> GitHubApps {
        GitHubApps {
            apps,
            owners: Mutex::default(),
        }
    }

    pub fn apps(&self) -> impl Iterator<Item = (&str, &GitHubApp)> {
        self.apps.iter().map(|(name, app)| (name.as_str(), app))
    }
}

impl RepoHost for GitHubApps {
    fn forge(&self) -> &'static str {
        "github"
    }

    /// The repositories of every App. One that cannot be listed fails the whole list: a
    /// partial one would read as repositories gone.
    fn repositories(&self) -> Result<Vec<RepoInfo>, String> {
        let mut owners = BTreeMap::new();
        let mut out = Vec::new();
        for (i, (name, app)) in self.apps.iter().enumerate() {
            let repos = app.repositories().map_err(|e| format!("{name}: {e}"))?;
            for repo in repos {
                // Seen by two Apps: read once, with the later one's token.
                if owners.insert(repo.full_name.clone(), i).is_none() {
                    out.push(repo);
                }
            }
        }
        *self.owners.lock().unwrap_or_else(PoisonError::into_inner) = owners;
        Ok(out)
    }

    fn file(&self, repo: &RepoInfo, path: &str) -> Result<Option<String>, String> {
        let owner = self
            .owners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&repo.full_name)
            .copied()
            .ok_or("the repository was not listed")?;
        self.apps[owner].1.file(repo, path)
    }
}
