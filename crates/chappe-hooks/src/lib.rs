//! `chappe`: the command agents use to tell the bus what they work on.
//!
//! It talks only to the service, one request per command. If the service
//! cannot be reached the command says so and exits cleanly: an agent must not
//! stop its work because the bus is down.

pub mod args;
pub mod doctor;
pub mod hook;
pub mod waiter;

use std::collections::HashMap;
use std::io::Write;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use args::{Command, KINDS, Message, Register, USAGE};

mod activity;
mod client;
mod coord;
mod headless;
mod http;
mod install_hooks;
mod project;
mod repo_file;
mod report;
mod stats_cmd;
mod text;
use text::table;
mod version;
mod workdir;
mod wrap;
use client::*;
use report::*;

const TIMEOUT: Duration = Duration::from_secs(10);

/// The environment `run` reads, so a test can supply its own.
#[derive(Clone, Debug)]
pub struct Env {
    pub vars: HashMap<String, String>,
    pub cwd: Option<String>,
}

impl Env {
    pub fn from_process() -> Env {
        Env {
            vars: std::env::vars().collect(),
            cwd: std::env::current_dir()
                .ok()
                .map(|p| p.display().to_string()),
        }
    }

    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        self.vars
            .get(name)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    /// The home directory: `HOME`, else `USERPROFILE` (Windows outside Git Bash).
    pub(crate) fn home(&self) -> Option<&str> {
        self.get("HOME").or(self.get("USERPROFILE"))
    }

    /// The id the tool gives its own session in the environment of its commands.
    /// A Codex started from a Claude Code session inherits its variables, so the
    /// ones of the tool that runs the command come first.
    pub fn tool_session_id(&self) -> Option<&str> {
        let claude = ["CLAUDE_CODE_SESSION_ID"];
        let codex = ["CODEX_THREAD_ID", "CODEX_SESSION_ID"];
        let (first, second) = if self.running_in() == Some("codex") {
            (&codex[..], &claude[..])
        } else {
            (&claude[..], &codex[..])
        };
        first
            .iter()
            .chain(second)
            .find_map(|name| self.get(name))
            .filter(|id| safe_name(id))
    }

    /// The name of the session as the owner knows it: `CHAPPE_NAME`, or the
    /// title Claude Code keeps for the session in `~/.claude/sessions`.
    pub fn session_name(&self, session_id: Option<&str>) -> Option<String> {
        let name = self
            .get("CHAPPE_NAME")
            .map(str::to_string)
            .or_else(|| self.claude_session_name(session_id?))?;
        // The service refuses what it cannot show; a title that is too long
        // or has odd characters must not cost the session its registration.
        let name: String = name
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .filter(|c| !c.is_control())
            .take(60)
            .collect();
        (!name.is_empty()).then_some(name)
    }

