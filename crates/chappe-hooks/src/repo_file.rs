//! The `.chappe.yaml` of the working copy (#313). The client takes one thing from it, the name
//! of the project: the rules are the service's, read from the default branch. `chappe config
//! check` tests a file, `chappe config show` asks the service what is in force.

use std::io::{Read as _, Write};
use std::path::{Path, PathBuf};

use chappe_repo::{MAX_BYTES, NAMES, parse, pick};
use serde::Deserialize;

use crate::Env;
use crate::client::{Client, Reply};

const USAGE: &str =
    "usage: chappe config check [FILE]\n       chappe config show [--repo OWNER/NAME]";

/// A file as text; `None` when it is not there. Read past the limit only far enough for the
/// parser to refuse it.
fn read(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The file of the checkout at `top`: its name and text.
fn in_checkout(top: &Path) -> Result<Option<(&'static str, String)>, String> {
    pick(read(&top.join(NAMES[0])), read(&top.join(NAMES[1])))
}

/// The project the working copy at `top` names; `None` without a file or with a wrong one.
pub(crate) fn project_in(top: &Path) -> Option<String> {
    let (_, text) = in_checkout(top).ok()??;
    parse(&text).ok()?.project
}

/// The top of the checkout the command is in, else its directory.
fn here(env: &Env) -> Option<PathBuf> {
    let cwd = env.cwd.as_deref()?;
    let top = crate::hook::git_place(cwd).map(|p| p.worktree);
    Some(PathBuf::from(top.as_deref().unwrap_or(cwd)))
}

/// What is wrong with the file of the checkout, as `file:line: reason`.
pub(crate) fn problem(env: &Env) -> Option<String> {
    match in_checkout(&here(env)?) {
        Err(e) => Some(e),
        Ok(file) => {
            let (name, text) = file?;
            parse(&text)
                .err()
                .map(|e| format!("{name}:{}: {}", e.line, e.reason))
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct View {
    pub(crate) repo: String,
    pub(crate) joined: bool,
    rows: Vec<Row>,
    pub(crate) errors: Vec<ViewError>,
}

#[derive(Deserialize)]
struct Row {
    name: String,
    value: String,
    source: String,
}

#[derive(Deserialize)]
pub(crate) struct ViewError {
    forge: String,
    file: String,
    error: String,
}

impl ViewError {
    /// `file:line: reason (forge)`.
    pub(crate) fn line(&self) -> String {
        let text = match self.error.strip_prefix("line ") {
            Some(rest) => format!("{}:{rest}", self.file),
            None => format!("{}: {}", self.file, self.error),
        };
        format!("{text} ({}; the last good version is in force)", self.forge)
    }
}

pub(crate) fn show(view: &View) -> String {
    let mut out = format!(
        "{}: {}\n",
        view.repo,
        if view.joined {
            "events are taken"
        } else {
            "not joined: no file on the default branch"
        }
    );
    for row in &view.rows {
        out.push_str(&format!(
            "{:<26} {}  ({})\n",
            row.name, row.value, row.source
        ));
    }
    for error in &view.errors {
        out.push_str(&format!("error: {}\n", error.line()));
    }
    out
}

/// `OWNER/NAME` of the `origin` remote of the checkout.
pub(crate) fn origin(env: &Env) -> Option<String> {
    let url = crate::hook::git_remote(env.cwd.as_deref()?)?;
    crate::project::full_name_from_remote(&url)
}

/// What the service has in force for `repo`.
pub(crate) fn view_of(client: &Client, repo: &str) -> Result<View, String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-/".contains(c);
    if !repo.chars().all(plain) {
        return Err("repo: OWNER/NAME".into());
    }
    match client.get(&format!("/v1/repository?repo={repo}")) {
        Reply::Ok(body) => serde_json::from_str(&body)
            .map_err(|_| "the service sent an unexpected answer".to_string()),
        Reply::Refused { status, reason } => Err(format!("{status}: {reason}")),
        Reply::Down(why) => Err(why),
    }
}

fn check(file: Option<&str>, env: &Env) -> Result<String, String> {
    let (name, text) = match file {
        Some(file) => {
            let path = Path::new(env.cwd.as_deref().unwrap_or(".")).join(file);
            let text = read(&path).ok_or_else(|| format!("{file}: cannot read it"))?;
            (file.to_string(), text)
        }
        None => {
            let top = here(env).ok_or("the working directory is unknown")?;
            let (name, text) = in_checkout(&top)?
                .ok_or_else(|| format!("no {} or {} here", NAMES[0], NAMES[1]))?;
            (name.to_string(), text)
        }
    };
    match parse(&text) {
        Ok(_) => Ok(format!("{name}: ok")),
        Err(e) => Err(format!("{name}:{}: {}", e.line, e.reason)),
    }
}

fn show_command(repo: Option<&str>, env: &Env) -> Result<String, String> {
    let repo = match repo {
        Some(repo) => repo.to_string(),
        None => origin(env).ok_or("no origin remote here; name it with --repo OWNER/NAME")?,
    };
    let client = Client::new(&env.url()?, env.token()?);
    view_of(&client, &repo).map(|v| show(&v))
}

/// `chappe config ...`; `None` for any other command.
pub(crate) fn dispatch(
    args: &[String],
    env: &Env,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Option<i32> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let ["config", rest @ ..] = args.as_slice() else {
        return None;
    };
    let done = match rest {
        ["check"] => check(None, env),
        ["check", file] => check(Some(file), env),
        ["show"] => show_command(None, env),
        ["show", "--repo", repo] => show_command(Some(repo), env),
        _ => {
            let _ = writeln!(err, "{USAGE}");
            return Some(2);
        }
    };
    Some(match done {
        Ok(text) => {
            let _ = writeln!(out, "{}", text.trim_end());
            0
        }
        Err(e) => {
            let _ = writeln!(err, "chappe: {e}");
            1
        }
    })
}

#[cfg(test)]
mod tests;
