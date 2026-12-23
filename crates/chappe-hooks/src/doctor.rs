//! `chappe doctor`: why a session is not on the bus, in one screen.
//!
//! The usual reasons are quiet. A session that is not started from a terminal (a
//! desktop app, a service) has no `~/.local/bin` in its `PATH`, so a hook fails with
//! "command not found" and nobody sees it; a token is missing or was rotated; the
//! directory is in the wrong project; the host daemon of the machine is down. The
//! doctor looks at each of these the way the thing that needs it would, and says
//! `ok`, `warn` (works, but check) or `FAIL` (does not work). It never prints a token.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::version::{self, HostStatus, WhoAmI};
use crate::{Client, Env, Reply, hook};

mod agent;
mod antigravity;
pub(crate) mod config_dirs;
mod repo_config;
mod waiter;

/// The commands of the bus that a session or a machine needs; only the first is
/// needed by a hook.
const COMMANDS: [(&str, bool); 2] = [("chappe", true), ("chappe-host", false)];

/// What the `PATH` of a session not started from a terminal usually holds.
#[cfg(target_os = "macos")]
const BARE_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";
#[cfg(not(target_os = "macos"))]
const BARE_PATH: &str = "/usr/local/bin:/usr/bin:/bin";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    Ok,
    Warn,
    Fail,
}

struct Report<'a> {
    out: &'a mut dyn Write,
    fails: usize,
    warns: usize,
}

impl Report<'_> {
    fn line(&mut self, level: Level, what: &str, detail: &str) {
        let tag = match level {
            Level::Ok => "ok",
            Level::Warn => {
                self.warns += 1;
                "warn"
            }
            Level::Fail => {
                self.fails += 1;
                "FAIL"
            }
        };
        let _ = writeln!(self.out, "{tag:<5} {what:<32} {detail}");
    }

    fn heading(&mut self, text: &str) {
        let _ = writeln!(self.out, "\n{text}");
    }
}

/// `$HOME`, `${HOME}`, a leading `~` and `$PATH` replaced; nothing else is expanded.
fn expand(text: &str, home: &str, path: &str) -> String {
    let text = match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{home}{rest}"),
        _ => text.to_string(),
    };
    text.replace("${HOME}", home)
        .replace("$HOME", home)
        .replace("${PATH}", path)
        .replace("$PATH", path)
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// The directories of a `PATH` value. On Unix they are separated by `:`; on Windows
/// by `;`, but a hook command run by Git Bash puts `:`-separated parts in front, so
/// a `:` separates there too unless it follows a drive letter (`C:`).
fn path_dirs(path: &str, windows: bool) -> Vec<String> {
    let (mut dirs, mut dir) = (Vec::new(), String::new());
    for c in path.chars() {
        let drive = windows
            && c == ':'
            && dir.trim_start_matches('"').len() == 1
            && dir.ends_with(|d: char| d.is_ascii_alphabetic());
        if c == ';' && windows || c == ':' && !drive {
            dirs.push(std::mem::take(&mut dir));
        } else {
            dir.push(c);
        }
    }
    dirs.push(dir);
    // Windows allows a quoted entry: `"C:\Program Files\x"`; Git Bash writes
    // `C:\x` as `/c/x`.
    for d in &mut dirs {
        if windows && d.len() > 1 && d.starts_with('"') && d.ends_with('"') {
            *d = d[1..d.len() - 1].to_string();
        }
        let b = d.as_bytes();
        if windows
            && b.len() >= 2
            && b[0] == b'/'
            && b[1].is_ascii_alphabetic()
            && (b.len() == 2 || b[2] == b'/')
        {
            *d = format!(
                "{}:/{}",
                (b[1] as char).to_ascii_uppercase(),
                d.get(3..).unwrap_or("")
            );
        }
    }
    dirs.retain(|d| !d.is_empty());
    dirs
}

/// The names a program is run by: on Windows, without an extension, also as
/// `name.exe` and the other extensions Windows (and Git Bash) runs.
fn program_names(name: &str, windows: bool) -> Vec<String> {
    if windows && Path::new(name).extension().is_none() {
        std::iter::once(name.to_string())
            .chain([".exe", ".cmd", ".bat", ".com"].map(|ext| format!("{name}{ext}")))
            .collect()
    } else {
        vec![name.to_string()]
    }
}

