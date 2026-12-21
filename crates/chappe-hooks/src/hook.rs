//! `chappe hook claude <Event>`: what the hooks of Claude Code run.
//!
//! The hook gets the event as JSON on standard input. `SessionStart` registers
//! the session (when the project's settings name a project and roles in the
//! environment) and tells the agent its handle; `PostToolBatch` and
//! `UserPromptSubmit` hand the agent what is waiting for it, as extra context
//! before its next step. There is no hook for `SessionEnd` on purpose: a session
//! whose terminal was closed is not finished, it is idle, and a request for it
//! may wake it (`claude --resume`). It ends with `chappe leave`, which the
//! project's AGENTS.md asks for when the work is done, or after a day of silence.
//!
//! A hook must never get in the agent's way: whatever happens, it exits with 0
//! and, if it has nothing to say, prints nothing. (A hook that exits with 2
//! blocks the action it hooks.)
//! The one exception is the waiter (`Wait`, see [`crate::waiter`]): it runs in
//! the background as an `asyncRewake` hook, and its exit 2 is what wakes the session.

use std::io::{Read, Write};
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

pub use crate::waiter::{WaitLimits, wait};
use crate::workdir::{self, Memo, Place};
use crate::{Client, Env, Handle, InboxAnswer, InboxBody, RegisterBody, Reply, safe_name};
/// `PostToolBatch` fires after every round of tool calls: ask the service at
/// most this often.
const MIN_GAP: Duration = Duration::from_secs(3);

/// Runs one hook; the exit status is 0, except for the waiter (`Wait`), which
/// exits with 2 to wake the session.
pub fn run_hook(
    args: &[String],
    env: &Env,
    input: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let [_, tool, event] = args else {
        let _ = writeln!(
            err,
            "chappe hook: usage: chappe hook claude|antigravity <Event>"
        );
        return 0;
    };
    let tool = match tool.as_str() {
        "claude" => Tool::Claude,
        "antigravity" => Tool::Antigravity,
        other => {
            let _ = writeln!(err, "chappe hook: no hooks for {other:?}");
            return 0;
        }
    };
    let mut text = String::new();
    let _ = input.take(1 << 20).read_to_string(&mut text);
    let mut payload: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let event = match tool {
        Tool::Claude => {
            if !should_deliver(&payload) {
                return 0;
            }
            event.as_str()
        }
        Tool::Antigravity => {
            if antigravity::is_subagent(&payload) {
                return 0;
            }
            payload = antigravity::as_claude(&payload);
            let id = payload["session_id"].as_str().filter(|s| safe_name(s));
            let registered = id.is_some_and(|id| env.remembered_handle(id).is_some());
            match antigravity::checkpoint(event, registered) {
                // A model call registers at most every three seconds, as it asks the inbox.
                Some("SessionStart")
                    if event != "SessionStart" && !id.is_some_and(|id| due(env, id)) =>
                {
                    return 0;
                }
                Some(e) => e,
                None => return 0,
            }
        }
    };
    if event == "Wait" {
        // The one hook that exits with 2: that is how it wakes the session.
        return wait(env, &payload, &WaitLimits::default(), err);
    }
    let Some(session_id) = payload["session_id"].as_str().filter(|s| safe_name(s)) else {
        return 0;
    };
    let Ok(token) = env.token() else { return 0 };
    let Ok(url) = env.url() else { return 0 };
    let client = Client::new(&url, token);

    let context = match event {
        "SessionStart" => start(&client, env, session_id, &payload, tool, err),
        "PostToolBatch" => inbox(
            &client,
            env,
            session_id,
            &payload,
            event,
            true,
            RegisterOnInbox { tool, err },
        ),
        "UserPromptSubmit" => inbox(
            &client,
            env,
            session_id,
            &payload,
            event,
            false,
            RegisterOnInbox { tool, err },
        ),
        "PreInvocation" => inbox(
            &client,
            env,
            session_id,
            &payload,
            event,
            true,
            RegisterOnInbox { tool, err },
        ),
        other => {
            let _ = writeln!(err, "chappe hook: no handler for {other:?}");
            None
        }
    };
    if let Some(text) = context {
        let reply = match tool {
            Tool::Claude => {
                json!({"hookSpecificOutput": {"hookEventName": event, "additionalContext": text}})
            }
            Tool::Antigravity => antigravity::inject(&text),
        };
        let _ = writeln!(out, "{reply}");
    }
    0
}