    fn claude_session_name(&self, session_id: &str) -> Option<String> {
        let dir = match self.get("CLAUDE_CONFIG_DIR") {
            Some(d) => std::path::PathBuf::from(d),
            None => std::path::PathBuf::from(self.get("HOME").or(self.get("USERPROFILE"))?)
                .join(".claude"),
        }
        .join("sessions");
        let mut found: Option<(i64, String)> = None;
        for entry in std::fs::read_dir(dir).ok()?.flatten() {
            let Ok(text) = std::fs::read_to_string(entry.path()) else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
                continue;
            };
            if v["sessionId"].as_str() != Some(session_id) {
                continue;
            }
            let Some(name) = v["name"].as_str().filter(|n| !n.trim().is_empty()) else {
                continue;
            };
            let at = v["updatedAt"].as_i64().unwrap_or(0);
            if found.as_ref().is_none_or(|(best, _)| at >= *best) {
                found = Some((at, name.trim().to_string()));
            }
        }
        found.map(|(_, name)| name)
    }

    /// Where handles are remembered: `~/.local/state/chappe/handles/` (`%LOCALAPPDATA%` on Windows).
    pub(crate) fn handles_dir(&self) -> Option<std::path::PathBuf> {
        let base = self
            .get("XDG_STATE_HOME")
            .map(str::to_string)
            .or_else(|| self.get("LOCALAPPDATA").map(str::to_string))
            .or_else(|| self.get("HOME").map(|h| format!("{h}/.local/state")))?;
        Some(
            std::path::PathBuf::from(base)
                .join("chappe")
                .join("handles"),
        )
    }

    /// The handle `register` printed for the tool session with this id.
    pub fn remembered_handle(&self, session_id: &str) -> Option<String> {
        if !safe_name(session_id) {
            return None;
        }
        let text = std::fs::read_to_string(self.handles_dir()?.join(session_id)).ok()?;
        Some(text.trim().to_string()).filter(|h| !h.is_empty())
    }

    pub fn remember_handle(&self, session_id: &str, handle: &str) {
        if !safe_name(session_id) {
            return;
        }
        if let Some(dir) = self.handles_dir() {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(dir.join(session_id), format!("{handle}\n"));
        }
    }

    pub fn forget_handle(&self, session_id: &str) {
        if let (true, Some(dir)) = (safe_name(session_id), self.handles_dir()) {
            let _ = std::fs::remove_file(dir.join(session_id));
        }
    }

    /// The tool whose session runs this command, from what the tool puts in the
    /// environment of its commands and hooks.
    fn running_in(&self) -> Option<&'static str> {
        if self.get("CODEX_THREAD_ID").is_some() || self.get("CODEX_SESSION_ID").is_some() {
            Some("codex")
        } else if self.get("CLAUDECODE").is_some() || self.get("CLAUDE_CODE_SESSION_ID").is_some() {
            Some("claude")
        } else if self.get("ANTIGRAVITY_CONVERSATION_ID").is_some() {
            Some("antigravity")
        } else {
            None
        }
    }

    /// `~/.config/chappe/token.<tool>` for the tool that runs the command, else
    /// `~/.config/chappe/token` (`%APPDATA%\chappe` on Windows). A machine has
    /// one token per tool, so one file cannot serve Claude Code and Codex both.
    fn default_token_file(&self) -> Option<String> {
        let dir = self
            .get("XDG_CONFIG_HOME")
            .map(str::to_string)
            .or_else(|| self.get("APPDATA").map(str::to_string))
            .or_else(|| self.get("HOME").map(|h| format!("{h}/.config")))?;
        let plain = format!("{dir}/chappe/token");
        let Some(tool) = self.running_in() else {
            return Some(plain);
        };
        let per_tool = format!("{plain}.{tool}");
        Some(if std::path::Path::new(&per_tool).exists() {
            per_tool
        } else {
            plain
        })
    }

    /// The address of the service: `CHAPPE_URL`. There is no built-in default, so
    /// a command never talks to a server its owner did not choose.
    pub(crate) fn url(&self) -> Result<String, String> {
        self.get("CHAPPE_URL")
            .map(|u| u.trim().to_string())
            .ok_or_else(|| "no service address: set CHAPPE_URL".to_string())
    }

    /// The token, from the environment or its file. Never from the command line.
    pub(crate) fn token(&self) -> Result<String, String> {
        if let Some(t) = self.get("CHAPPE_TOKEN") {
            return Ok(t.trim().to_string());
        }
        let file = self
            .get("CHAPPE_TOKEN_FILE")
            .map(str::to_string)
            .or_else(|| self.default_token_file())
            .ok_or("no token: set CHAPPE_TOKEN or CHAPPE_TOKEN_FILE")?;
        let text = std::fs::read_to_string(&file).map_err(|e| {
            format!("no token: cannot read {file} ({e}); set CHAPPE_TOKEN or CHAPPE_TOKEN_FILE")
        })?;
        match text.trim() {
            "" => Err(format!("no token: {file} is empty")),
            token => Ok(token.to_string()),
        }
    }
}

/// The handle: `--handle`, `CHAPPE_HANDLE`, or the one `register` remembered
/// for this tool session.
/// Whether `leave` must leave the session alone: the caller is a subagent, by the flag or by
/// `CHAPPE_SUBAGENT` in its environment (ADR 0006, decision 5).
fn leave_is_ignored(flag: bool, env: &Env) -> bool {
    flag || env.get("CHAPPE_SUBAGENT").is_some_and(|v| v != "0")
}

fn handle_of(given: Option<String>, env: &Env) -> Result<String, String> {
    given
        .or_else(|| env.get("CHAPPE_HANDLE").map(str::to_string))
        .or_else(|| {
            env.tool_session_id()
                .and_then(|id| env.remembered_handle(id))
        })
        .ok_or_else(|| {
            "no handle: pass --handle or set CHAPPE_HANDLE (register prints it)".to_string()
        })
}

