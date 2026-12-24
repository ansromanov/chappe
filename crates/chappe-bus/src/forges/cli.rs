//! `chappe-bus forges sync [--apply]` and `chappe-bus github-app create`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use super::config::ForgesConfig;
use super::manifest::{Flow, manifest, router};
use super::service::Hosts;
use crate::config::Config;
use crate::http::UreqClient;
use crate::policy::PolicyFile;
use crate::store::Store;

const CREATE_USAGE: &str = "usage: chappe-bus github-app create --dir DIR [--url HOOKS_URL] [--org ORG] [--name NAME] [--listen 127.0.0.1:8765]";

pub fn sync_args(args: &[&str]) -> Result<bool, String> {
    match args {
        [] => Ok(false),
        ["--apply"] => Ok(true),
        _ => Err("usage: chappe-bus forges sync [--apply] [--renew-hooks]".into()),
    }
}

/// Prints the plan, and carries it out with `--apply`.
pub fn run_sync(args: &[&str]) -> Result<(), String> {
    let renew_hooks = args.contains(&"--renew-hooks");
    let rest: Vec<&str> = args
        .iter()
        .copied()
        .filter(|a| *a != "--renew-hooks")
        .collect();
    let apply = sync_args(&rest)?;
    let config = Config::from_env()?;
    let mut store = Store::open_db(&config.db).map_err(|e| e.to_string())?;
    store.set_repositories_mode(config.forges.repositories);
    store.set_policy(config.policy.clone());
    if let Some(path) = &config.policy_file {
        PolicyFile::new(config.policy.clone()).reload(path, &store)?;
    }
    store.reload_repositories().map_err(|e| e.to_string())?;
    let hosts = Hosts::from_config(&config.forges, config.webhook_secret.as_deref())?;
    if hosts.is_empty() {
        return Err("no forge to sync: set CHAPPE_GITHUB_APP_DIR or CHAPPE_GITEA_URL".into());
    }
    let (mut plan, mut failed) = hosts.sync_all(&store, apply);
    if renew_hooks {
        hosts.renew_hooks(apply, &mut plan, &mut failed);
    }
    if plan.is_empty() {
        println!("nothing to change");
    }
    for line in &plan {
        println!("{line}");
    }
    if !apply && !plan.is_empty() {
        println!("not applied; run with --apply");
    }
    match failed.is_empty() {
        true => Ok(()),
        false => Err(failed.join("; ")),
    }
}

/// The arguments of `github-app create`.
#[derive(Debug)]
pub struct Create {
    pub hooks_url: String,
    pub dir: PathBuf,
    pub org: Option<String>,
    pub name: String,
    pub listen: SocketAddr,
    /// The pages and the API of GitHub.
    pub web: String,
    pub api: String,
}

impl Create {
    pub fn action(&self) -> String {
        match &self.org {
            Some(org) => format!("{}/organizations/{org}/settings/apps/new", self.web),
            None => format!("{}/settings/apps/new", self.web),
        }
    }

    pub fn redirect(&self) -> String {
        format!("http://{}/created", self.listen)
    }
}

pub fn create_args(args: &[&str], env: impl Fn(&str) -> Option<String>) -> Result<Create, String> {
    let mut url = env("CHAPPE_HOOKS_URL");
    // With a list of Apps there is no one directory to write to: `--dir` says which.
    let mut dir = env("CHAPPE_GITHUB_APP_DIR").and_then(|list| {
        let mut dirs = list.split(',').map(str::trim).filter(|d| !d.is_empty());
        match (dirs.next(), dirs.next()) {
            (Some(one), None) => Some(one.to_string()),
            _ => None,
        }
    });
    let mut org = None;
    let mut name = "chappe".to_string();
    let mut listen = "127.0.0.1:8765".to_string();
    for pair in args.chunks(2) {
        let [flag, value] = pair else {
            return Err(CREATE_USAGE.into());
        };
        let value = value.to_string();
        match *flag {
            "--url" => url = Some(value),
            "--dir" => dir = Some(value),
            "--org" => org = Some(value),
            "--name" => name = value,
            "--listen" => listen = value,
            _ => return Err(CREATE_USAGE.into()),
        }
    }
    let forges = ForgesConfig::from_lookup(|k| match k {
        // Only the addresses of GitHub are read here.
        "CHAPPE_GITHUB_WEB_URL" | "CHAPPE_GITHUB_API_URL" => env(k),
        _ => None,
    })?;
    let org_ok = |o: &String| o.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if !org.as_ref().is_none_or(org_ok) {
        return Err("--org: the name of an organization".into());
    }
    Ok(Create {
        hooks_url: url.filter(|u| u.starts_with("https://")).ok_or(
            "--url (or CHAPPE_HOOKS_URL): the https address GitHub reaches the receiver at",
        )?,
        dir: dir.ok_or(CREATE_USAGE)?.into(),
        org,
        name,
        listen: listen
            .parse()
            .map_err(|e| format!("--listen {listen:?}: {e}"))?,
        web: forges.github_web,
        api: forges.github_api,
    })
}

/// Serves the page of the manifest flow until the App is created.
pub async fn run_create(args: &[&str]) -> Result<(), String> {
    let create = create_args(args, |k| std::env::var(k).ok())?;
    let mut random = [0u8; 16];
    rustls::crypto::aws_lc_rs::default_provider()
        .secure_random
        .fill(&mut random)
        .map_err(|_| "no random numbers".to_string())?;
    let (done, mut finished) = tokio::sync::mpsc::channel(1);
    let flow = Flow {
        manifest: manifest(&create.name, &create.hooks_url, &create.redirect()),
        action: create.action(),
        api: create.api.clone(),
        state: random.iter().map(|b| format!("{b:02x}")).collect(),
        dir: create.dir.clone(),
        http: Box::new(UreqClient::new(Duration::from_secs(30))),
        done,
    };
    let listener = tokio::net::TcpListener::bind(create.listen)
        .await
        .map_err(|e| format!("{}: {e}", create.listen))?;
    println!(
        "Open http://{}/ in a browser on this machine (or through an SSH tunnel to it) and confirm.",
        create.listen
    );
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = axum::serve(listener, router(flow)).with_graceful_shutdown(async move {
        let _ = stopped.await;
    });
    let wait = async move {
        let result = finished.recv().await;
        let _ = stop.send(());
        result
    };
    let (served, result) = tokio::join!(server.into_future(), wait);
    served.map_err(|e| e.to_string())?;
    result.unwrap_or_else(|| Err("stopped before the App was created".into()))?;
    println!(
        "written to {}: app-id, private-key.pem, webhook-secret",
        create.dir.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests;
