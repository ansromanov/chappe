//! The adapter of Claude Code.
//!
//! State and "who holds the session" come from `~/.claude/sessions/<pid>.json`,
//! which every running interactive Claude Code keeps: its `sessionId`, `pid`,
//! `procStart` and `status` (`idle`, `busy`, `waiting`). Records of dead
//! processes stay, so a record counts only while its pid is alive and started
//! when `procStart` says (a reused pid does not match). The wake is
//! `claude -p --resume <id>` with the messages on standard input.
//!
//! Rules: a session that is working or waits for the owner is not touched, and
//! a session that a live process holds is never resumed in a second process
//! (Claude Code has no lock for that: both would write one transcript).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use crate::runner::{Ran, Runner, Spec, SystemRunner};
use crate::{Adapter, Job, Outcome};

/// A live process that holds a session.
#[derive(Debug, PartialEq, Eq)]
pub struct Holder {
    pub pid: u64,
    pub status: String,
}

/// Whether the process a record names is alive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alive {
    Yes,
    No,
    /// It cannot be told here: never taken as "gone" nor as "free".
    Unknown,
}

/// Who holds a session.
#[derive(Debug, PartialEq, Eq)]
pub enum Held {
    Free,
    By(Holder),
    /// A record names a process whose life cannot be told.
    Unknown,
}

/// Asks the system once and returns the question "is this process alive": where
/// the system lists all processes (Windows), that is one call, not one per record.
type Life = Box<dyn Fn(u64, &str) -> Alive>;
type Probe = fn() -> Life;

/// Whether the process `pid` is the one that started at `proc_start`.
#[cfg(target_os = "linux")]
fn alive(pid: u64, proc_start: &str) -> Alive {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return Alive::No;
    };
    // The fields after `(comm)`; `starttime` is the twentieth of them.
    let same = stat
        .rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().nth(19))
        .is_some_and(|start| start == proc_start);
    if same { Alive::Yes } else { Alive::No }
}

/// Elsewhere there is no `/proc`: a live pid counts, a reused one errs on the safe side.
#[cfg(not(any(target_os = "linux", windows)))]
fn alive(pid: u64, _proc_start: &str) -> Alive {
    match std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "pid="])
        .output()
    {
        Ok(o) if o.status.success() && !o.stdout.is_empty() => Alive::Yes,
        Ok(_) => Alive::No,
        Err(_) => Alive::Unknown,
    }
}

#[cfg(not(windows))]
fn system_probe() -> Life {
    Box::new(alive)
}

/// Windows has neither `/proc` nor `ps`: `tasklist` (in every Windows) lists all
/// processes once. A live pid counts, as on macOS; a `tasklist` that does not run
/// leaves every pid unknown.
#[cfg(windows)]
fn system_probe() -> Life {
    let listed = std::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| tasklist_pids(&String::from_utf8_lossy(&o.stdout)));
    Box::new(move |pid, _| match &listed {
        Some(pids) if pids.contains(&pid) => Alive::Yes,
        Some(_) => Alive::No,
        None => Alive::Unknown,
    })
}

/// The pids `tasklist /FO CSV /NH` lists: the second column of each row. Anything
/// else (the localised "no tasks" notice) is not a row.
#[cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "only Windows asks tasklist; the tests run everywhere"
    )
)]
fn tasklist_pids(output: &str) -> std::collections::HashSet<u64> {
    output
        .lines()
        .filter_map(|line| line.split("\",\"").nth(1)?.parse().ok())
        .collect()
}

/// The records in `dir` with the life of their process; `None` when the directory
/// cannot be read (then nothing is known, which is not "no process").
fn records(dir: &Path, probe: Probe) -> Option<Vec<(String, Holder, Alive)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        if entry.path().extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let Ok(record) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let (Some(session), Some(pid)) = (record["sessionId"].as_str(), record["pid"].as_u64())
        else {
            continue;
        };
        // Only Linux compares it; where it is missing, a live pid counts.
        let start = record["procStart"].as_str().unwrap_or("");
        let status = record["status"].as_str().unwrap_or("unknown").to_string();
        found.push((
            session.to_string(),
            Holder { pid, status },
            start.to_string(),
        ));
    }
    // Asked after the records are read, so a process that wrote its record is in the
    // listing; and not at all when there is no record.
    if found.is_empty() {
        return Some(Vec::new());
    }
    let alive = probe();
    Some(
        found
            .into_iter()
            .map(|(session, holder, start)| {
                let life = alive(holder.pid, &start);
                (session, holder, life)
            })
            .collect(),
    )
}