fn ago(secs: i64) -> String {
    match secs {
        ..=59 => "now".into(),
        60..=3599 => format!("{}m ago", secs / 60),
        _ => format!("{}h ago", secs / 3600),
    }
}

/// An activity older than this is not what the session does now.
const DOING_FRESH_SECS: i64 = 600;

/// `Bash: cargo test, 2 files`; `-` when nothing is known or it is old.
fn doing_cell(activity: Option<&ActivityRow>) -> String {
    let Some(a) = activity.filter(|a| a.secs_ago <= DOING_FRESH_SECS) else {
        return "-".into();
    };
    let mut parts: Vec<String> = Vec::new();
    match (a.tool.as_deref(), a.command.as_deref()) {
        (Some(tool), Some(command)) => parts.push(format!("{tool}: {command}")),
        (Some(tool), None) => parts.push(tool.to_string()),
        (None, Some(command)) => parts.push(command.to_string()),
        (None, None) => {}
    }
    match a.files.len() {
        0 => {}
        1 => parts.push("1 file".into()),
        n => parts.push(format!("{n} files")),
    }
    if parts.is_empty() {
        "-".into()
    } else {
        parts.join(", ")
    }
}

fn who_table(rows: &[Row]) -> String {
    if rows.is_empty() {
        return "nobody is registered\n".to_string();
    }
    let mut cells = vec![
        [
            "HANDLE", "NAME", "ROLES", "AGENT", "PROJECT", "BRANCH", "ISSUE", "STATE", "SIGNAL",
        ]
        .map(String::from)
        .to_vec(),
    ];
    let doing = rows.iter().any(|r| r.activity.is_some());
    if doing {
        cells[0].push("DOING".into());
    }
    for r in rows {
        let mut cell = vec![
            r.handle.clone(),
            r.name.clone().unwrap_or_else(|| "-".into()),
            r.roles.join(","),
            r.agent.clone(),
            r.project.clone(),
            r.branch.clone().unwrap_or_else(|| "-".into()),
            r.issue.clone().unwrap_or_else(|| "-".into()),
            if r.host_down {
                format!("{} (host down)", r.state)
            } else {
                r.state.clone()
            },
            ago(r.last_seen_secs_ago),
        ];
        if doing {
            cell.push(doing_cell(r.activity.as_ref()));
        }
        cells.push(cell);
    }
    table(&cells)
}

/// The rows on `branch`. The service filters already; a server older than the
/// filter ignores it and sends every session, so the client checks too.
fn on_branch(mut rows: Vec<Row>, branch: Option<&str>) -> Vec<Row> {
    if let Some(branch) = branch.map(str::trim) {
        rows.retain(|r| r.branch.as_deref() == Some(branch));
    }
    rows
}

fn query(project: Option<&str>, role: Option<&str>, branch: Option<&str>) -> String {
    let encode = |s: &str| -> String {
        s.bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b == b'-' {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect()
    };
    let parts: Vec<String> = [("project", project), ("role", role), ("branch", branch)]
        .into_iter()
        .filter_map(|(k, v)| v.map(|v| format!("{k}={}", encode(v))))
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!("?{}", parts.join("&"))
    }
}

fn register(client: &Client, r: Register, env: &Env) -> Result<Reply, String> {
    let project = r.project.as_deref().ok_or("register needs --project")?;
    if r.roles.is_empty() {
        return Err(
            "register needs --role (the areas you answer for: browser, audio, kernel, ...)".into(),
        );
    }
    let worktree = r.worktree.as_deref().or(env.cwd.as_deref());
    // The tool tells its commands the id of the session: the host needs it to wake it.
    let session_id = r.session_id.as_deref().or(env.tool_session_id());
    let name = r.name.clone().or_else(|| env.session_name(session_id));
    if let Some(warning) = unnamed_register_warning(name.as_deref(), session_id) {
        eprintln!("{warning}");
    }
    let mut body = RegisterBody {
        roles: &r.roles,
        project,
        issue: r.issue.as_deref(),
        branch: r.branch.as_deref(),
        worktree,
        session_id,
        transcript: r.transcript.as_deref(),
        name: name.as_deref(),
        name_by_hand: r.name.is_some(),
        roles_by_hand: r.roles_by_hand,
        project_by_hand: r.project_by_hand,
        ephemeral: r.ephemeral || env.headless(),
    };
    let reply = client.post_json("/v1/sessions", &body);
    if refuses_manual_flags(&reply)
        && (body.name_by_hand || body.roles_by_hand || body.project_by_hand || body.ephemeral)
    {
        // A service older than this client does not know the fields: register without them.
        body.name_by_hand = false;
        body.roles_by_hand = false;
        body.project_by_hand = false;
        body.ephemeral = false;
        return Ok(client.post_json("/v1/sessions", &body));
    }
    Ok(reply)
}

