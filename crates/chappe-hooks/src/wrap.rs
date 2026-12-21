//! `chappe run -- COMMAND`: puts an agent that runs no hooks (Codex) on the bus. It registers the
//! session the way the Claude Code hook does (the project of the working directory, the branch and
//! worktree of its git checkout), starts the command with `CHAPPE_HANDLE` set, beats while it runs
//! and leaves when it ends, with the command's exit status. The bus is a shortcut, never a
//! dependency: if the session cannot be registered the command runs anyway.
//!
//! The decisions are [`plan`] and [`supervise`]; starting a process is behind [`Launcher`].

use super::*;
use crate::args::Run;
use crate::hook::{Placement, git_place, placement};
use crate::workdir::Place;

#[cfg(test)]
mod tests;

/// How often the session beats. The service counts a session active for ten minutes after its
/// last sign.
const BEAT_EVERY: Duration = Duration::from_secs(60);

/// What the session registers as.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) project: String,
    pub(crate) roles: Vec<String>,
    pub(crate) branch: Option<String>,
    pub(crate) worktree: Option<String>,
}

/// The registration of a wrapped session: `--project` and `--role` win; otherwise the placement
/// of the directory (as the hooks decide it) gives both. A given project without roles is `dev`.
pub(crate) fn plan(
    run: &Run,
    placed: Result<Placement, String>,
    place: Option<Place>,
    cwd: Option<&str>,
) -> Result<Plan, String> {
    let (project, roles) = match (&run.project, placed) {
        (Some(project), _) => (project.clone(), vec!["dev".to_string()]),
        (None, Ok(p)) => (p.project, p.roles),
        (None, Err(why)) => return Err(format!("{why}; pass --project")),
    };
    let roles = if run.roles.is_empty() {
        roles
    } else {
        run.roles.clone()
    };
    Ok(Plan {
        project,
        roles,
        branch: place.as_ref().and_then(|p| p.branch.clone()),
        worktree: place
            .map(|p| p.worktree)
            .or_else(|| cwd.map(str::to_string)),
    })
}

/// A started command.
pub(crate) trait Child {
    /// Waits up to `wait` for the command to end: its exit code, or `None` if it still runs.
    fn poll(&mut self, wait: Duration) -> Result<Option<i32>, String>;
    /// The worktree and branch the command works in now, when that can be told.
    fn place(&self) -> Option<Place>;
}

/// The body of a beat that tells the service where the command works now, so that a branch
/// the command switched to is found by a notice addressed to it.
#[derive(Serialize)]
struct BeatPlace<'a> {
    worktree: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    branch: Option<&'a str>,
}

/// Starts the command with the handle in its environment, on this terminal.
pub(crate) trait Launcher {
    fn spawn(&self, command: &[String], handle: Option<&str>) -> Result<Box<dyn Child>, String>;
}

/// Registers, runs the command, beats and leaves; returns the command's exit code.
pub(crate) fn supervise(
    client: Result<&Client, String>,
    plan: &Plan,
    run: &Run,
    env: &Env,
    launcher: &dyn Launcher,
    err: &mut dyn Write,
) -> i32 {
    let entered = client.clone().and_then(|c| enter(c, plan, run, env));
    let handle = match entered {
        Ok(handle) => Some(handle),
        Err(why) => {
            let _ = writeln!(
                err,
                "chappe: not on the bus ({why}); running the command anyway"
            );
            None
        }
    };
    let client = client.ok().filter(|_| handle.is_some());
    let sent = Place {
        worktree: plan.worktree.clone().unwrap_or_default(),
        branch: plan.branch.clone(),
    };
    finish(launcher, run, client, handle.as_deref(), sent, err)
}

fn finish(
    launcher: &dyn Launcher,
    run: &Run,
    client: Option<&Client>,
    handle: Option<&str>,
    mut sent: Place,
    err: &mut dyn Write,
) -> i32 {
    let code = match launcher.spawn(&run.command, handle) {
        Ok(mut child) => loop {
            match child.poll(BEAT_EVERY) {
                Ok(Some(code)) => break code,
                Ok(None) => {
                    if let (Some(c), Some(h)) = (client, handle) {
                        // A missed beat is nothing: the next one comes in a minute.
                        let path = format!("/v1/sessions/{h}/beat");
                        match child.place().filter(|now| *now != sent) {
                            Some(now) => {
                                let body = BeatPlace {
                                    worktree: &now.worktree,
                                    branch: now.branch.as_deref(),
                                };
                                // Sent again at the next beat if this one is lost.
                                if matches!(c.post_json(&path, &body), Reply::Ok(_)) {
                                    sent = now;
                                }
                            }
                            None => {
                                let _ = c.post_empty(&path);
                            }
                        }
                    }
                }
                Err(why) => {
                    let _ = writeln!(err, "chappe: {why}");
                    break 1;
                }
            }
        },
        Err(why) => {
            let _ = writeln!(err, "chappe: cannot run {}: {why}", run.command[0]);
            127
        }
    };
    if let (Some(c), Some(h)) = (client, handle) {
        let _ = c.delete(&format!("/v1/sessions/{h}"));
    }
    code
}