fn holder_with(dir: &Path, session_id: &str, probe: Probe) -> Held {
    let mut held = Held::Free;
    for (id, holder, life) in records(dir, probe).unwrap_or_default() {
        match life {
            _ if id != session_id => {}
            Alive::Yes => return Held::By(holder),
            Alive::Unknown => held = Held::Unknown,
            Alive::No => {}
        }
    }
    held
}

fn running_with(dir: &Path, probe: Probe) -> Option<Vec<String>> {
    let records = records(dir, probe)?;
    if records.iter().any(|(_, _, life)| *life == Alive::Unknown) {
        return None;
    }
    Some(
        records
            .into_iter()
            .filter(|(_, _, life)| *life == Alive::Yes)
            .map(|(id, _, _)| id)
            .collect(),
    )
}

/// Who holds the session: a live process, nobody, or it cannot be told.
pub fn holder_of(dir: &Path, session_id: &str) -> Held {
    holder_with(dir, session_id, system_probe)
}

/// The ids of all sessions a live process holds; `None` when that cannot be told.
pub fn running_sessions(dir: &Path) -> Option<Vec<String>> {
    running_with(dir, system_probe)
}

/// The commands a woken run may use: to answer what woke it, and nothing else.
const ANSWERING: [&str; 3] = ["answer", "reply", "inbox"];

/// The `--allowedTools` rules of a woken run: the three commands of [`ANSWERING`], called by
/// name or by the path of the installation (`client`). On Windows the agent may use either of
/// its shells and write the path in the form of each.
pub fn wake_rules(client: &Path, windows: bool) -> Vec<String> {
    let path = client.to_string_lossy().into_owned();
    let mut names = vec!["chappe".to_string()];
    let mut paths = vec![path.clone()];
    if windows {
        names.push("chappe.exe".into());
        let slashed = path.replace('\\', "/");
        if let Some((drive, rest)) = slashed.split_once(":/") {
            paths.push(format!("/{}/{rest}", drive.to_lowercase()));
        }
        paths.push(slashed);
    }
    let mut bash = names.clone();
    for p in &paths {
        bash.extend([p.clone(), format!("\"{p}\"")]);
    }
    let mut shells: Vec<(&str, Vec<String>)> = vec![("Bash", bash)];
    if windows {
        // Claude Code asks for approval for every `&` call in PowerShell, whatever the rules.
        let mut power = names;
        power.extend(paths);
        shells.push(("PowerShell", power));
    }
    let mut rules = Vec::new();
    for (shell, calls) in shells {
        for call in &calls {
            for command in ANSWERING {
                let rule = format!("{shell}({call} {command}:*)");
                if !rules.contains(&rule) {
                    rules.push(rule);
                }
            }
        }
    }
    rules
}