/// The warning for a manual `register` that has neither a name nor a session id:
/// it has no identity, so the service mints a new session on every call (#247).
fn unnamed_register_warning(name: Option<&str>, session_id: Option<&str>) -> Option<&'static str> {
    (name.is_none() && session_id.is_none()).then_some(
        "chappe: warning: register without --name or a session id has no identity: every call creates a new session; pass a stable --name to keep one handle",
    )
}

/// Whether a service that predates hand-set registration fields turned them away.
fn refuses_manual_flags(reply: &Reply) -> bool {
    matches!(reply, Reply::Refused { status: 422, reason } if ["name_by_hand", "roles_by_hand", "project_by_hand", "ephemeral"].iter().any(|field| reason.contains(field)))
}

/// A message of one of the kinds. An `ask` without `--send` only looks: it asks
/// the service who would get it and shows that, so that the agent can see
/// whether the answer is on the board already.
fn message(client: &Client, m: Message, env: &Env) -> Result<Reply, String> {
    let m = text::resolve_text(m, &mut std::io::stdin())?;
    let handle = handle_of(m.handle.clone(), env)?;
    let body = MessageBody {
        handle: &handle,
        kind: &m.kind,
        to: m.to.as_deref(),
        topic: m.topic.as_deref(),
        what: m.what.as_deref(),
        why: m.why.as_deref(),
        expect: m.expect.as_deref(),
        by: m.by.as_deref(),
        link: m.link.as_deref(),
        ask: m.ask,
        result: m.result.as_deref(),
        pull: m.pull.as_deref(),
        head: m.head.as_deref(),
        reason: m.reason.as_deref(),
        action: m.action.as_deref(),
        target: m.target.as_deref(),
        wait: m.wait,
        queue: m.queue,
        dry_run: m.kind == "ask" && !m.send,
    };
    Ok(client.post_json("/v1/messages", &body))
}