/// Whether the hook of Claude Code may take the inbox of its session. A hook that fires inside a
/// subagent carries `agent_id` (Claude Code hooks reference, "Common input fields"); the subagent
/// shares the `session_id` of its parent, so what it took the parent would never see. The message
/// stays in the inbox and the parent's next hook delivers it.
fn should_deliver(payload: &Value) -> bool {
    payload["agent_id"].as_str().is_none_or(str::is_empty)
}

/// The tool whose hook runs.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Claude,
    Antigravity,
}

/// Where a session belongs on the bus, and why.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Placement {
    pub project: String,
    pub roles: Vec<String>,
    /// What decided it, for `chappe doctor`.
    pub why: String,
}

/// The project and roles of a session started in `worktree`. A project's settings
/// name them (`CHAPPE_PROJECT` and `CHAPPE_ROLES`); failing that, a
/// machine-wide `CHAPPE_PROJECTS_ROOT` makes every project below it a project
/// of the bus, with the role `dev`: named by a `CHAPPE_PROJECT_MAP` entry for the
/// directory, else by the `origin` remote of the checkout, else by the directory
/// (see [`crate::project::choose`]). A remote never places a session that the root
/// does not: outside the root nothing is registered. The error says why.
pub(crate) fn placement(env: &Env, worktree: Option<&str>) -> Result<Placement, String> {
    let (derived, derived_roles, why);
    let (project, roles_text) = match (env.get("CHAPPE_PROJECT"), env.get("CHAPPE_ROLES")) {
        (Some(project), Some(roles)) => {
            why = "CHAPPE_PROJECT and CHAPPE_ROLES".to_string();
            (project, roles)
        }
        _ => {
            let root = env.get("CHAPPE_PROJECTS_ROOT").ok_or(
                "CHAPPE_PROJECTS_ROOT is not set, and there is no CHAPPE_PROJECT with CHAPPE_ROLES",
            )?;
            let worktree = worktree.ok_or("the working directory is unknown")?;
            let dir = project_below_root(root, worktree).ok_or_else(|| {
                format!(
                    "{worktree} is not inside a project directory below {root} (the root itself and other places are not registered)"
                )
            })?;
            let map = env.get("CHAPPE_PROJECT_MAP").unwrap_or("");
            let repo = repo_below(root, worktree);
            let choice = crate::project::choose(&dir, repo.as_deref(), map);
            derived = choice.project;
            // The area of the directory first (`wifi`), then `dev`, which every session has.
            derived_roles = match (env.get("CHAPPE_ROLES"), choice.area) {
                (Some(roles), _) => roles.to_string(),
                (None, Some(area)) => format!("{area},dev"),
                (None, None) => "dev".to_string(),
            };
            why = format!("directory {dir} below {root}; decided by {}", choice.rule);
            (derived.as_str(), derived_roles.as_str())
        }
    };
    let roles: Vec<String> = roles_text
        .split(',')
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .collect();
    Ok(Placement {
        project: project.to_string(),
        roles,
        why,
    })
}