/// Where the installer puts `chappe`: beside this daemon.
pub(crate) fn default_client() -> PathBuf {
    let name = format!("chappe{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(&name)))
        .unwrap_or_else(|| PathBuf::from(name))
}

pub struct ClaudeAdapter {
    program: String,
    /// The installed `chappe`, which a woken run may call by its path.
    client: PathBuf,
    model: Option<String>,
    sessions_dir: PathBuf,
    timeout: Duration,
    runner: Box<dyn Runner>,
    probe: Probe,
}

impl ClaudeAdapter {
    pub fn new(
        program: String,
        model: Option<String>,
        sessions_dir: PathBuf,
        timeout: Duration,
    ) -> ClaudeAdapter {
        ClaudeAdapter::with_runner(
            program,
            model,
            sessions_dir,
            timeout,
            Box::new(SystemRunner),
        )
    }

    pub fn with_runner(
        program: String,
        model: Option<String>,
        sessions_dir: PathBuf,
        timeout: Duration,
        runner: Box<dyn Runner>,
    ) -> ClaudeAdapter {
        ClaudeAdapter {
            program,
            client: default_client(),
            model,
            sessions_dir,
            timeout,
            runner,
            probe: system_probe,
        }
    }

    /// The path of the installed `chappe` (`CHAPPE_HOST_CLIENT`).
    pub fn with_client(mut self, client: PathBuf) -> ClaudeAdapter {
        self.client = client;
        self
    }

    #[cfg(test)]
    fn with_liveness(mut self, probe: Probe) -> ClaudeAdapter {
        self.probe = probe;
        self
    }

    /// The command that resumes the session; the text goes on standard input.
    fn spec(&self, job: &Job, session_id: &str, worktree: PathBuf) -> Spec {
        let mut args: Vec<String> = ["-p", "--resume", session_id, "--output-format", "json"]
            .map(String::from)
            .to_vec();
        // The woken session answers with `chappe`; everything else follows its own settings,
        // which are not changed.
        args.push("--allowedTools".into());
        args.extend(wake_rules(&self.client, cfg!(windows)));
        if let Some(model) = &self.model {
            args.extend(["--model".into(), model.clone()]);
        }
        Spec {
            program: self.program.clone(),
            args,
            cwd: Some(worktree),
            env: vec![
                ("CHAPPE_HANDLE".into(), job.handle.clone()),
                // The waiter of a hook older than this would keep the run from ending.
                ("CHAPPE_WAKE".into(), "off".into()),
            ],
            stdin: job.text.clone(),
            timeout: self.timeout,
        }
    }
}

/// The first line of some output, short enough for a log.
fn first_line(s: &str) -> String {
    s.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .chars()
        .take(160)
        .collect()
}

/// What the result of `claude -p --output-format json` says: the cost, or the error.
fn read_result(stdout: &str) -> Result<String, String> {
    let v: Value =
        serde_json::from_str(stdout).map_err(|_| "claude printed no result".to_string())?;
    if v["is_error"].as_bool() == Some(true) {
        let why = v["result"].as_str().unwrap_or("an error");
        return Err(format!(
            "the woken session ended with an error: {}",
            first_line(why)
        ));
    }
    let u = &v["usage"];
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    Ok(format!(
        "input {} (cache read {}, cache write {}), output {}, cost ${:.4}",
        n("input_tokens") + n("cache_read_input_tokens") + n("cache_creation_input_tokens"),
        n("cache_read_input_tokens"),
        n("cache_creation_input_tokens"),
        n("output_tokens"),
        v["total_cost_usd"].as_f64().unwrap_or(0.0)
    ))
}

impl Adapter for ClaudeAdapter {
    fn tool(&self) -> &str {
        "claude"
    }

    fn running(&self) -> Option<Vec<String>> {
        running_with(&self.sessions_dir, self.probe)
    }

    fn wake(&self, job: &Job) -> Outcome {
        let Some(session_id) = job.session_id.as_deref() else {
            return Outcome::Unsupported("the session registered without a session id".into());
        };
        if !session_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return Outcome::Failed("an odd session id".into());
        }
        let Some(worktree) = job
            .worktree
            .as_deref()
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
        else {
            return Outcome::Failed("the worktree of the session is gone".into());
        };
        match holder_with(&self.sessions_dir, session_id, self.probe) {
            Held::Free => {}
            Held::Unknown => {
                return Outcome::Deferred(
                    "cannot tell whether a process holds the session: not resumed".into(),
                );
            }
            Held::By(holder) => {
                return Outcome::Deferred(match holder.status.as_str() {
                    "busy" => "the session is working".into(),
                    "waiting" => "the session waits for the owner".into(),
                    _ => format!(
                        "the session is open in a terminal (pid {}): not resumed in a second process",
                        holder.pid
                    ),
                });
            }
        }
        let Ran {
            code,
            stdout,
            stderr,
            timed_out,
            spawn_error,
        } = self.runner.run(&self.spec(job, session_id, worktree));
        if let Some(e) = spawn_error {
            return Outcome::Failed(format!("cannot start {}: {e}", self.program));
        }
        if timed_out {
            return Outcome::Failed("the woken session did not finish in time".into());
        }
        match code {
            Some(0) => match read_result(&stdout) {
                Ok(cost) => Outcome::Delivered(cost),
                Err(e) => Outcome::Failed(e),
            },
            Some(c) => Outcome::Failed(format!(
                "{} exited with {c}: {}",
                self.program,
                first_line(&stderr)
            )),
            None => Outcome::Failed(format!("{} was killed", self.program)),
        }
    }
}

#[cfg(test)]
mod tests;
