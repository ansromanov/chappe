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
/// How often the processes of the sessions are reported to the service.
const RUNNING_EVERY: Duration = Duration::from_secs(60);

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

pub struct Host {
    base: String,
    token: String,
    http: Box<dyn HttpClient>,
    adapters: HashMap<String, Box<dyn Adapter>>,
    /// When the processes of the sessions were last reported to the service.
    reported_at: std::sync::Mutex<Option<Instant>>,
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
            setup: None,
            send_setup: AtomicBool::new(true),
        }
    }

    /// The daemon with a setup report, sent once a minute with `running`.
    pub fn with_setup(mut self, setup: SetupReport) -> Host {
        self.setup = Some(setup);
        self
    }

    /// Which sessions have a live process, per tool, if it is time to say (once a
    /// minute: the service needs it to tell a vanished session after two hours,
    /// not at every poll). A tool whose answer is unknown is left out.
    #[cfg(test)]
    fn running(&self) -> Option<serde_json::Value> {
        if self.report_due() {
            self.running_now()
        } else {
            None
        }
    }

    /// Whether a minute has passed since the last report; if so, the next one starts now.
    fn report_due(&self) -> bool {
        let mut at = self.reported_at.lock().unwrap_or_else(|e| e.into_inner());
        if at.is_some_and(|t| t.elapsed() < RUNNING_EVERY) {
            return false;
        }
        *at = Some(Instant::now());
        true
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
        let mut body = json!({ "wait_secs": wait_secs });
        if self.report_due() {
            if let Some(running) = self.running_now() {
                body["running"] = running;
            }
            if let Some(setup) = &self.setup
                && self.send_setup.load(Ordering::Relaxed)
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
mod tests {
    use super::*;
    use http::FakeHttp;

    fn config(pairs: &'static [(&str, &str)]) -> Result<Config, String> {
        Config::from_lookup(|k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| v.to_string())
        })
    }

    #[test]
    fn settings_have_defaults_and_the_token_comes_from_its_file() {
        let dir = std::env::temp_dir().join(format!("host-config-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("chappe")).unwrap();
        std::fs::write(dir.join("chappe/host-token"), "tok-from-file\n").unwrap();
        let d: &'static str = Box::leak(dir.display().to_string().into_boxed_str());
        let c = config(Box::leak(Box::new([
            ("XDG_CONFIG_HOME", d),
            ("HOME", "/home/u"),
            ("CHAPPE_URL", "http://bus.invalid"),
        ])))
        .unwrap();
        assert_eq!(c.token, "tok-from-file");
        assert_eq!(c.url, "http://bus.invalid");
        assert_eq!(c.claude_program, "claude");
        assert_eq!(c.claude_sessions, PathBuf::from("/home/u/.claude/sessions"));
        assert_eq!(c.codex_program, "codex");
        assert_eq!(
            c.codex_locks,
            PathBuf::from("/home/u/.codex/thread-writer-locks")
        );
        assert_eq!(c.wake_timeout, Duration::from_secs(900));
        // On Windows there is no HOME: the home is USERPROFILE, and the token is
        // under %APPDATA%, as the agent's.
        let c = config(Box::leak(Box::new([
            ("APPDATA", d),
            ("USERPROFILE", "/profile/u"),
            ("CHAPPE_URL", "http://bus.invalid"),
        ])))
        .unwrap();
        assert_eq!(c.token, "tok-from-file");
        assert_eq!(
            c.claude_sessions,
            PathBuf::from("/profile/u/.claude/sessions")
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn settings_can_be_overridden_and_bad_ones_are_refused() {
        let c = config(&[
            ("CHAPPE_HOST_TOKEN", " t "),
            ("CHAPPE_URL", "http://x:1"),
            ("CHAPPE_HOST_CLAUDE", "/opt/claude"),
            ("CHAPPE_HOST_CLAUDE_MODEL", "haiku"),
            ("CHAPPE_HOST_CLAUDE_SESSIONS", "/s"),
            ("CHAPPE_HOST_CODEX", "/opt/codex"),
            ("CHAPPE_HOST_CODEX_MODEL", "small"),
            ("CHAPPE_HOST_CODEX_LOCKS", "/l"),
            ("CHAPPE_HOST_WAKE_TIMEOUT_SECS", "60"),
        ])
        .unwrap();
        assert_eq!(
            (c.token.as_str(), c.url.as_str(), c.claude_model.as_deref()),
            ("t", "http://x:1", Some("haiku"))
        );
        assert_eq!(
            (c.claude_program.as_str(), c.wake_timeout),
            ("/opt/claude", Duration::from_secs(60))
        );
        assert_eq!(
            (c.codex_program.as_str(), c.codex_model.as_deref()),
            ("/opt/codex", Some("small"))
        );
        assert_eq!(c.codex_locks, PathBuf::from("/l"));
        assert!(
            config(&[("HOME", "/nonexistent")])
                .unwrap_err()
                .contains("cannot read the host token")
        );
        assert!(
            config(&[
                ("CHAPPE_HOST_TOKEN", "t"),
                ("HOME", "/h"),
                ("CHAPPE_HOST_WAKE_TIMEOUT_SECS", "soon")
            ])
            .is_err()
        );
    }

    struct Lister(&'static str, Option<Vec<String>>);

    impl Adapter for Lister {
        fn tool(&self) -> &str {
            self.0
        }
        fn wake(&self, _: &Job) -> Outcome {
            Outcome::Failed("not here".into())
        }
        fn running(&self) -> Option<Vec<String>> {
            self.1.clone()
        }
    }

    #[test]
    fn the_running_sessions_are_reported_once_a_minute_and_only_for_tools_that_know() {
        let host = Host::new(
            "http://127.0.0.1:1",
            "t".into(),
            vec![
                Box::new(Lister("claude", Some(vec!["s1".into()]))),
                Box::new(Lister("codex", None)),
                Box::new(Lister("opencode", Some(vec![]))),
            ],
        );
        let first = host.running().expect("the first time it is time to say");
        assert_eq!(first, json!({"claude": ["s1"], "opencode": []}));
        assert_eq!(host.running(), None, "not again within a minute");
        // A host whose tools cannot tell says nothing at all.
        let silent = Host::new(
            "http://127.0.0.1:1",
            "t".into(),
            vec![Box::new(Lister("codex", None))],
        );
        assert_eq!(silent.running(), None);
    }

    fn faked(fake: &std::sync::Arc<FakeHttp>, adapters: Vec<Box<dyn Adapter>>) -> Host {
        Host::with_http(
            "http://bus.invalid/",
            "tok".into(),
            adapters,
            Box::new(fake.clone()),
        )
    }

    fn json_body(request: &http::Post) -> serde_json::Value {
        serde_json::from_str(&request.body).unwrap()
    }

    #[test]
    fn a_round_claims_with_the_token_wakes_and_reports_each_job() {
        let job = json!([{
            "id": 7, "handle": "a-1", "tool": "opencode", "session_id": null,
            "worktree": null, "transcript": null, "text": "x", "message_ids": [3]
        }]);
        let fake = std::sync::Arc::new(
            FakeHttp::default()
                .answer(200, &job.to_string())
                .answer(200, "{}"),
        );
        let host = faked(&fake, vec![Box::new(Lister("opencode", Some(vec![])))]);
        assert_eq!(host.work_once(5).unwrap(), 1);
        let sent = fake.sent();
        assert_eq!(
            sent.iter().map(|r| r.url.as_str()).collect::<Vec<_>>(),
            vec![
                "http://bus.invalid/v1/host/claim",
                "http://bus.invalid/v1/host/wakes/7",
            ]
        );
        for r in &sent {
            assert!(
                r.headers
                    .contains(&("Authorization".into(), "Bearer tok".into()))
            );
            assert!(
                r.headers
                    .iter()
                    .any(|(n, v)| n == "Content-Type" && v.starts_with("application/json"))
            );
        }
        assert_eq!(
            json_body(&sent[0]),
            json!({"wait_secs": 5, "running": {"opencode": []}})
        );
        assert_eq!(
            json_body(&sent[1]),
            json!({"outcome": "failed", "reason": "not here"})
        );
    }

    fn with_setup(fake: &std::sync::Arc<FakeHttp>) -> Host {
        faked(fake, vec![Box::new(Lister("claude", Some(vec![])))])
            .with_setup(Arc::new(|| json!({"version": "1", "os": "linux"})))
    }

    #[test]
    fn the_setup_report_goes_with_the_running_report_once_a_minute() {
        let fake = std::sync::Arc::new(FakeHttp::default().answer(200, "[]").answer(200, "[]"));
        let host = with_setup(&fake);
        host.claim(0).unwrap();
        host.claim(0).unwrap();
        let sent = fake.sent();
        assert_eq!(
            json_body(&sent[0]),
            json!({"wait_secs": 0, "running": {"claude": []}, "host": {"version": "1", "os": "linux"}})
        );
        assert_eq!(
            json_body(&sent[1]),
            json!({"wait_secs": 0}),
            "not again within a minute"
        );
        // A daemon whose tools cannot tell what runs still reports its setup.
        let fake = std::sync::Arc::new(FakeHttp::default().answer(200, "[]"));
        faked(&fake, vec![Box::new(Lister("codex", None))])
            .with_setup(Arc::new(|| json!({"os": "linux"})))
            .claim(0)
            .unwrap();
        assert_eq!(
            json_body(&fake.sent()[0]),
            json!({"wait_secs": 0, "host": {"os": "linux"}})
        );
    }

    #[test]
    fn a_service_older_than_the_setup_report_gets_the_claim_again_without_it() {
        let refused = "Failed to deserialize the JSON body into the target type: unknown field `host`, expected `wait_secs` or `running`";
        let fake = std::sync::Arc::new(
            FakeHttp::default()
                .answer(422, refused)
                .answer(200, "[]")
                .answer(200, "[]"),
        );
        let host = with_setup(&fake);
        assert_eq!(host.claim(0).unwrap(), vec![]);
        // The next report would be due: it is not sent again.
        *host.reported_at.lock().unwrap() = None;
        host.claim(0).unwrap();
        let bodies: Vec<_> = fake.sent().iter().map(json_body).collect();
        assert_eq!(
            bodies,
            vec![
                json!({"wait_secs": 0, "running": {"claude": []}, "host": {"version": "1", "os": "linux"}}),
                json!({"wait_secs": 0, "running": {"claude": []}}),
                json!({"wait_secs": 0, "running": {"claude": []}}),
            ]
        );
        // Any other refusal is an error, as before, and the report is kept.
        let fake = std::sync::Arc::new(FakeHttp::default().answer(422, "bad wait_secs"));
        let host = with_setup(&fake);
        assert_eq!(
            host.claim(0).unwrap_err(),
            "the service answered 422: bad wait_secs"
        );
        assert!(host.send_setup.load(Ordering::Relaxed));
    }

    #[test]
    fn each_outcome_is_reported_in_its_shape() {
        let fake = std::sync::Arc::new(
            FakeHttp::default()
                .answer(200, "")
                .answer(200, "")
                .answer(200, "")
                .answer(200, ""),
        );
        let host = faked(&fake, vec![]);
        let job = Job {
            id: 2,
            handle: "a-1".into(),
            tool: "claude".into(),
            session_id: None,
            worktree: None,
            transcript: None,
            text: "x".into(),
            message_ids: vec![4, 5],
        };
        for outcome in [
            Outcome::Delivered("ok".into()),
            Outcome::Deferred("busy".into()),
            Outcome::Unsupported("no".into()),
            Outcome::Failed("bad".into()),
        ] {
            host.report(&job, &outcome).unwrap();
        }
        let bodies: Vec<_> = fake.sent().iter().map(json_body).collect();
        assert_eq!(
            bodies,
            vec![
                json!({"outcome": "delivered", "message_ids": [4, 5]}),
                json!({"outcome": "deferred", "reason": "busy"}),
                json!({"outcome": "unsupported", "reason": "no"}),
                json!({"outcome": "failed", "reason": "bad"}),
            ]
        );
    }

    #[test]
    fn a_refused_token_a_failing_service_and_no_answer_are_errors() {
        let fake = std::sync::Arc::new(
            FakeHttp::default()
                .answer(401, "who")
                .answer(403, "no")
                .answer(500, "boom")
                .fail("connection refused")
                .answer(200, "not json"),
        );
        let host = faked(&fake, vec![]);
        assert_eq!(
            host.claim(0).unwrap_err(),
            "the service refused the host token (401): who"
        );
        assert_eq!(
            host.claim(0).unwrap_err(),
            "the service refused the host token (403): no"
        );
        assert_eq!(host.claim(0).unwrap_err(), "the service answered 500: boom");
        assert_eq!(host.claim(0).unwrap_err(), "connection refused");
        assert!(
            host.claim(0)
                .unwrap_err()
                .starts_with("an unexpected answer to the claim: ")
        );
        // A round whose claim fails reports nothing.
        assert_eq!(fake.sent().len(), 5);
    }

    #[test]
    fn a_tool_without_an_adapter_is_unsupported() {
        let host = Host::new("http://127.0.0.1:1", "t".into(), vec![]);
        let job = Job {
            id: 1,
            handle: "a-1".into(),
            tool: "antigravity".into(),
            session_id: None,
            worktree: None,
            transcript: None,
            text: "x".into(),
            message_ids: vec![1],
        };
        assert_eq!(
            host.wake(&job),
            Outcome::Unsupported("no adapter for antigravity on this machine".into())
        );
    }
}