/// Registers the session with the same call `chappe register` makes; the handle, or why not.
fn enter(client: &Client, plan: &Plan, run: &Run, env: &Env) -> Result<String, String> {
    let r = Register {
        roles: plan.roles.clone(),
        project: Some(plan.project.clone()),
        issue: env.get("CHAPPE_ISSUE").map(str::to_string),
        branch: plan.branch.clone(),
        worktree: plan.worktree.clone(),
        name: run.name.clone(),
        roles_by_hand: !run.roles.is_empty(),
        project_by_hand: run.project.is_some(),
        ..Register::default()
    };
    match register(client, r, env)? {
        Reply::Ok(body) => serde_json::from_str::<Handle>(&body)
            .map(|h| h.handle)
            .map_err(|_| "the service sent an unexpected answer".to_string()),
        Reply::Refused { reason, .. } => Err(reason),
        Reply::Down(why) => Err(format!("chappe-bus is not reachable: {why}")),
    }
}

/// `chappe run`: the real thing.
pub(crate) fn run(run: &Run, env: &Env, err: &mut dyn Write) -> i32 {
    let place = env.cwd.as_deref().and_then(git_place);
    let placed = placement(
        env,
        place
            .as_ref()
            .map(|p| p.worktree.as_str())
            .or(env.cwd.as_deref()),
    );
    let client = match (env.token(), env.url()) {
        (Ok(token), Ok(url)) => Ok(Client::new(&url, token)),
        (Err(why), _) | (_, Err(why)) => Err(why),
    };
    let launcher = RealLauncher::new();
    match plan(run, placed, place, env.cwd.as_deref()) {
        Ok(plan) => supervise(
            client.as_ref().map_err(Clone::clone),
            &plan,
            run,
            env,
            &launcher,
            err,
        ),
        Err(why) => {
            let _ = writeln!(
                err,
                "chappe: not on the bus ({why}); running the command anyway"
            );
            finish(&launcher, run, None, None, Place::default(), err)
        }
    }
}

/// Starts real processes. On Unix a terminated or hung-up wrapper passes the signal on to the
/// command and still leaves. Ctrl-C is not passed on: the terminal gives it to the command itself.
pub(crate) struct RealLauncher {
    #[cfg(unix)]
    signals: Vec<(i32, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
}

impl RealLauncher {
    pub(crate) fn new() -> RealLauncher {
        #[cfg(unix)]
        {
            use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
            let flag = |sig| {
                let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                // A failed registration leaves the default: the wrapper ends without leaving.
                let _ = signal_hook::flag::register(sig, flag.clone());
                (sig, flag)
            };
            // SIGINT is registered only so that the wrapper outlives it; its flag is never read.
            let _ = flag(SIGINT);
            RealLauncher {
                signals: vec![flag(SIGTERM), flag(SIGHUP)],
            }
        }
        #[cfg(not(unix))]
        RealLauncher {}
    }
}

impl Launcher for RealLauncher {
    fn spawn(&self, command: &[String], handle: Option<&str>) -> Result<Box<dyn Child>, String> {
        let mut process = std::process::Command::new(&command[0]);
        process.args(&command[1..]);
        if let Some(handle) = handle {
            process.env("CHAPPE_HANDLE", handle);
        }
        let child = process.spawn().map_err(|e| e.to_string())?;
        Ok(Box::new(RealChild {
            child,
            #[cfg(unix)]
            signals: self.signals.clone(),
        }))
    }
}

struct RealChild {
    child: std::process::Child,
    #[cfg(unix)]
    signals: Vec<(i32, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
}

impl Child for RealChild {
    fn place(&self) -> Option<Place> {
        // The command's own directory where the system tells it, else the one it started in.
        #[cfg(target_os = "linux")]
        let own = std::fs::read_link(format!("/proc/{}/cwd", self.child.id())).ok();
        #[cfg(not(target_os = "linux"))]
        let own = None;
        let dir = own.or_else(|| std::env::current_dir().ok())?;
        git_place(dir.to_str()?)
    }

    fn poll(&mut self, wait: Duration) -> Result<Option<i32>, String> {
        let deadline = std::time::Instant::now() + wait;
        loop {
            if let Some(status) = self.child.try_wait().map_err(|e| e.to_string())? {
                return Ok(Some(exit_code(status)));
            }
            #[cfg(unix)]
            for (sig, flag) in &self.signals {
                if flag.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    // `kill` is the way to send a chosen signal without unsafe code.
                    let _ = std::process::Command::new("kill")
                        .arg(format!("-{sig}"))
                        .arg(self.child.id().to_string())
                        .status();
                }
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(left.min(Duration::from_millis(50)));
        }
    }
}

/// The exit code; 128 plus the signal for a command a signal ended, as a shell reports it.
fn exit_code(status: std::process::ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return 128 + sig;
        }
    }
    status.code().unwrap_or(1)
}
