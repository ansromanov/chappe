//! `chappe-bus` serves the page and the agent interface.
//! `chappe-bus backup <file>` writes a consistent copy of the database.
//! `chappe-bus migrate-db --from <file>` copies a SQLite database into PostgreSQL.
//! `chappe-bus prune [--all]` deletes old messages, keeping their numbers for the stats.
//! `chappe-bus forges sync [--apply]` and `chappe-bus github-app create` connect the forges.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use chappe_bus::auth;
use chappe_bus::config::Config;
use chappe_bus::forges::config::GitHubSettings;
use chappe_bus::forges::{cli, service};
use chappe_bus::policy::{PolicyFile, RETENTION};
use chappe_bus::store::Store;
use chappe_bus::web::{AppState, serve as serve_web};
use tokio::net::TcpListener;
use tokio::sync::watch;

const USAGE: &str = "usage: chappe-bus            run the service (settings in CHAPPE_* variables)\n       chappe-bus backup FILE  copy the database to FILE, which must not exist\n       chappe-bus migrate-db --from SQLITE_FILE [--to URL | --to-env VAR]\n                               copy a SQLite database into an empty PostgreSQL database\n                               (URL by default from CHAPPE_MIGRATE_TO)\n       chappe-bus prune [--all]\n                               delete the messages older than CHAPPE_RETENTION (default 14d), or with\n                               --all every message nobody waits on; the numbers of /stats and /metrics stay\n       chappe-bus forges sync [--apply] [--renew-hooks]\n                               read .chappe.yaml of every repository and print, or apply, the plan\n       chappe-bus github-app create --dir DIR [--url HOOKS_URL] [--org ORG]\n                               create the GitHub App by the manifest flow";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => serve().await,
        ["backup", dest] => backup(Path::new(dest)),
        ["migrate-db", rest @ ..] => chappe_bus::migrate::run(rest, |k| std::env::var(k).ok())
            .map(|out| print!("{out}"))
            .map_err(Into::into),
        ["prune", rest @ ..] => prune(rest),
        ["forges", "sync", rest @ ..] => cli::run_sync(rest).map_err(Into::into),
        ["github-app", "create", rest @ ..] => cli::run_create(rest).await.map_err(Into::into),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("chappe-bus: {e}");
            ExitCode::FAILURE
        }
    }
}

fn backup(dest: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env()?;
    Store::open_db(&config.db)?.backup_to(dest)?;
    println!("database copied to {}", dest.display());
    Ok(())
}

fn prune(args: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env()?;
    let store = Store::open_db(&config.db)?;
    store.set_policy(config.policy.clone());
    if let Some(path) = &config.policy_file {
        PolicyFile::new(config.policy.clone()).reload(path, &store)?;
    }
    let out = chappe_bus::retention::run(
        args,
        &store,
        store.policy().global(RETENTION),
        chappe_bus::store::now(),
    )?;
    print!("{out}");
    Ok(())
}

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env()?;
    let mut store = Store::open_db(&config.db)?;
    store.set_steward_tools(&config.steward_tools, chappe_bus::store::now())?;
    store.set_quiet_after(config.quiet_after_secs);
    store.set_usage(config.usage, config.usage_file.clone());
    store.set_dashboard(config.test_projects.clone(), config.language);
    config.policy.apply_globals();
    store.set_policy(config.policy.clone());
    let mut policy_file = PolicyFile::new(config.policy.clone());
    if let Some(path) = &config.policy_file {
        policy_file.reload(path, &store)?;
    }
    store.set_expected_machines(&config.expected_machines);
    store.ensure_projects(&config.projects)?;
    store.set_repositories_mode(config.forges.repositories);
    store.reload_repositories()?;
    let hosts = service::Hosts::from_config(&config.forges, config.webhook_secret.as_deref())?;
    let github_secrets = match &config.forges.github {
        Some(apps) => apps
            .dirs
            .iter()
            .map(|dir| GitHubSettings::read(dir, "webhook-secret"))
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    let tokens = match &config.tokens_dir {
        Some(dir) => {
            let sync = store.sync_tokens(&auth::load_dir(dir)?)?;
            format!("tokens +{} ~{} -{}", sync.added, sync.rotated, sync.removed)
        }
        None => "no token directory, agents cannot authenticate".to_string(),
    };

    if let Some(url) = &config.forge_url {
        chappe_bus::links::set_forge_url(url);
    }
    let (stop, shutdown) = watch::channel(false);
    let state = AppState::with_secrets(
        store,
        shutdown,
        config.webhook_secret.clone(),
        github_secrets,
    );
    let listener = TcpListener::bind(config.listen).await?;
    eprintln!(
        "chappe-bus: listening on {}, database {}, schema v{}, projects {}, {tokens}, forge webhooks {}",
        config.listen,
        config.db.describe(),
        state.store.schema_version()?,
        config.projects.join(","),
        if config.webhook_secret.is_some() {
            "on"
        } else {
            "off"
        },
    );
    if let Some(addr) = config.metrics_listen {
        let scraper = TcpListener::bind(addr).await?;
        eprintln!("chappe-bus: metrics on {addr} (/metrics only; keep this port off the ingress)");
        let router = chappe_bus::metrics::router(state.clone());
        tokio::spawn(async move {
            if let Err(e) = axum::serve(scraper, router).await {
                eprintln!("chappe-bus: metrics listener: {e}");
            }
        });
    }
    if let Some(addr) = config.forges.hooks_listen {
        let public = TcpListener::bind(addr).await?;
        eprintln!("chappe-bus: webhooks on {addr} (/hooks/* only)");
        let router = chappe_bus::web::hooks_router(state.clone());
        tokio::spawn(async move {
            if let Err(e) = axum::serve(public, router).await {
                eprintln!("chappe-bus: webhook listener: {e}");
            }
        });
    }
    state.set_max_hook_body(config.forges.max_body);
    service::spawn(state.clone(), hosts, &config.forges);
    tokio::spawn(digests(state.clone()));
    tokio::spawn(coordination(state.clone()));
    if let Some(path) = config.policy_file.clone() {
        tokio::spawn(reload_policy(state.clone(), path, policy_file));
    }
    serve_web(listener, state, async move {
        wait_for_signal().await;
        eprintln!("chappe-bus: shutting down");
        let _ = stop.send(true);
    })
    .await?;
    Ok(())
}