/// Where `name` is found in the directories of `path`.
fn find_in_path(name: &str, path: &str, windows: bool) -> Option<PathBuf> {
    let names = program_names(name, windows);
    path_dirs(path, windows)
        .iter()
        .flat_map(|dir| names.iter().map(move |n| Path::new(dir).join(n)))
        .find(|candidate| is_executable(candidate))
}

/// The `PATH` a hook starts with: on Windows the hook inherits the user's `PATH`
/// (Claude Code starts it through Git Bash), elsewhere a bare system `PATH`.
fn bare_path(env: &Env, windows: bool) -> String {
    match env.get("CHAPPE_DOCTOR_HOOK_PATH") {
        Some(path) => path.to_string(),
        None if windows => env.get("PATH").unwrap_or("").to_string(),
        None => BARE_PATH.to_string(),
    }
}

/// Words of a command line, with single and double quotes honoured. Enough for a
/// hook command; this is not a shell.
fn words(line: &str) -> Vec<String> {
    let (mut out, mut word, mut quote, mut started) = (Vec::new(), String::new(), None, false);
    for c in line.chars() {
        match (c, quote) {
            ('"' | '\'', None) => {
                quote = Some(c);
                started = true;
            }
            (c, Some(q)) if c == q => quote = None,
            (c, None) if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (c, _) => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        out.push(word);
    }
    out
}

/// What a hook command runs: the program, and the `PATH` the command sets for it
/// (`PATH=$HOME/.local/bin:$PATH chappe hook claude SessionStart`), if it sets one.
#[derive(Debug, PartialEq, Eq)]
struct HookCall {
    program: String,
    path: Option<String>,
}

/// Reads a hook command: leading `NAME=value` words are assignments (only `PATH`
/// matters, with `$PATH` standing for `base`), the next word is the program.
fn parse_hook_command(command: &str, home: &str, base: &str) -> Option<HookCall> {
    let mut path = None;
    for word in words(command) {
        match word.split_once('=') {
            Some((name, value))
                if !name.is_empty()
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && !name.starts_with(|c: char| c.is_ascii_digit()) =>
            {
                if name == "PATH" {
                    path = Some(expand(value, home, base));
                }
            }
            _ => {
                return Some(HookCall {
                    program: expand(&word, home, base),
                    path,
                });
            }
        }
    }
    None
}

/// The program of a hook as the hook finds it: a path as written, else the first
/// match in `path`.
fn resolve_program(program: &str, path: &str, windows: bool) -> Option<PathBuf> {
    if program.contains('/') || windows && program.contains('\\') {
        return program_names(program, windows)
            .into_iter()
            .map(PathBuf::from)
            .find(|p| is_executable(p));
    }
    find_in_path(program, path, windows)
}

/// Whether a hook command runs `chappe hook claude`, not another tool's `hook claude`
/// (`rtk hook claude`, say): the program is `chappe`, bare or by its path.
fn is_chappe_hook(command: &str) -> bool {
    is_chappe_hook_of(command, "claude")
}

/// Whether a hook command runs `chappe hook <tool>`.
fn is_chappe_hook_of(command: &str, tool: &str) -> bool {
    command.contains(&format!("hook {tool}"))
        && command.split_whitespace().any(|w| {
            let w = w.trim_matches(|c| c == '"' || c == '\'');
            let name = w.rsplit(['/', '\\']).next().unwrap_or(w);
            name == "chappe" || name == "chappe.exe"
        })
}

/// The commands of the hooks of Claude Code that run `chappe hook claude`, in the
/// settings text of one file.
pub(crate) fn hook_commands_in(settings: &str) -> Vec<String> {
    let Ok(json) = serde_json::from_str::<Value>(settings) else {
        return vec![];
    };
    let mut out = Vec::new();
    for groups in json["hooks"]
        .as_object()
        .into_iter()
        .flat_map(|events| events.values())
    {
        for group in groups.as_array().into_iter().flatten() {
            for hook in group["hooks"].as_array().into_iter().flatten() {
                if let Some(command) = hook["command"].as_str()
                    && is_chappe_hook(command)
                    && !out.iter().any(|c| c == command)
                {
                    out.push(command.to_string());
                }
            }
        }
    }
    out
}

/// A string value of the `env` block of one Claude Code settings text.
fn settings_env_in(settings: &str, key: &str) -> Option<String> {
    let json = serde_json::from_str::<Value>(settings).ok()?;
    json["env"][key].as_str().map(str::to_string)
}

/// What a session of the tool has that a plain shell lacks, so the doctor does not
/// call a working machine broken: the `CHAPPE_*` values Claude Code sets from the `env`
/// of its settings, and, where there is no plain token file, the token file of a tool.
/// Returns the environment to judge by and where each value came from.
fn as_a_session_would_see(env: &Env) -> (Env, HashMap<&'static str, String>) {
    const FROM_SETTINGS: [&str; 5] = [
        "CHAPPE_URL",
        "CHAPPE_TOKEN_FILE",
        "CHAPPE_PROJECTS_ROOT",
        "CHAPPE_PROJECT",
        "CHAPPE_ROLES",
    ];
    let mut seen = env.clone();
    let mut from = HashMap::new();
    // The nearest project settings win over the user's.
    let mut files = settings_files(env);
    if !files.is_empty() && env.home().is_some() {
        files.rotate_left(1);
    }
    for key in FROM_SETTINGS {
        if env.get(key).is_some() {
            continue;
        }
        for file in &files {
            let value = std::fs::read_to_string(file)
                .ok()
                .and_then(|t| settings_env_in(&t, key))
                .filter(|v| !v.is_empty());
            if let Some(v) = value {
                seen.vars.insert(key.to_string(), v);
                from.insert(key, format!("from the env of {}", shown(file, env.home())));
                break;
            }
        }
    }
    if env.running_in().is_none()
        && seen.get("CHAPPE_TOKEN").is_none()
        && seen.get("CHAPPE_TOKEN_FILE").is_none()
        && let Some(plain) = seen.default_token_file()
        && !Path::new(&plain).exists()
        && let Some((tool, file)) = ["claude", "codex", "antigravity"]
            .into_iter()
            .map(|t| (t, format!("{plain}.{t}")))
            .find(|(_, f)| Path::new(f).exists())
    {
        seen.vars.insert("CHAPPE_TOKEN_FILE".into(), file);
        from.insert(
            "CHAPPE_TOKEN_FILE",
            format!("a plain shell has no tool: the token of {tool}"),
        );
    }
    (seen, from)
}

/// The settings files of Claude Code that apply here: the user's, then the project's
/// (`.claude/settings.json` and `.claude/settings.local.json` of the working directory
/// and of every directory above it).
fn settings_files(env: &Env) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if let Some(home) = env.home() {
        files.push(Path::new(home).join(".claude/settings.json"));
    }
    let mut dir = env.cwd.as_deref().map(PathBuf::from);
    while let Some(d) = dir {
        files.push(d.join(".claude/settings.json"));
        files.push(d.join(".claude/settings.local.json"));
        dir = d.parent().map(Path::to_path_buf);
    }
    // The home is usually above the working directory: read its settings once.
    // Windows paths ignore case.
    let key = |f: &PathBuf| {
        let s = f.display().to_string().replace('\\', "/");
        if cfg!(windows) {
            s.to_ascii_lowercase()
        } else {
            s
        }
    };
    let mut seen = Vec::new();
    files.retain(|f| {
        let k = key(f);
        let new = !seen.contains(&k);
        seen.push(k);
        new
    });
    files
}