/// Registers the session, if the settings of the project say what it is.
fn start(
    client: &Client,
    env: &Env,
    session_id: &str,
    payload: &Value,
    tool: Tool,
    err: &mut dyn Write,
) -> Option<String> {
    let worktree = payload["cwd"].as_str().or(env.cwd.as_deref());
    let Ok(place) = placement(env, worktree) else {
        return None;
    };
    let (project, roles) = (place.project.as_str(), place.roles);
    let name = env.session_name(Some(session_id));
    let branch = worktree.and_then(git_branch);
    let body = RegisterBody {
        roles: &roles,
        project,
        issue: env.get("CHAPPE_ISSUE"),
        branch: branch.as_deref(),
        worktree,
        session_id: Some(session_id),
        transcript: payload["transcript_path"].as_str(),
        name: name.as_deref(),
        name_by_hand: false,
        roles_by_hand: false,
        project_by_hand: false,
    };
    match client.post_json("/v1/sessions", &body) {
        Reply::Ok(reply) => {
            let registered = serde_json::from_str::<Handle>(&reply).ok()?;
            let handle = registered.handle;
            env.remember_handle(session_id, &handle);
            // Registered where it starts: what the hook sent before no longer stands.
            let memo = Memo {
                project: Some(project.to_string()),
                ..Memo::default()
            };
            write_memo(env, session_id, &Memo::default(), &memo);
            let briefing = registered
                .briefing
                .map_or(String::new(), |b| format!("\n{b}"));
            // Claude Code puts its session id in the environment of the commands, so `chappe`
            // finds the name by itself; Antigravity's commands are not known to get one.
            let own_name = match tool {
                Tool::Claude => "the `chappe` commands fill in your name themselves".to_string(),
                Tool::Antigravity => format!("give every `chappe` command `--handle {handle}`"),
            };
            Some(format!(
                "[chappe] You are registered as {handle} (project {project}, roles {}). Requests from other agents will arrive here as a block before your next step. Do not send greetings, acknowledgements or progress reports; {own_name}.{briefing}",
                roles.join(", ")
            ))
        }
        Reply::Refused { reason, .. } => {
            let _ = writeln!(err, "chappe hook: not registered: {reason}");
            None
        }
        Reply::Down(_) => None,
    }
}

/// The project a working directory below `root` belongs to: the first
/// directory below the root, or, for a worktree kept in `<root>/worktrees/`, the
/// repository it belongs to. Named as the service wants a project named.
fn project_below_root(root: &str, cwd: &str) -> Option<String> {
    let root = std::fs::canonicalize(root).ok()?;
    let cwd = std::fs::canonicalize(cwd).ok()?;
    let first = cwd.strip_prefix(&root).ok()?.components().next()?;
    let first = std::path::PathBuf::from(first.as_os_str());
    let dir = if first.as_os_str() == "worktrees" {
        // `git` knows the repository of a worktree: the parent of its common directory.
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&cwd)
            .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .output()
            .ok()
            .filter(|o| o.status.success())?;
        let common = std::path::PathBuf::from(String::from_utf8(out.stdout).ok()?.trim());
        let repo = common.parent()?.to_path_buf();
        let repo = std::fs::canonicalize(repo).ok()?;
        if repo.parent()? != root {
            return None;
        }
        repo.file_name()?.to_string_lossy().into_owned()
    } else {
        first.to_string_lossy().into_owned()
    };
    project_name(&dir)
}

/// The branch checked out in a directory; none outside a repository or on a detached head.
fn git_branch(dir: &str) -> Option<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let branch = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!branch.is_empty() && branch != "HEAD" && branch.len() <= 100).then_some(branch)
}

/// The top directory of the worktree that holds `dir`.
fn git_toplevel(dir: &str) -> Option<String> {
    git_output(dir, &["rev-parse", "--show-toplevel"])
}
/// The repository named by the `origin` remote of the checkout that holds `cwd`, when that
/// checkout lies below `root` (a root that is itself a checkout names no project). Only the
/// name leaves this function, never the address.
fn repo_below(root: &str, cwd: &str) -> Option<String> {
    let top = std::fs::canonicalize(git_toplevel(cwd)?).ok()?;
    let root = std::fs::canonicalize(root).ok()?;
    if top == root || !top.starts_with(&root) {
        return None;
    }
    crate::project::project_from_remote(&git_remote(top.to_str()?)?)
}

/// The address of the `origin` remote of the repository that holds `dir`.
fn git_remote(dir: &str) -> Option<String> {
    git_output(dir, &["config", "--get", "remote.origin.url"])
}