/// Takes a changed policy file into force, without a restart.
async fn reload_policy(state: chappe_bus::web::Shared, path: PathBuf, mut file: PolicyFile) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
    loop {
        tick.tick().await;
        // A rejected file is logged by the reload; the previous policy stays.
        let _ = file.reload(&path, &state.store);
    }
}

/// Ends leases that ran out, gives queued ones and reports quiets past their deadline.
async fn coordination(state: chappe_bus::web::Shared) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
    loop {
        tick.tick().await;
        // `forges sync` may have run as a process of its own.
        if let Err(e) = state.store.reload_repositories() {
            eprintln!("chappe-bus: repository files: {e}");
        }
        match state.store.sweep_coordination(chappe_bus::store::now()) {
            Ok(pages) => pages.into_iter().for_each(|p| state.notify(p)),
            Err(e) => eprintln!("chappe-bus: coordination sweep: {e}"),
        }
    }
}

/// The service's periodic work: queue and offer sweeps, the digest of a finished day (once, a
/// few minutes into the next one) and the deletion of messages past their retention.
async fn digests(state: chappe_bus::web::Shared) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(600));
    loop {
        tick.tick().await;
        if let Err(e) = state.store.sweep_queue(chappe_bus::store::now()) {
            eprintln!("chappe-bus: queue sweep: {e}");
        }
        // Offered notices nobody took reach the owner; checkpoints and sends sweep them too.
        match state.store.sweep_offers(chappe_bus::store::now()) {
            Ok(topics) => topics.into_iter().for_each(|t| state.notify(t)),
            Err(e) => eprintln!("chappe-bus: offer sweep: {e}"),
        }
        match state.store.post_digests(chappe_bus::store::now()) {
            Ok(pages) => pages.into_iter().for_each(|p| state.notify(p)),
            Err(e) => eprintln!("chappe-bus: digest: {e}"),
        }
        if let Err(e) = state.store.roll_up_usage(chappe_bus::store::now()) {
            eprintln!("chappe-bus: usage rollup: {e}");
        }
        // After the digest, which counts the day just ended. On a thread of its own: the
        // transactions are short, but they must not hold up this runtime.
        let pruning = state.clone();
        let result = tokio::task::spawn_blocking(move || {
            pruning.store.prune_messages(
                chappe_bus::store::now(),
                pruning.store.policy().global(RETENTION),
            )
        })
        .await;
        match result {
            Ok(Ok(done)) if done.deleted == 0 => {}
            Ok(Ok(done)) => eprintln!("chappe-bus: retention: deleted {} messages", done.deleted),
            Ok(Err(e)) => eprintln!("chappe-bus: retention: {e}"),
            Err(e) => eprintln!("chappe-bus: retention: {e}"),
        }
    }
}

#[cfg(unix)]
async fn wait_for_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut term), Ok(mut int)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) else {
        // Without signal handlers the process is still stopped by SIGKILL.
        return std::future::pending().await;
    };
    tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
}

#[cfg(not(unix))]
async fn wait_for_signal() {
    // Ctrl-C (and Ctrl-Break) is all a console process gets on Windows.
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}
