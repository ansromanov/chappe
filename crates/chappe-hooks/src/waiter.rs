//! `chappe hook claude Wait`: the waiter of a Claude Code session.
//!
//! It runs as an `asyncRewake` hook on `Stop` and `SessionStart`: in the
//! background, while the session is idle. It asks the service (`POST /v1/wait`)
//! again and again whether something should wake the session; when an ask comes,
//! it prints the messages on standard error and exits with 2, which makes Claude
//! Code start a turn with them. Otherwise it ends quietly (exit 0, nothing
//! printed):
//!
//! - when its lifetime is over (just under the hook's timeout);
//! - when a newer waiter of the same Claude Code process started: Claude Code
//!   starts one at every `Stop` and does not stop the older ones, so each waiter
//!   writes its pid to `<state>/chappe/handles/waiter-<CLAUDE_PID>` and the
//!   newest wins (`CLAUDE_PID` stays the same across `/clear`, the session id does not);
//! - on Unix, when it is handed to another parent, and on Linux when the process
//!   `CLAUDE_PID` is gone (Claude Code crashed);
//! - when the session is not registered, has ended, or the service does not know
//!   the route (an older service);
//! - at once when the owner set `CHAPPE_WAKE=off`, or the run is headless (`claude -p`, CI).

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{Client, Env, Reply, safe_name};

/// The first line of what a woken session reads. Claude Code shows it as a
/// "blocking error" of the hook, so the line says what it really is.
pub const WOKEN: &str =
    "[chappe] Woken by a message from the bus (this is not an error of a hook).";

/// How long the waiter asks and lives.
#[derive(Clone, Debug)]
pub struct WaitLimits {
    /// Seconds of one waiting read (the service takes at most 25).
    pub poll_secs: u64,
    /// When the waiter ends with nothing; keep it under the hook's timeout.
    pub lifetime: Duration,
    /// How long to wait for `SessionStart` to remember the session's handle.
    pub handle_grace: Duration,
}

impl Default for WaitLimits {
    fn default() -> WaitLimits {
        WaitLimits {
            poll_secs: 25,
            // The adapter sets `timeout: 86400`; Claude Code kills the hook then.
            lifetime: Duration::from_secs(86_400 - 600),
            handle_grace: Duration::from_secs(30),
        }
    }
}

#[derive(Serialize)]
struct WaitBody<'a> {
    handle: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    start: bool,
    wait_secs: u64,
}

#[derive(Deserialize)]
struct WaitAnswer {
    text: Option<String>,
    #[serde(default)]
    message_ids: Vec<i64>,
}

#[derive(Serialize)]
struct AckBody<'a> {
    handle: &'a str,
    message_ids: &'a [i64],
}

/// The lock of the waiters of one Claude Code process.
struct Lock {
    path: Option<PathBuf>,
    me: String,
}

impl Lock {
    fn take(env: &Env, session_id: &str, parent: Option<u32>) -> Lock {
        // The Claude Code process; failing that the hook's parent (the session id
        // changes on `/clear`, so it is the last resort).
        let key = match (env.get("CLAUDE_PID").filter(|p| safe_name(p)), parent) {
            (Some(pid), _) => pid.to_string(),
            (None, Some(pid)) => pid.to_string(),
            (None, None) => format!("sid-{session_id}"),
        };
        let me = std::process::id().to_string();
        if let Some(dir) = env.handles_dir() {
            clear_stale_locks(&dir);
        }
        // A lock that cannot be written is no lock: the waiter runs without one.
        let path = env
            .handles_dir()
            .map(|d| d.join(format!("waiter-{key}")))
            .filter(|path| {
                path.parent()
                    .is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
                    && std::fs::write(path, format!("{me}\n")).is_ok()
            });
        Lock { path, me }
    }

