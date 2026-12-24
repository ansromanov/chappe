//! `chappe-host`: run it as a user service of the machine. Settings are
//! `CHAPPE_*` variables; see docs-site, "Agent Bus".

use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chappe_host::claude::ClaudeAdapter;
use chappe_host::codex::CodexAdapter;
use chappe_host::setup::RealProbe;
use chappe_host::usage::{Collector, Places};
use chappe_host::{Adapter, Config, Host};

/// Every five minutes; a failure is logged when it is another one than the last time.
fn report_usage(host: &Host, mut collector: Collector) {
    let mut last = String::new();
    loop {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let problem = host
            .report_usage(&mut collector, now)
            .err()
            .unwrap_or_default();
        if !problem.is_empty() && problem != last {
            eprintln!("chappe-host: usage: {problem}");
        }
        last = problem;
        std::thread::sleep(Duration::from_secs(300));
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["--version"] {
        println!("chappe-host {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    // An ignored argument would start a second daemon.
    if !args.is_empty() {
        eprintln!("usage: chappe-host [--version]  (settings are CHAPPE_* variables)");
        return ExitCode::from(2);
    }
    let config = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("chappe-host: {e}");
            return ExitCode::FAILURE;
        }
    };
    let adapters: Vec<Box<dyn Adapter>> = vec![
        Box::new(
            ClaudeAdapter::new(
                config.claude_program.clone(),
                config.claude_model.clone(),
                config.claude_sessions.clone(),
                config.wake_timeout,
            )
            .with_client(config.client.clone()),
        ),
        Box::new(CodexAdapter::new(
            config.codex_program.clone(),
            config.codex_model.clone(),
            config.codex_locks.clone(),
            config.wake_timeout,
        )),
    ];
    eprintln!(
        "chappe-host: serving {} for the tools: claude, codex",
        config.url
    );
    // The service manager stops the process with a signal; a wake in progress is
    // leased on the service for ten minutes and then taken again.
    let usage_off = std::env::var("CHAPPE_HOST_USAGE").is_ok_and(|v| v == "off");
    let places = Places::from_lookup(|k| std::env::var(k).ok()).filter(|_| !usage_off);
    if let Some(places) = places {
        let (url, token) = (config.url.clone(), config.token.clone());
        std::thread::spawn(move || {
            let host = Host::new(&url, token, Vec::new());
            report_usage(&host, Collector::open(places))
        });
    }
    let inputs = config.setup_inputs();
    let setup: chappe_host::SetupReport =
        Arc::new(move || chappe_host::setup::report(&inputs, &RealProbe));
    Host::new(&config.url, config.token, adapters)
        .with_setup(setup)
        .with_report_every(config.report_every)
        .run(&AtomicBool::new(false));
    ExitCode::SUCCESS
}