fn shown(path: &Path, home: Option<&str>) -> String {
    let text = path.display().to_string();
    // ASCII case folding keeps byte offsets, so `rest` can be cut from `text`.
    let same = |a: &str, b: &str| {
        if cfg!(windows) {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    let rest = home.and_then(|h| {
        let head = text.get(..h.len())?;
        same(head, h).then(|| &text[h.len()..])
    });
    match rest {
        Some(rest) if rest.starts_with(['/', '\\']) => format!("~/{}", &rest[1..]),
        _ => text,
    }
}

/// How a token file is protected: a warning when others can read it.
fn file_mode_warning(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).ok()?.permissions().mode() & 0o777;
        (mode & 0o077 != 0).then(|| {
            format!(
                "{} is readable by others (mode {mode:o}); chmod 600",
                path.display()
            )
        })
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

fn commands(report: &mut Report<'_>, env: &Env) {
    report.heading("Commands, as a hook of a session not started from a terminal sees them");
    let home = env.home().unwrap_or("");
    let bare = bare_path(env, cfg!(windows));
    let shell_path = env.get("PATH").unwrap_or("").to_string();

    // The hooks in the settings: the command each runs, and with which PATH.
    let mut hook_path = bare.clone();
    let mut found_any = false;
    for file in settings_files(env) {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for command in hook_commands_in(&text) {
            found_any = true;
            let Some(call) = parse_hook_command(&command, home, &bare) else {
                continue;
            };
            let search = call.path.clone().unwrap_or_else(|| bare.clone());
            if call.path.is_some() {
                hook_path = search.clone();
            }
            let label = format!("hook in {}", shown(&file, env.home()));
            match resolve_program(&call.program, &search, cfg!(windows)) {
                Some(found) => report.line(Level::Ok, &label, &found.display().to_string()),
                None => report.line(
                    Level::Fail,
                    &label,
                    &format!(
                        "`{}` is not found with PATH={search}; the hook fails silently with \"command not found\". {}",
                        call.program,
                        if cfg!(windows) {
                            "Give the full path of chappe.exe in the hook, or add its directory to your user PATH and restart Claude Code"
                        } else {
                            "Use a hook command that sets PATH or gives the full path (adapters/claude/settings.json), or link the command into a directory of that PATH"
                        }
                    ),
                ),
            }
        }
    }
    if !found_any {
        report.line(
            Level::Warn,
            "hooks of Claude Code",
            "no hook `chappe hook claude <Event>` in ~/.claude/settings.json or in a .claude/settings*.json above here: sessions of Claude Code do not register by themselves (see adapters/claude/settings.json)",
        );
    }

    for (name, needed_by_hooks) in COMMANDS {
        let in_shell = find_in_path(name, &shell_path, cfg!(windows));
        let for_hook = find_in_path(name, &hook_path, cfg!(windows));
        if name == "chappe" {
            agent::check(
                &mut *report,
                name,
                &shell_path,
                in_shell.as_deref(),
                for_hook.as_deref(),
                cfg!(windows),
            );
        }
        let label = format!("{name} (PATH of a hook)");
        match (&for_hook, &in_shell) {
            (Some(path), _) => report.line(Level::Ok, &label, &path.display().to_string()),
            (None, Some(path)) => {
                let level = if needed_by_hooks && !found_any {
                    Level::Fail
                } else {
                    Level::Warn
                };
                report.line(
                    level,
                    &label,
                    &format!(
                        "not found with PATH={hook_path}; found in your shell at {}. {}",
                        path.display(),
                        if cfg!(windows) {
                            "A session not started from a terminal does not find it unless its directory is in your user PATH (then restart Claude Code)"
                        } else {
                            "A session not started from a terminal does not find it unless it is linked into one of those directories, for example `ln -s ~/.local/bin/chappe /usr/local/bin/chappe`"
                        }
                    ),
                );
            }
            (None, None) => {
                let level = if needed_by_hooks {
                    Level::Fail
                } else {
                    Level::Warn
                };
                report.line(
                    level,
                    &label,
                    &format!(
                        "not found, neither with PATH={hook_path} nor in your shell{}",
                        if name == "chappe-host" {
                            " (only needed on a machine whose idle sessions are to be woken)"
                        } else {
                            ""
                        }
                    ),
                );
            }
        }
    }
}

/// The token file `chappe` reads, and what it says about the token (never the token).
fn agent_token(report: &mut Report<'_>, env: &Env) -> bool {
    let origin = if env.get("CHAPPE_TOKEN").is_some() {
        "CHAPPE_TOKEN".to_string()
    } else {
        env.get("CHAPPE_TOKEN_FILE")
            .map(str::to_string)
            .or_else(|| env.default_token_file())
            .unwrap_or_else(|| "(no place to look)".into())
    };
    match env.token() {
        Ok(token) => {
            let note = (!origin.starts_with("CHAPPE_TOKEN"))
                .then(|| file_mode_warning(Path::new(&origin)))
                .flatten();
            let level = if note.is_some() {
                Level::Warn
            } else {
                Level::Ok
            };
            report.line(
                level,
                "agent token",
                &format!(
                    "{origin}, {} characters{}",
                    token.chars().count(),
                    note.map_or(String::new(), |n| format!("; {n}"))
                ),
            );
            true
        }
        Err(why) => {
            report.line(Level::Fail, "agent token", &why);
            false
        }
    }
}

/// Where `chappe-host` looks for its token without `CHAPPE_HOST_TOKEN_FILE`, in order:
/// `$XDG_CONFIG_HOME`, `%APPDATA%`, then `~/.config`, each followed by `chappe/host-token`.
/// The same list and order as `host_token_candidates` in `chappe-host`: change both together.
fn host_token_candidates(env: &Env) -> Vec<String> {
    ["XDG_CONFIG_HOME", "APPDATA"]
        .into_iter()
        .filter_map(|k| env.get(k))
        .map(|d| format!("{d}/chappe/host-token"))
        .chain(env.home().map(|h| format!("{h}/.config/chappe/host-token")))
        .collect()
}

/// The token of the host daemon: only whether it is there.
fn other_tokens(report: &mut Report<'_>, env: &Env) {
    let host_file = env
        .get("CHAPPE_HOST_TOKEN_FILE")
        .map(str::to_string)
        .or_else(|| {
            let found = host_token_candidates(env);
            // The first that exists; else the first, for the message.
            found
                .iter()
                .find(|p| Path::new(p).is_file())
                .or(found.first())
                .cloned()
        });
    if env.get("CHAPPE_HOST_TOKEN").is_some() {
        report.line(Level::Ok, "host token", "CHAPPE_HOST_TOKEN");
    } else {
        match host_file {
            Some(file) if std::fs::read_to_string(&file).is_ok_and(|t| !t.trim().is_empty()) => {
                match file_mode_warning(Path::new(&file)) {
                    Some(note) => report.line(Level::Warn, "host token", &note),
                    None => report.line(Level::Ok, "host token", &file),
                }
            }
            Some(file) => report.line(
                Level::Warn,
                "host token",
                &format!("none in {file} (needed only where chappe-host runs)"),
            ),
            None => report.line(
                Level::Warn,
                "host token",
                "no place to look (no HOME, USERPROFILE or APPDATA)",
            ),
        }
    }
}

/// The project and roles of the session that would start in the current directory.
fn project(report: &mut Report<'_>, env: &Env) {
    report.heading("Where a session started here would be");
    let cwd = env.cwd.as_deref();
    match hook::placement(env, cwd) {
        Ok(place) => {
            report.line(
                Level::Ok,
                "project of this directory",
                &format!(
                    "{} (roles {}); {}",
                    place.project,
                    place.roles.join(", "),
                    place.why
                ),
            );
            let follows = if env.get("CHAPPE_PROJECT").is_some() {
                "no: CHAPPE_PROJECT is set, the session stays in it"
            } else {
                "yes: in another checkout below CHAPPE_PROJECTS_ROOT the session moves to the project the same rules give it (a CHAPPE_PROJECT_MAP entry, else the origin remote)"
            };
            report.line(Level::Ok, "project follows the session", follows);
        }
        Err(why) => report.line(
            Level::Warn,
            "project of this directory",
            &format!(
                "not registered by a hook: {why}. Register by hand: chappe register --role dev --project <project>"
            ),
        ),
    }
}

fn minutes(secs: i64) -> String {
    match secs {
        s if s < 120 => format!("{s} s ago"),
        s if s < 7200 => format!("{} min ago", s / 60),
        s => format!("{} h ago", s / 3600),
    }
}

/// What the service says: that it accepts the token, and whether the host daemon of
/// this machine has asked for work lately.
fn service(report: &mut Report<'_>, env: &Env, client: &Client) {
    report.heading("Service");
    let url = env.url().unwrap_or_default();
    let mut service = None;
    match client.get("/v1/whoami") {
        Reply::Ok(body) => match serde_json::from_str::<WhoAmI>(&body) {
            Ok(me) => {
                report.line(
                    Level::Ok,
                    "token at the service",
                    &format!("{url} accepts it as {}.{}", me.machine, me.tool),
                );
                service = me.version;
                if let Some(old) = version::stale("chappe", version::VERSION, service.as_deref()) {
                    report.line(Level::Warn, "version", &old);
                }
            }
            Err(_) => report.line(Level::Warn, "token at the service", "an unexpected answer"),
        },
        Reply::Refused { status: 401, .. } => {
            report.line(
                Level::Fail,
                "token at the service",
                &format!("{url} rejects it: ask the owner for a token for this machine and tool"),
            );
            return;
        }
        Reply::Refused { reason, .. } => {
            report.line(Level::Fail, "token at the service", &reason);
            return;
        }
        Reply::Down(why) => {
            report.line(
                Level::Fail,
                "service",
                &format!("{url} is not reachable: {why}"),
            );
            return;
        }
    }
    let status = client.get("/v1/host/status");
    let daemon = match &status {
        Reply::Ok(body) => serde_json::from_str::<HostStatus>(body)
            .ok()
            .and_then(|host| host.daemon_version),
        _ => None,
    };
    for (what, old) in version::findings(daemon.as_deref(), service.as_deref()) {
        report.line(Level::Warn, what, &old);
    }
    match status {
        Reply::Ok(body) => match serde_json::from_str::<HostStatus>(&body) {
            Ok(host) if host.up => report.line(
                Level::Ok,
                "host daemon",
                &format!(
                    "the daemon of {} asked for work {}",
                    host.machine,
                    minutes(host.last_poll_secs_ago.unwrap_or(0))
                ),
            ),
            Ok(host) => report.line(
                Level::Fail,
                "host daemon",
                &format!(
                    "the daemon of {} has not asked for work{}: idle sessions here are not woken, and a sender is told so (adapters/host/)",
                    host.machine,
                    host.last_poll_secs_ago
                        .map_or(" yet".to_string(), |s| format!(" since {}", minutes(s)))
                ),
            ),
            Err(_) => report.line(Level::Warn, "host daemon", "an unexpected answer"),
        },
        Reply::Refused { status: 404, .. } => report.line(
            Level::Warn,
            "host daemon",
            "this version of the service cannot say",
        ),
        Reply::Refused { reason, .. } | Reply::Down(reason) => {
            report.line(Level::Warn, "host daemon", &reason)
        }
    }
}

/// `chappe doctor`; the exit status is 1 when something does not work.
pub fn run(env: &Env, out: &mut dyn Write) -> i32 {
    let mut report = Report {
        out,
        fails: 0,
        warns: 0,
    };
    let _ = writeln!(report.out, "chappe doctor");
    let (seen, from) = as_a_session_would_see(env);
    let env = &seen;
    commands(&mut report, env);
    waiter::check(&mut report, env);
    config_dirs::check(&mut report, env);
    antigravity::check(&mut report, env);
    report.heading("Tokens");
    let token_ok = agent_token(&mut report, env);
    if let Some(why) = from.get("CHAPPE_TOKEN_FILE") {
        report.line(Level::Ok, "token file", why);
    }
    other_tokens(&mut report, env);
    project(&mut report, env);
    repo_config::local(&mut report, env);
    report.heading("Service address");
    match env.url() {
        Ok(url) => {
            let source = from
                .get("CHAPPE_URL")
                .map_or(String::new(), |s| format!(" ({s})"));
            report.line(Level::Ok, "service address", &format!("{url}{source}"));
            if token_ok && let Ok(token) = env.token() {
                let client = Client::new(&url, token);
                service(&mut report, env, &client);
                repo_config::served(&mut report, env, &client);
            }
        }
        Err(e) => report.line(Level::Fail, "service address", &e),
    }
    let (fails, warns) = (report.fails, report.warns);
    let _ = writeln!(
        report.out,
        "\n{}",
        match (fails, warns) {
            (0, 0) => "everything is in order".to_string(),
            (0, w) => format!("works, {w} to check"),
            (f, w) => format!("{f} not working, {w} to check"),
        }
    );
    i32::from(fails > 0)
}

#[cfg(test)]
mod tests;