    /// Whether no newer waiter took over.
    fn mine(&self) -> bool {
        let Some(path) = &self.path else { return true };
        std::fs::read_to_string(path).is_ok_and(|t| t.trim() == self.me)
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if self.mine()
            && let Some(path) = &self.path
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A lock older than any waiter can live is left by one that was killed
/// (Claude Code ends a waiter with SIGTERM when the session exits).
const STALE_LOCK: Duration = Duration::from_secs(86_400 + 3600);

fn clear_stale_locks(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let stale = entry.file_name().to_string_lossy().starts_with("waiter-")
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > STALE_LOCK);
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The parent of this process (Claude Code, or a shell it runs the hook in).
fn parent() -> Option<u32> {
    #[cfg(unix)]
    return Some(std::os::unix::process::parent_id());
    #[cfg(not(unix))]
    return None;
}

/// Whether Claude Code is gone: this process was handed to another parent (its
/// parent died), or, on Linux, the process `CLAUDE_PID` no longer exists.
fn orphaned(env: &Env, first_parent: Option<u32>) -> bool {
    if first_parent.is_some() && parent() != first_parent {
        return true;
    }
    #[cfg(target_os = "linux")]
    if let Some(pid) = env.get("CLAUDE_PID").and_then(|p| p.parse::<u32>().ok()) {
        return !std::path::Path::new(&format!("/proc/{pid}")).exists();
    }
    let _ = env;
    false
}

/// Whether the hook marks the end of a turn, so the session is idle now: `Stop`,
/// and a `SessionStart` of a new or cleared session. A `SessionStart` after a
/// compaction (which may come in the middle of a turn) or a resume only keeps
/// the waiter going.
fn turn_ended(payload: &Value) -> bool {
    match payload["hook_event_name"].as_str() {
        Some("SessionStart") => {
            matches!(payload["source"].as_str(), None | Some("startup" | "clear"))
        }
        _ => true,
    }
}

/// Runs the waiter for the hook `payload`; returns the exit status (2: woken).
pub fn wait(env: &Env, payload: &Value, limits: &WaitLimits, err: &mut dyn Write) -> i32 {
    // A headless run (`claude -p`, CI) ends when its work does: a waiter would hold it open, and
    // nobody reads what it would be woken with.
    if env.headless()
        || env
            .get("CHAPPE_WAKE")
            .is_some_and(|v| v.eq_ignore_ascii_case("off"))
    {
        return 0;
    }
    let Some(session_id) = payload["session_id"].as_str().filter(|s| safe_name(s)) else {
        return 0;
    };
    let (Ok(token), Ok(url)) = (env.token(), env.url()) else {
        return 0;
    };
    let born = Instant::now();
    let first_parent = parent();
    let lock = Lock::take(env, session_id, first_parent);
    // SessionStart registers the session in a hook that runs beside this one.
    let handle = loop {
        if let Some(h) = env.remembered_handle(session_id) {
            break h;
        }
        if born.elapsed() >= limits.handle_grace || !lock.mine() {
            return 0;
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let client = Client::with_timeout(
        &url,
        token.clone(),
        Duration::from_secs(limits.poll_secs + 15),
    );
    let mut start = turn_ended(payload);
    let mut backoff = Duration::from_secs(1);
    while born.elapsed() < limits.lifetime && lock.mine() && !orphaned(env, first_parent) {
        let body = WaitBody {
            handle: &handle,
            start,
            wait_secs: limits.poll_secs,
        };
        match client.post_json("/v1/wait", &body) {
            Reply::Ok(reply) => {
                start = false;
                backoff = Duration::from_secs(1);
                let answer = serde_json::from_str::<WaitAnswer>(&reply).ok();
                if let Some(WaitAnswer {
                    text: Some(text),
                    message_ids,
                }) = answer
                {
                    let _ = writeln!(err, "{WOKEN}\n\n{text}");
                    // Only now is it delivered: if the hook dies before this line,
                    // the service hands the messages over again after a lease.
                    let body = AckBody {
                        handle: &handle,
                        message_ids: &message_ids,
                    };
                    // A short timeout of its own: the wake must not wait for a slow service.
                    let _ = Client::with_timeout(&url, token, Duration::from_secs(5))
                        .post_json("/v1/wait/ack", &body);
                    return 2;
                }
            }
            // Not ours, ended, or a service without the route: nothing to wait for.
            Reply::Refused { .. } => return 0,
            Reply::Down(_) => {
                std::thread::sleep(backoff);
                backoff = (backoff * 2).min(Duration::from_secs(60));
            }
        }
    }
    0
}
