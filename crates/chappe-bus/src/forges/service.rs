//! The service's side of the forges: the clients its settings describe, one `sync` of all, the
//! poll for deliveries, and the loops that run them.

use std::time::Instant;

use super::apps::GitHubApps;
use super::config::{ForgesConfig, GitHubSettings, read_secret};
use super::gitea::Gitea;
use super::github::{AppCreds, GitHubApp};
use super::{RepoHost, renew, sync};
use crate::forge::{Delivery, GitHub};
use crate::http::UreqClient;
use crate::store::{Store, now};
use crate::web::Shared;

#[derive(Default)]
pub struct Hosts {
    pub github: Option<GitHubApps>,
    pub gitea: Option<Gitea>,
}

impl Hosts {
    pub fn from_config(config: &ForgesConfig, secret: Option<&str>) -> Result<Hosts, String> {
        let client = || Box::new(UreqClient::new(config.timeout));
        let github = match &config.github {
            None => None,
            Some(g) => {
                let mut apps = Vec::new();
                for dir in &g.dirs {
                    let read = |name| GitHubSettings::read(dir, name);
                    let creds = AppCreds::new(&read("app-id")?, &read("private-key.pem")?)
                        .map_err(|e| format!("{}: {e}", dir.display()))?;
                    let app = GitHubApp::new(&config.github_api, creds, client(), now);
                    apps.push((dir.display().to_string(), app));
                }
                Some(GitHubApps::new(apps))
            }
        };
        let gitea = match (&config.gitea, &config.hooks_url) {
            (Some(g), Some(hooks)) => {
                let token = read_secret("CHAPPE_GITEA_TOKEN_FILE", &g.token_file)?;
                let secret = secret.ok_or("CHAPPE_GITEA_URL needs the webhook secret")?;
                let hook = format!("{hooks}/hooks/gitea");
                Some(Gitea::new(&g.url, &token, &hook, secret, client()))
            }
            _ => None,
        };
        Ok(Hosts { github, gitea })
    }

    pub fn is_empty(&self) -> bool {
        self.github.is_none() && self.gitea.is_none()
    }

    /// Gives the webhooks of ours in every Gitea repository the current secret. A GitHub App
    /// has one webhook, whose secret is changed in the App's settings.
    pub fn renew_hooks(&self, apply: bool, plan: &mut Vec<String>, failed: &mut Vec<String>) {
        if let Some(gitea) = &self.gitea {
            match renew(gitea, apply) {
                Ok(lines) => plan.extend(lines.iter().map(|l| format!("gitea {l}"))),
                Err(e) => failed.push(format!("gitea: {e}")),
            }
        }
    }

    /// One `sync` of every forge: the lines of the plan, and why a forge could not be read.
    pub fn sync_all(&self, store: &Store, apply: bool) -> (Vec<String>, Vec<String>) {
        let hosts: [Option<&dyn RepoHost>; 2] = [
            self.github.as_ref().map(|h| h as &dyn RepoHost),
            self.gitea.as_ref().map(|h| h as &dyn RepoHost),
        ];
        let (mut plan, mut failed) = (Vec::new(), Vec::new());
        for host in hosts.into_iter().flatten() {
            match sync(store, host, apply, now()) {
                Ok(lines) => plan.extend(lines.iter().map(|l| format!("{} {l}", host.forge()))),
                Err(e) => failed.push(format!("{}: {e}", host.forge())),
            }
        }
        (plan, failed)
    }
}

/// Takes the App's deliveries since `cursor`, as if they had come as webhooks.
pub fn poll(state: &Shared, app: &GitHubApp, cursor: &mut i64) -> Result<(), String> {
    let (deliveries, last) = app.deliveries(*cursor)?;
    for d in deliveries {
        let delivery = Delivery {
            id: d.id,
            event: d.event,
        };
        crate::hooks::take(state, &GitHub, &delivery, &d.payload);
    }
    *cursor = last;
    Ok(())
}

/// Runs `sync` every `sync_every`, and the poll every `poll_every` when the App is set to
/// it. On threads of their own: the calls to a forge block.
pub fn spawn(state: Shared, hosts: Hosts, config: &ForgesConfig) {
    let polling = config.github.as_ref().is_some_and(|g| g.poll);
    let (sync_every, poll_every) = (config.sync_every, config.poll_every);
    if hosts.is_empty() {
        return;
    }
    tokio::spawn(async move {
        let mut hosts = hosts;
        // One for each App: the numbers of deliveries are of its own webhook.
        let mut cursors = vec![0; hosts.github.as_ref().map_or(0, |g| g.apps().count())];
        let step = if polling {
            poll_every.min(sync_every)
        } else {
            sync_every
        };
        let mut tick = tokio::time::interval(step);
        // When each was run last.
        let (mut synced, mut polled) = (None::<Instant>, None::<Instant>);
        loop {
            tick.tick().await;
            let now = Instant::now();
            let due = |last: Option<Instant>, every| last.is_none_or(|l| now - l >= every);
            let sync_due = due(synced, sync_every);
            let poll_due = polling && due(polled, poll_every);
            if sync_due {
                synced = Some(now);
            }
            if poll_due {
                polled = Some(now);
            }
            let state = state.clone();
            let done = tokio::task::spawn_blocking(move || {
                if sync_due {
                    let (plan, failed) = hosts.sync_all(&state.store, true);
                    for line in plan {
                        eprintln!("chappe-bus: forges: {line}");
                    }
                    for why in failed {
                        eprintln!("chappe-bus: forges: {why}");
                    }
                }
                if poll_due && let Some(apps) = &hosts.github {
                    // An App that fails does not hold back the others.
                    for ((name, app), cursor) in apps.apps().zip(&mut cursors) {
                        if let Err(e) = poll(&state, app, cursor) {
                            eprintln!("chappe-bus: poll: {name}: {e}");
                        }
                    }
                }
                (hosts, cursors)
            })
            .await;
            match done {
                Ok(back) => (hosts, cursors) = back,
                Err(e) => return eprintln!("chappe-bus: forges: {e}"),
            }
        }
    });
}

#[cfg(test)]
mod tests;