/// Runs one command; returns the exit status.
pub fn run(args: &[String], env: &Env, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    if let Some(code) = repo_file::dispatch(args, env, out, err) {
        return code;
    }
    if let Some(code) = stats_cmd::dispatch(args, env, out, err) {
        return code;
    }
    let command = match args::parse(args) {
        Ok(Command::Help) => {
            let _ = writeln!(out, "{USAGE}");
            return 0;
        }
        Ok(c) => c,
        Err(e) => {
            let _ = writeln!(err, "chappe: {e}\n\n{USAGE}");
            return 2;
        }
    };
    // The doctor looks at a missing token too, so it comes before the token is needed.
    if command == Command::Doctor {
        return doctor::run(env, out);
    }
    if let Command::InstallHooks { config_dir } = &command {
        return install_hooks::run(config_dir.as_deref(), env, out);
    }
    if let Command::Run(r) = &command {
        return wrap::run(r, env, err);
    }
    let token = match env.token() {
        Ok(t) => t,
        Err(e) => {
            let _ = writeln!(err, "chappe: {e}");
            return 1;
        }
    };
    let url = match env.url() {
        Ok(u) => u,
        Err(e) => {
            let _ = writeln!(err, "chappe: {e}");
            return 1;
        }
    };
    let client = Client::new(&url, token);

    let mut registered_session: Option<String> = None;
    let who_branch = match &command {
        Command::Who { branch, .. } => branch.clone(),
        _ => None,
    };
    let reply = match command {
        Command::Register(r) => {
            registered_session = r
                .session_id
                .clone()
                .or_else(|| env.tool_session_id().map(str::to_string));
            register(&client, r, env)
        }
        Command::Beat { handle } => {
            handle_of(handle, env).map(|h| client.post_empty(&format!("/v1/sessions/{h}/beat")))
        }
        Command::Leave { handle, subagent } => {
            if leave_is_ignored(subagent, env) {
                // The subagent acts as its parent; ending the session would end the parent's.
                let _ = writeln!(out, "ok");
                return 0;
            }
            handle_of(handle, env).map(|h| client.delete(&format!("/v1/sessions/{h}")))
        }
        Command::Who {
            project,
            role,
            branch,
        } => Ok(client.get(&format!(
            "/v1/sessions{}",
            query(project.as_deref(), role.as_deref(), branch.as_deref())
        ))),
        Command::TopicCreate {
            name,
            about,
            handle,
        } => handle_of(handle, env).map(|h| {
            client.post_json(
                "/v1/topics",
                &TopicBody {
                    handle: &h,
                    name: &name,
                    about: about.as_deref(),
                },
            )
        }),
        Command::Topics { project, all } => {
            let mut q = query(project.as_deref(), None, None);
            if all {
                q.push(if q.is_empty() { '?' } else { '&' });
                q.push_str("all=1");
            }
            Ok(client.get(&format!("/v1/topics{q}")))
        }
        Command::Message(m) => message(&client, m, env),
        command @ (Command::Lease(_) | Command::Quiet(_) | Command::Watch { .. }) => {
            coord::send(&client, command, env)
        }
        Command::Policy { project } => Ok(client.get(&format!(
            "/v1/policy{}",
            query(project.as_deref(), None, None)
        ))),
        Command::Inbox { handle } => handle_of(handle, env).map(|h| {
            client.post_json(
                "/v1/inbox",
                &InboxBody {
                    handle: &h,
                    name: None,
                    project: None,
                    worktree: None,
                    branch: None,
                    activity: None,
                },
            )
        }),
        Command::Sent { handle, id } => handle_of(handle, env).map(|h| {
            let query = id.map_or(String::new(), |id| format!("?id={id}"));
            client.get(&format!("/v1/sessions/{h}/sent{query}"))
        }),
        Command::Take {
            handle,
            pull,
            head,
            reason,
        } => match pull {
            None => Err("take needs --pull OWNER/REPO#N".to_string()),
            Some(pull) => handle_of(handle, env).map(|h| {
                let body = TakeBody {
                    handle: &h,
                    pull: &pull,
                    head: head.as_deref(),
                    reason: reason.as_deref(),
                };
                client.post_json("/v1/pulls/take", &body)
            }),
        },
        Command::Reply {
            handle,
            thread,
            text,
        } => match (thread, text) {
            (Some(thread), Some(text)) => handle_of(handle, env).map(|h| {
                let body = ReplyBody {
                    handle: &h,
                    thread,
                    text: &text,
                };
                client.post_json("/v1/threads/reply", &body)
            }),
            _ => Err("reply needs --thread NUMBER and --text TEXT".to_string()),
        },
        Command::Help | Command::Doctor | Command::InstallHooks { .. } | Command::Run(_) => {
            unreachable!("handled above")
        }
    };
    let reply = match reply {
        Ok(r) => r,
        Err(e) => {
            let _ = writeln!(err, "chappe: {e}");
            return 2;
        }
    };

    match reply {
        Reply::Ok(body) => {
            let unexpected = |err: &mut dyn Write| {
                let _ = writeln!(err, "chappe: the service sent an unexpected answer");
                1
            };
            match args.first().map(String::as_str) {
                Some("lease" | "quiet" | "watch") => return coord::print(&body, out, err),
                Some("register") => match serde_json::from_str::<Handle>(&body) {
                    Ok(h) => {
                        if let Some(id) = registered_session.as_deref() {
                            env.remember_handle(id, &h.handle);
                        }
                        let _ = writeln!(out, "{}", h.handle);
                        let _ = writeln!(
                            err,
                            "chappe: registered; use --handle {} (or CHAPPE_HANDLE) with beat and leave",
                            h.handle
                        );
                        if let Some(briefing) = &h.briefing {
                            let _ = writeln!(err, "{briefing}");
                        }
                    }
                    Err(_) => return unexpected(err),
                },
                Some("who") => match serde_json::from_str::<Vec<Row>>(&body) {
                    Ok(rows) => {
                        let rows = on_branch(rows, who_branch.as_deref());
                        let _ = write!(out, "{}", who_table(&rows));
                    }
                    Err(_) => return unexpected(err),
                },
                Some("policy") => match serde_json::from_str::<Vec<PolicyRow>>(&body) {
                    Ok(rows) => {
                        let _ = write!(out, "{}", policy_table(&rows));
                    }
                    Err(_) => return unexpected(err),
                },
                Some("topics") => match serde_json::from_str::<Vec<TopicRow>>(&body) {
                    Ok(rows) => {
                        let _ = write!(out, "{}", topics_table(&rows));
                    }
                    Err(_) => return unexpected(err),
                },
                Some("topic") => match serde_json::from_str::<TopicRow>(&body) {
                    Ok(t) => {
                        let _ = writeln!(out, "created #{} in {}", t.name, t.project);
                        let _ = writeln!(
                            out,
                            "It is listed by `chappe topics` after its first message; `chappe topics --all` lists it now."
                        );
                    }
                    Err(_) => return unexpected(err),
                },
                Some("inbox") => match serde_json::from_str::<InboxAnswer>(&body) {
                    Ok(a) => {
                        for note in &a.notes {
                            let _ = writeln!(out, "{note}\n");
                        }
                        if !a.messages.is_empty() {
                            let blocks: Vec<&str> =
                                a.messages.iter().map(|m| m.rendered.as_str()).collect();
                            let _ = writeln!(out, "{}", blocks.join("\n\n---\n\n"));
                        } else if a.waiting > 0 {
                            let _ = writeln!(
                                out,
                                "{} message(s) are waiting; they come with the next inbox in {} s",
                                a.waiting,
                                a.next_in_secs.unwrap_or(0)
                            );
                        } else if a.notes.is_empty() {
                            let _ = writeln!(out, "no new messages");
                        }
                    }
                    Err(_) => return unexpected(err),
                },
                Some("sent") => match serde_json::from_str::<Vec<SentAskRow>>(&body) {
                    Ok(rows) => {
                        let _ = write!(out, "{}", sent_asks_report(&rows));
                    }
                    Err(_) => return unexpected(err),
                },
                Some("reply") => match serde_json::from_str::<RepliedRow>(&body) {
                    Ok(r) => {
                        let _ = writeln!(out, "{}", replied_report(&r));
                    }
                    Err(_) => return unexpected(err),
                },
                Some("take") => match serde_json::from_str::<TakenRow>(&body) {
                    Ok(t) => {
                        let _ = writeln!(out, "{}", taken_report(&t));
                    }
                    Err(_) => return unexpected(err),
                },
                Some(kind) if KINDS.contains(&kind) => match serde_json::from_str::<SentRow>(&body)
                {
                    Ok(row) => {
                        if !row.dry_run && kind == "ask" && args.iter().any(|a| a == "--wait") {
                            let _ =
                                writeln!(out, "sent, not waiting here: the answer will wake you");
                        }
                        let _ = write!(out, "{}", sent_report(&row, kind));
                        // Looking is not sending: a script must not take it for done.
                        if row.dry_run {
                            return 1;
                        }
                    }
                    Err(_) => return unexpected(err),
                },
                _ => {
                    let _ = writeln!(out, "ok");
                }
            }
            0
        }
        Reply::Refused { status: 401, .. } => {
            let _ = writeln!(
                err,
                "chappe: the token was rejected; ask the owner for a token for this machine and tool"
            );
            1
        }
        Reply::Refused {
            status: 429,
            reason,
        } => {
            let _ = writeln!(err, "chappe: refused: {reason}");
            1
        }
        Reply::Refused {
            status: 409,
            reason,
        } => {
            // A take that lost says only who has it.
            let not_sent = if args.first().map(String::as_str) == Some("take") {
                ""
            } else {
                "not sent: "
            };
            let _ = writeln!(err, "chappe: {not_sent}{reason}");
            1
        }
        Reply::Refused { reason, .. } => {
            let _ = writeln!(err, "chappe: {reason}");
            1
        }
        Reply::Down(why) => {
            // The bus being down must not stop the agent's work.
            let _ = writeln!(
                err,
                "chappe: chappe-bus is not reachable ({why}); nothing was recorded, carry on"
            );
            0
        }
    }
}

#[cfg(test)]
#[path = "lib_test.rs"]
mod tests;

#[cfg(test)]
mod subagent_tests {
    use super::*;

    fn env(vars: &[(&str, &str)]) -> Env {
        Env {
            vars: vars
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            cwd: None,
        }
    }

    #[test]
    fn leave_is_ignored_for_a_subagent_only() {
        assert!(!leave_is_ignored(false, &env(&[])));
        assert!(leave_is_ignored(true, &env(&[])));
        assert!(leave_is_ignored(false, &env(&[("CHAPPE_SUBAGENT", "1")])));
        assert!(!leave_is_ignored(false, &env(&[("CHAPPE_SUBAGENT", "0")])));
        assert!(!leave_is_ignored(false, &env(&[("CHAPPE_SUBAGENT", "")])));
    }
}