fn git_output(dir: &str, args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let text = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// A directory name as the service wants a project named: lowercase letters,
/// digits and `-`, at most 32 characters. `None` when nothing is left.
pub(crate) fn project_name(dir: &str) -> Option<String> {
    let name: String = dir
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                c
            } else {
                '-'
            }
        })
        .collect();
    let name: String = name.trim_matches('-').chars().take(32).collect();
    let name = name.trim_end_matches('-').to_string();
    (!name.is_empty()).then_some(name)
}

/// The first entry of `CHAPPE_PROJECT_MAP` (`demo-*=demo,lab=demo`)
/// that matches the name of a directory: its pattern and the project it names.
/// A pattern ending in `*` is a prefix; anything else must match whole. An
/// entry whose target is not a project name is skipped.
pub(crate) fn map_entry<'a>(name: &str, map: &'a str) -> Option<(&'a str, String)> {
    for entry in map.split(',') {
        let Some((pattern, target)) = entry.split_once('=') else {
            continue;
        };
        let (pattern, target) = (pattern.trim(), target.trim());
        let hit = match pattern.strip_suffix('*') {
            Some(prefix) => name.starts_with(prefix),
            None => name == pattern,
        };
        if !hit || pattern.is_empty() {
            continue;
        }
        if let Some(target) = project_name(target).filter(|t| t == target) {
            return Some((pattern, target));
        }
    }
    None
}

/// The project a directory would be, with `CHAPPE_PROJECT_MAP` applied.
#[cfg(test)]
fn map_project(name: &str, map: &str) -> String {
    map_entry(name, map).map_or_else(|| name.to_string(), |(_, project)| project)
}

/// The area a directory stands for inside its project: for a directory that a
/// prefix pattern gathers (`demo-*`), what follows the prefix (`demo-wifi`
/// is `wifi`), as a role name; none otherwise.
pub(crate) fn role_of(name: &str, map: &str) -> Option<String> {
    let (pattern, _) = map_entry(name, map)?;
    let rest = name.strip_prefix(pattern.strip_suffix('*')?)?;
    let role: String = rest.trim_matches('-').chars().take(24).collect();
    let role = role.trim_end_matches('-').to_string();
    let valid = role.starts_with(|c: char| c.is_ascii_lowercase())
        && role
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    valid.then_some(role)
}

/// What is waiting for the session, as context for its next step.
struct RegisterOnInbox<'a> {
    tool: Tool,
    err: &'a mut dyn Write,
}

