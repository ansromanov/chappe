//! `chappe-host`: the daemon of a machine that wakes idle sessions.
//!
//! It asks the service, over HTTPS with a token named `<machine>.host`, for the
//! sessions of its machine that have to be woken, does the waking with the
//! tool's own command (one adapter per tool), and reports how it went. The
//! service never reaches a machine; the daemon only ever runs a fixed command
//! with the message on standard input.

pub mod claude;
pub mod codex;
pub mod command;
mod http;
pub mod runner;
pub mod setup;
mod token_path;
pub mod usage;
pub use token_path::host_token_candidates;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::json;

use http::{HttpClient, Post, UreqClient};

/// How long one request to the service may take; a poll waits up to 25 s of it.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
const POLL_WAIT_SECS: u64 = 25;
/// How often the processes of the sessions are reported to the service, unless
/// `CHAPPE_HOST_REPORT_SECS` says otherwise: a closed session is noticed this fast.
const RUNNING_EVERY: Duration = Duration::from_secs(5);
/// How often the setup report goes with it.
const SETUP_EVERY: Duration = Duration::from_secs(60);

/// A session to wake.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Job {
    pub id: i64,
    pub handle: String,
    pub tool: String,
    pub session_id: Option<String>,
    pub worktree: Option<String>,
    pub transcript: Option<String>,
    /// The waiting messages, each under its fixed header.
    pub text: String,
    pub message_ids: Vec<i64>,
}

/// How a wake went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The session was woken and has the messages; the text is for the log.
    Delivered(String),
    /// Not now: busy, waiting for the owner, or possibly open elsewhere.
    Deferred(String),
    /// This machine cannot wake sessions of this tool.
    Unsupported(String),
    Failed(String),
}

impl Outcome {
    fn name(&self) -> &'static str {
        match self {
            Outcome::Delivered(_) => "delivered",
            Outcome::Deferred(_) => "deferred",
            Outcome::Unsupported(_) => "unsupported",
            Outcome::Failed(_) => "failed",
        }
    }

    fn detail(&self) -> &str {
        match self {
            Outcome::Delivered(d)
            | Outcome::Deferred(d)
            | Outcome::Unsupported(d)
            | Outcome::Failed(d) => d,
        }
    }
}

/// Wakes the sessions of one tool.
pub trait Adapter {
    fn tool(&self) -> &str;
    fn wake(&self, job: &Job) -> Outcome;
    /// The ids of the sessions of this tool that a live process holds on this
    /// machine, for the service to tell which sessions are gone. `None` when that
    /// cannot be told (an unreadable directory): the service then assumes nothing.
    fn running(&self) -> Option<Vec<String>> {
        None
    }
}

/// Settings, from environment variables.
#[derive(Debug)]
pub struct Config {
    pub url: String,
    pub token: String,
    pub claude_program: String,
    pub claude_model: Option<String>,
    pub claude_sessions: PathBuf,
    pub codex_program: String,
    pub codex_model: Option<String>,
    /// `~/.codex/thread-writer-locks`: which threads a process writes.
    pub codex_locks: PathBuf,
    pub wake_timeout: Duration,
    /// How often the processes of the sessions are reported.
    pub report_every: Duration,
    /// The installed `chappe`, which a woken run may call by its path.
    pub client: PathBuf,
    /// The file the token was read from; `None` when it came from `CHAPPE_HOST_TOKEN`.
    pub token_file: Option<PathBuf>,
    /// `chappe`'s settings directory, where the agent tokens are.
    pub config_dir: Option<PathBuf>,
    /// Claude Code's settings, where the Wait hook is configured.
    pub claude_settings: Option<PathBuf>,
}