fn inbox(
    client: &Client,
    env: &Env,
    session_id: &str,
    payload: &Value,
    event: &str,
    rate_limited: bool,
    registration: RegisterOnInbox<'_>,
) -> Option<String> {
    let remembered = env.remembered_handle(session_id);
    if needs_registration(remembered.as_deref(), None) {
        return start(
            client,
            env,
            session_id,
            payload,
            registration.tool,
            registration.err,
        );
    }
    let handle = remembered?;
    let is_due = !rate_limited || due(env, session_id);
    // The session moves between worktrees and branches as it works: the board finds its issue
    // by them, and a steward its session by the branch. Git is asked when the ask is due or the
    // session moved; an unchanged place is not sent again.
    let cwd = payload["cwd"].as_str();
    let old = read_memo(env, session_id);
    let located = workdir::working_dir(payload, env.home(), &|d| std::path::Path::new(d).is_dir());
    let dir = workdir::dir_to_check(located.as_ref(), &old);
    let place = dir
        .as_deref()
        .filter(|d| is_due || old.dir.as_deref() != Some(*d))
        .and_then(git_place);
    // The project follows the session into a repository below the root, by the root's rules.
    let project = dir
        .as_deref()
        .filter(|_| place.is_some())
        .and_then(|d| followed_project(env, d));
    let (ask, send, project) = workdir::decide(&old, place.as_ref(), project.as_deref(), is_due);
    let mut memo = Memo {
        cwd: cwd.map(str::to_string).or_else(|| old.cwd.clone()),
        dir: dir.or_else(|| old.dir.clone()),
        ..old.clone()
    };
    if !ask {
        write_memo(env, session_id, &old, &memo);
        return None;
    }
    let name = env.session_name(Some(session_id));
    let mut activity = crate::activity::activity_of(event, payload);
    if let (Some(a), Some(cwd)) = (activity.as_mut().filter(|a| !a.files.is_empty()), cwd) {
        let root = git_toplevel(cwd).unwrap_or_else(|| cwd.to_string());
        crate::activity::locate(a, &root, git_remote(&root).as_deref());
    }
    let mut body = InboxBody {
        handle: &handle,
        name: name.as_deref(),
        project,
        worktree: send.map(|p| p.worktree.as_str()),
        branch: send.and_then(|p| p.branch.as_deref()),
        activity: activity.as_ref(),
    };
    let (reply, refused) = post_inbox(client, &mut body);
    if needs_registration(Some(&handle), Some(&reply)) {
        return start(
            client,
            env,
            session_id,
            payload,
            registration.tool,
            registration.err,
        );
    }
    memo.project_refused |= refused;
    match reply {
        Reply::Ok(reply) => {
            if let Some(p) = send {
                memo.worktree = Some(p.worktree.clone());
                memo.branch.clone_from(&p.branch);
            }
            if let Some(p) = body.project {
                memo.project = Some(p.to_string());
            }
            write_memo(env, session_id, &old, &memo);
            let answer = serde_json::from_str::<InboxAnswer>(&reply).ok()?;
            let mut parts: Vec<&str> = answer.notes.iter().map(String::as_str).collect();
            parts.extend(answer.messages.iter().map(|m| m.rendered.as_str()));
            (!parts.is_empty()).then(|| parts.join("\n\n---\n\n"))
        }
        _ => {
            write_memo(env, session_id, &old, &memo);
            None
        }
    }
}

fn needs_registration(handle: Option<&str>, reply: Option<&Reply>) -> bool {
    handle.is_none() || matches!(reply, Some(Reply::Refused { status: 410, .. }))
}

/// Asks the inbox. A service older than the field `project` refuses it (`422`): it is asked
/// again without the field, and the answer says so, for the hook to stop sending it.
fn post_inbox(client: &Client, body: &mut InboxBody<'_>) -> (Reply, bool) {
    let reply = client.post_json("/v1/inbox", &*body);
    let refused =
        matches!(&reply, Reply::Refused { status: 422, reason } if reason.contains("project"));
    if body.project.is_none() || !refused {
        return (reply, false);
    }
    body.project = None;
    (client.post_json("/v1/inbox", &*body), true)
}

/// The project the rules of the root give a session working in `dir`, when that is a
/// checkout with an `origin` below `CHAPPE_PROJECTS_ROOT` and no `CHAPPE_PROJECT` is set
/// (see [`crate::project::followed`]).
fn followed_project(env: &Env, dir: &str) -> Option<String> {
    let root = env.get("CHAPPE_PROJECTS_ROOT")?;
    let explicit = env.get("CHAPPE_PROJECT").is_some();
    let below = (!explicit).then(|| project_below_root(root, dir)).flatten();
    let repo = below.as_ref().and_then(|_| repo_below(root, dir));
    let map = env.get("CHAPPE_PROJECT_MAP").unwrap_or("");
    crate::project::followed(explicit, below.as_deref(), repo.as_deref(), map)
}

/// The worktree that holds `dir` and its branch; none outside a repository.
pub(crate) fn git_place(dir: &str) -> Option<Place> {
    Some(Place {
        worktree: git_toplevel(dir)?,
        branch: git_branch(dir),
    })
}

/// Where the hook last saw the session and what it last sent (`<session>.place`).
fn memo_path(env: &Env, session_id: &str) -> Option<std::path::PathBuf> {
    Some(env.handles_dir()?.join(format!("{session_id}.place")))
}

fn read_memo(env: &Env, session_id: &str) -> Memo {
    memo_path(env, session_id)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Writes the memo when it changed.
fn write_memo(env: &Env, session_id: &str, old: &Memo, new: &Memo) {
    if old == new {
        return;
    }
    if let (Some(path), Ok(text)) = (memo_path(env, session_id), serde_json::to_string(new)) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, text);
    }
}

/// Whether the service has not been asked for this session within [`MIN_GAP`];
/// notes the time of this ask.
fn due(env: &Env, session_id: &str) -> bool {
    let Some(dir) = env.handles_dir() else {
        return true;
    };
    let marker = dir.join(format!("{session_id}.checked"));
    let recent = std::fs::metadata(&marker)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < MIN_GAP);
    if !recent {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&marker, b"");
    }
    !recent
}

#[path = "hook/antigravity.rs"]
mod antigravity;

#[cfg(test)]
#[path = "hook/inbox_test.rs"]
mod inbox_test;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::process::Command;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("hook-root-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn at(root: &Path, sub: &str) -> Option<String> {
        project_below_root(root.to_str().unwrap(), root.join(sub).to_str().unwrap())
    }

    fn env_with(root: &Path, map: &str) -> Env {
        let mut vars = std::collections::HashMap::new();
        vars.insert(
            "CHAPPE_PROJECTS_ROOT".to_string(),
            root.display().to_string(),
        );
        if !map.is_empty() {
            vars.insert("CHAPPE_PROJECT_MAP".into(), map.into());
        }
        Env { vars, cwd: None }
    }

    #[test]
    fn the_mac_directory_lab_is_the_project_studio_os_when_the_map_says_so() {
        let root = dir("lab");
        for d in ["lab/src", "lab-perf", "demo-wifi"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let at_dir = |env: &Env, sub: &str| {
            placement(env, Some(root.join(sub).to_str().unwrap())).map(|p| (p.project, p.roles))
        };
        // Without the entry the sessions of the Mac land in a project of their own.
        let unmapped = env_with(&root, "demo-*=demo");
        assert_eq!(
            at_dir(&unmapped, "lab").unwrap(),
            ("lab".to_string(), vec!["dev".to_string()])
        );
        // The map of the machine: the directory itself, and the ones gathered by its prefix.
        let map = "demo-*=demo,lab=demo,lab-*=demo";
        let mapped = env_with(&root, map);
        for sub in ["lab", "lab/src"] {
            assert_eq!(
                at_dir(&mapped, sub).unwrap(),
                ("demo".to_string(), vec!["dev".to_string()]),
                "{sub}"
            );
        }
        assert_eq!(
            at_dir(&mapped, "lab-perf").unwrap(),
            ("demo".to_string(), vec!["perf".into(), "dev".into()])
        );
        // The doctor's explanation names the entry that decided it.
        let why = placement(&mapped, Some(root.join("lab").to_str().unwrap()))
            .unwrap()
            .why;
        assert!(why.contains("lab=demo"), "{why}");
        // Why a session is not registered, in words.
        let none = Env {
            vars: Default::default(),
            cwd: None,
        };
        assert!(
            placement(&none, Some("/x"))
                .unwrap_err()
                .contains("CHAPPE_PROJECTS_ROOT is not set")
        );
        assert!(
            placement(&mapped, Some("/elsewhere"))
                .unwrap_err()
                .contains("not inside a project directory")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_project_is_the_first_directory_below_the_root() {
        let root = dir("plain");
        for d in ["core/docs", "Shop_Frontend", "worktrees"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        assert_eq!(at(&root, "core").as_deref(), Some("core"));
        assert_eq!(at(&root, "core/docs").as_deref(), Some("core"));
        assert_eq!(
            at(&root, "Shop_Frontend").as_deref(),
            Some("shop-frontend"),
            "named as the service wants a project named"
        );
        // Outside the root, at the root itself, or a directory that is not there.
        assert_eq!(project_below_root(root.to_str().unwrap(), "/"), None);
        assert_eq!(
            project_below_root(root.to_str().unwrap(), root.to_str().unwrap()),
            None
        );
        assert_eq!(at(&root, "missing"), None);
        // A worktree that is not a repository belongs to no project.
        assert_eq!(at(&root, "worktrees"), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn directories_can_be_gathered_into_one_project() {
        let map = "demo-*=demo, lab=demo,lab-*=demo,core-worktrees=core";
        assert_eq!(map_project("demo-wifi", map), "demo");
        assert_eq!(map_project("demo-iso-laptop", map), "demo");
        assert_eq!(map_project("lab-perf-test", map), "demo");
        assert_eq!(map_project("lab", map), "demo", "the Mac directory itself");
        assert_eq!(map_project("core-worktrees", map), "core");
        // A pattern without `*` is the whole name; a prefix needs its `-`.
        assert_eq!(map_project("core", map), "core");
        assert_eq!(map_project("core-worktrees-2", map), "core-worktrees-2");
        assert_eq!(map_project("demo", map), "demo");
        assert_eq!(map_project("demox", map), "demox");
        // The first entry that matches wins; nothing matching leaves the name alone.
        assert_eq!(map_project("a-b", "a-*=first,a-b=second"), "first");
        assert_eq!(map_project("shop-frontend", map), "shop-frontend");
        // Rubbish entries are skipped, not trusted.
        assert_eq!(
            map_project("x-1", "x-*=Bad Name,=y,novalue,x-*=good"),
            "good"
        );
        assert_eq!(map_project("x-1", ""), "x-1");
    }

    #[test]
    fn a_gathered_directory_gives_its_area_as_a_role() {
        let map = "demo-*=demo,lab=demo,lab-*=demo,core-worktrees=core,x-*=x";
        assert_eq!(role_of("demo-wifi", map).as_deref(), Some("wifi"));
        assert_eq!(
            role_of("demo-iso-laptop", map).as_deref(),
            Some("iso-laptop")
        );
        assert_eq!(role_of("lab-perf-test", map).as_deref(), Some("perf-test"));
        // Not gathered by a prefix, not gathered at all, or no usable name left: no area.
        assert_eq!(role_of("core-worktrees", map), None);
        assert_eq!(role_of("demo", map), None);
        assert_eq!(role_of("shop-frontend", map), None);
        assert_eq!(role_of("x-2024", map), None, "a role starts with a letter");
        assert_eq!(role_of("demo-wifi", ""), None);
        let long = format!("demo-{}", "a".repeat(40));
        assert_eq!(role_of(&long, map).unwrap().len(), 24);
    }

    #[test]
    fn a_worktree_belongs_to_the_repository_it_was_made_from() {
        let root = dir("git");
        let repo = root.join("core");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str], cwd: &Path| {
            Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(cwd)
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
        };
        if !git(&["init", "-q"], &repo)
            || !git(&["commit", "-q", "--allow-empty", "-m", "x"], &repo)
        {
            eprintln!("git is not available: skipped");
            return;
        }
        std::fs::create_dir_all(root.join("worktrees")).unwrap();
        let wt = root.join("worktrees/core-claude-names");
        assert!(git(
            &["worktree", "add", "-q", "-b", "b", wt.to_str().unwrap()],
            &repo
        ));
        assert_eq!(
            at(&root, "worktrees/core-claude-names").as_deref(),
            Some("core")
        );
        // A repository outside the root does not count.
        let other = dir("elsewhere");
        let foreign = other.join("proj");
        std::fs::create_dir_all(&foreign).unwrap();
        assert!(git(&["init", "-q"], &foreign));
        assert!(git(&["commit", "-q", "--allow-empty", "-m", "x"], &foreign));
        let wt2 = root.join("worktrees/foreign");
        assert!(git(
            &["worktree", "add", "-q", "-b", "c", wt2.to_str().unwrap()],
            &foreign
        ));
        assert_eq!(at(&root, "worktrees/foreign"), None);
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(other).unwrap();
    }
}