impl Config {
    pub fn from_env() -> Result<Config, String> {
        Config::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Config, String> {
        let get = |k: &str| get(k).filter(|v| !v.is_empty());
        let home = get("HOME").or_else(|| get("USERPROFILE"));
        let config_dir = get("XDG_CONFIG_HOME")
            .or_else(|| get("APPDATA"))
            .or_else(|| home.as_ref().map(|h| format!("{h}/.config")))
            .map(|d| PathBuf::from(d).join("chappe"));
        let claude_settings = get("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| PathBuf::from(h).join(".claude")))
            .map(|d| d.join("settings.json"));
        let mut token_file = None;
        let token = match (get("CHAPPE_HOST_TOKEN"), get("CHAPPE_HOST_TOKEN_FILE")) {
            (Some(t), _) => t,
            (None, file) => {
                let path = file
                    .or_else(|| {
                        let found = host_token_candidates(
                            get("XDG_CONFIG_HOME").as_deref(),
                            get("APPDATA").as_deref(),
                            home.as_deref(),
                        );
                        // The first that exists; else the first, for the error message.
                        found
                            .iter()
                            .find(|p| std::path::Path::new(p).is_file())
                            .or(found.first())
                            .cloned()
                    })
                    .ok_or("no token: set CHAPPE_HOST_TOKEN_FILE")?;
                let text = std::fs::read_to_string(&path)
                    .map_err(|e| format!("cannot read the host token {path}: {e}"))?;
                token_file = Some(PathBuf::from(path));
                text
            }
        };
        let token = token.trim().to_string();
        if token.is_empty() {
            return Err("the host token is empty".into());
        }
        let secs = match get("CHAPPE_HOST_WAKE_TIMEOUT_SECS") {
            Some(s) => s
                .parse()
                .map_err(|_| format!("CHAPPE_HOST_WAKE_TIMEOUT_SECS {s:?}: a number of seconds"))?,
            None => 900,
        };
        Ok(Config {
            url: get("CHAPPE_URL").ok_or("no service address: set CHAPPE_URL")?,
            token,
            claude_program: get("CHAPPE_HOST_CLAUDE").unwrap_or_else(|| "claude".into()),
            claude_model: get("CHAPPE_HOST_CLAUDE_MODEL"),
            claude_sessions: get("CHAPPE_HOST_CLAUDE_SESSIONS")
                .map(PathBuf::from)
                .or_else(|| {
                    home.clone()
                        .map(|h| PathBuf::from(h).join(".claude").join("sessions"))
                })
                .ok_or("no HOME: set CHAPPE_HOST_CLAUDE_SESSIONS")?,
            codex_program: get("CHAPPE_HOST_CODEX").unwrap_or_else(|| "codex".into()),
            codex_model: get("CHAPPE_HOST_CODEX_MODEL"),
            codex_locks: get("CHAPPE_HOST_CODEX_LOCKS")
                .map(PathBuf::from)
                .or_else(|| {
                    get("CODEX_HOME")
                        .or_else(|| home.map(|h| format!("{h}/.codex")))
                        .map(|d| PathBuf::from(d).join("thread-writer-locks"))
                })
                .ok_or("no HOME: set CHAPPE_HOST_CODEX_LOCKS")?,
            wake_timeout: Duration::from_secs(secs),
            report_every: match get("CHAPPE_HOST_REPORT_SECS") {
                Some(v) => Duration::from_secs(
                    v.parse()
                        .map_err(|_| "CHAPPE_HOST_REPORT_SECS: a number of seconds")?,
                ),
                None => RUNNING_EVERY,
            },
            client: get("CHAPPE_HOST_CLIENT")
                .map(PathBuf::from)
                .unwrap_or_else(claude::default_client),
            token_file,
            config_dir,
            claude_settings,
        })
    }

    /// What the setup report of the daemon looks at, for the tools it serves.
    pub fn setup_inputs(&self) -> setup::Inputs {
        setup::Inputs {
            tools: vec![
                ("claude".into(), self.claude_program.clone()),
                ("codex".into(), self.codex_program.clone()),
            ],
            host_token_file: self.token_file.clone(),
            config_dir: self.config_dir.clone(),
            claude_settings: self.claude_settings.clone(),
        }
    }
}

/// The text of a successful answer, or the error it is.
fn answer(status: u16, text: String) -> Result<String, String> {
    match status {
        200..=299 => Ok(text),
        401 | 403 => Err(format!(
            "the service refused the host token ({status}): {text}"
        )),
        _ => Err(format!("the service answered {status}: {text}")),
    }
}

/// Whether `every` has passed since `at`; if so, the next period starts now.
fn due(at: &std::sync::Mutex<Option<Instant>>, every: Duration) -> bool {
    let mut at = at.lock().unwrap_or_else(|e| e.into_inner());
    if at.is_some_and(|t| t.elapsed() < every) {
        return false;
    }
    *at = Some(Instant::now());
    true
}

pub struct Host {
    base: String,
    token: String,
    http: Box<dyn HttpClient>,
    adapters: HashMap<String, Box<dyn Adapter>>,
    /// When the processes of the sessions were last reported to the service.
    reported_at: std::sync::Mutex<Option<Instant>>,
    report_every: Duration,
    /// When the setup report was last sent.
    setup_at: std::sync::Mutex<Option<Instant>>,
    /// Makes the setup report sent with `running` (ADR 0005 of the service).
    setup: Option<SetupReport>,
    /// Cleared when the service refused the report as an unknown field (an older service):
    /// the daemon then stops sending it until it restarts.
    send_setup: AtomicBool,
}

/// Makes the setup report of the machine.
pub type SetupReport = Arc<dyn Fn() -> serde_json::Value + Send + Sync>;

impl Host {
    pub fn new(base: &str, token: String, adapters: Vec<Box<dyn Adapter>>) -> Host {
        let http = Box::new(UreqClient::new(REQUEST_TIMEOUT));
        Host::with_http(base, token, adapters, http)
    }

    pub(crate) fn with_http(
        base: &str,
        token: String,
        adapters: Vec<Box<dyn Adapter>>,
        http: Box<dyn HttpClient>,
    ) -> Host {
        Host {
            base: base.trim_end_matches('/').to_string(),
            token,
            http,
            adapters: adapters
                .into_iter()
                .map(|a| (a.tool().to_string(), a))
                .collect(),
            reported_at: std::sync::Mutex::new(None),
            report_every: RUNNING_EVERY,
            setup_at: std::sync::Mutex::new(None),
            setup: None,
            send_setup: AtomicBool::new(true),
        }
    }

    /// How often the processes of the sessions are reported.
    pub fn with_report_every(mut self, every: Duration) -> Host {
        self.report_every = every;
        self
    }

    /// The daemon with a setup report, sent once a minute with `running`.
    pub fn with_setup(mut self, setup: SetupReport) -> Host {
        self.setup = Some(setup);
        self
    }

    /// Which sessions have a live process, per tool, if it is time to say: the service needs
    /// it to tell a closed session. A tool whose answer is unknown is left out.
    #[cfg(test)]
    fn running(&self) -> Option<serde_json::Value> {
        if self.report_due() {
            self.running_now()
        } else {
            None
        }
    }

    /// Whether it is time for the next report; if so, the next one starts now.
    fn report_due(&self) -> bool {
        due(&self.reported_at, self.report_every)
    }

    fn running_now(&self) -> Option<serde_json::Value> {
        let mut running = serde_json::Map::new();
        for (tool, adapter) in &self.adapters {
            if let Some(ids) = adapter.running() {
                running.insert(tool.clone(), json!(ids));
            }
        }
        (!running.is_empty()).then_some(serde_json::Value::Object(running))
    }

    fn post(&self, path: &str, body: serde_json::Value) -> Result<String, String> {
        let (status, text) = self.send(path, body)?;
        answer(status, text)
    }

    /// Any answer of the service, with its status.
    fn send(&self, path: &str, body: serde_json::Value) -> Result<(u16, String), String> {
        // As `ureq`'s `send_json` did: pretty JSON, UTF-8.
        let body = serde_json::to_string_pretty(&body).map_err(|e| e.to_string())?;
        let response = self.http.send(&Post {
            url: format!("{}{path}", self.base),
            headers: vec![
                ("Authorization".into(), format!("Bearer {}", self.token)),
                (
                    "Content-Type".into(),
                    "application/json; charset=utf-8".into(),
                ),
            ],
            body,
        })?;
        Ok((response.status, response.body))
    }

    /// Reads the usage logs and reports what changed, when the service has usage on.
    pub fn report_usage(&self, collector: &mut usage::Collector, now: i64) -> Result<(), String> {
        let settings = self.post("/v1/host/usage/settings", json!({}))?;
        let settings: serde_json::Value =
            serde_json::from_str(&settings).map_err(|e| e.to_string())?;
        let Some(salt) = settings["salt"]
            .as_str()
            .filter(|_| settings["enabled"] == true)
        else {
            return Ok(());
        };
        collector.collect(now);
        for report in collector.reports(salt) {
            self.post("/v1/host/usage", report)?;
        }
        collector.sent();
        collector.save();
        Ok(())
    }

    /// The wakes to carry out now; with `wait_secs` the service waits for one.
    pub fn claim(&self, wait_secs: u64) -> Result<Vec<Job>, String> {
        // Not longer than until the next report is due.
        let wait_secs = wait_secs.min(self.report_every.as_secs().max(1));
        let mut body = json!({ "wait_secs": wait_secs });
        if self.report_due() {
            if let Some(running) = self.running_now() {
                body["running"] = running;
            }
            if let Some(setup) = &self.setup
                && self.send_setup.load(Ordering::Relaxed)
                && due(&self.setup_at, SETUP_EVERY)
            {
                body["host"] = setup();
            }
        }
        let text = match self.send("/v1/host/claim", body.clone())? {
            // A service older than the setup report refuses the field: the claim goes again
            // without it, and the report is not sent again.
            (422, text) if body.get("host").is_some() && text.contains("unknown field `host`") => {
                eprintln!(
                    "chappe-host: the service does not take the setup report; not sending it"
                );
                self.send_setup.store(false, Ordering::Relaxed);
                if let Some(o) = body.as_object_mut() {
                    o.remove("host");
                }
                self.post("/v1/host/claim", body)?
            }
            (status, text) => answer(status, text)?,
        };
        serde_json::from_str(&text).map_err(|e| format!("an unexpected answer to the claim: {e}"))
    }

    pub fn report(&self, job: &Job, outcome: &Outcome) -> Result<(), String> {
        let body = match outcome {
            Outcome::Delivered(_) => {
                json!({"outcome": "delivered", "message_ids": job.message_ids})
            }
            Outcome::Deferred(r) => json!({"outcome": "deferred", "reason": r}),
            Outcome::Unsupported(r) => json!({"outcome": "unsupported", "reason": r}),
            Outcome::Failed(r) => json!({"outcome": "failed", "reason": r}),
        };
        self.post(&format!("/v1/host/wakes/{}", job.id), body)
            .map(|_| ())
    }

    /// Wakes one session with the adapter of its tool.
    pub fn wake(&self, job: &Job) -> Outcome {
        match self.adapters.get(&job.tool) {
            Some(adapter) => adapter.wake(job),
            None => Outcome::Unsupported(format!("no adapter for {} on this machine", job.tool)),
        }
    }

    /// One round: claim, wake, report. Returns how many wakes were handled.
    pub fn work_once(&self, wait_secs: u64) -> Result<usize, String> {
        let jobs = self.claim(wait_secs)?;
        for job in &jobs {
            let outcome = self.wake(job);
            // Never the text of a message: who, how, and the reason.
            eprintln!(
                "chappe-host: wake #{} of {} ({}): {} {}",
                job.id,
                job.handle,
                job.tool,
                outcome.name(),
                outcome.detail()
            );
            if let Err(e) = self.report(job, &outcome) {
                eprintln!("chappe-host: could not report wake #{}: {e}", job.id);
            }
        }
        Ok(jobs.len())
    }

    /// Works until `stop` is set; a service that is down is waited for.
    pub fn run(&self, stop: &AtomicBool) {
        let mut pause = 1;
        while !stop.load(Ordering::Relaxed) {
            match self.work_once(POLL_WAIT_SECS) {
                Ok(_) => pause = 1,
                Err(e) => {
                    eprintln!("chappe-host: {e}; trying again in {pause} s");
                    std::thread::sleep(Duration::from_secs(pause));
                    pause = (pause * 2).min(60);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
