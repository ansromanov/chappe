//! The activity record a hook sends with a checkpoint: the tool the agent used last, its command
//! (cut, without the values of the environment or of secret flags) and the files it edited. Pure
//! functions of the hook's payload; the output of a command is never read.

use serde::Serialize;
use serde_json::Value;

/// A command is cut to this many characters (the service cuts to the same).
pub(crate) const MAX_COMMAND: usize = 80;

/// What `POST /v1/inbox` takes as `activity`.
#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct ActivityBody {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) command: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) files: Vec<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) turn_start: bool,
    /// The repository of the paths, `host/owner/name` without credentials.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) repo: Option<String>,
    /// The top directory of the worktree the paths are relative to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) root: Option<String>,
}

/// What the event says the session did. `UserPromptSubmit` starts a turn; `PostToolBatch` names
/// the tools of the batch (`tool_calls`, or one call at the top). Anything else, or a payload of
/// another shape, says nothing.
pub(crate) fn activity_of(event: &str, payload: &Value) -> Option<ActivityBody> {
    match event {
        "UserPromptSubmit" => Some(ActivityBody {
            turn_start: true,
            ..ActivityBody::default()
        }),
        "PostToolBatch" => {
            let mut out = ActivityBody::default();
            for (name, input) in tool_calls(payload)? {
                out.command = (name == "Bash")
                    .then(|| input["command"].as_str().map(redact_command))
                    .flatten();
                out.tool = Some(name.to_string());
                if matches!(name, "Edit" | "Write" | "MultiEdit" | "NotebookEdit")
                    && let Some(path) = file_of(input)
                {
                    out.files.push(path.to_string());
                }
            }
            out.tool.is_some().then_some(out)
        }
        _ => None,
    }
}

/// The tool calls of a payload, in order, as name and input: the `tool_calls` of a batch, or one
/// call at the top. None for a payload of another shape.
pub(crate) fn tool_calls(payload: &Value) -> Option<Vec<(&str, &Value)>> {
    let calls: Vec<&Value> = match payload["tool_calls"].as_array() {
        Some(calls) => calls.iter().collect(),
        None if payload["tool_name"].is_string() => vec![payload],
        None => return None,
    };
    Some(
        calls
            .into_iter()
            .filter_map(|c| Some((c["tool_name"].as_str()?, &c["tool_input"])))
            .collect(),
    )
}

/// The file a tool's input names (`file_path`, or a notebook's `notebook_path`).
pub(crate) fn file_of(input: &Value) -> Option<&str> {
    input["file_path"]
        .as_str()
        .or(input["notebook_path"].as_str())
}

/// `path` below `root` is shown relative to it.
fn relative(path: &str, root: Option<&str>) -> String {
    root.map(|c| c.trim_end_matches('/'))
        .and_then(|c| path.strip_prefix(c))
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(path)
        .to_string()
}

/// Puts the paths of a record relative to the top of their worktree and says which repository
/// that is. Does nothing without edited paths.
pub(crate) fn locate(body: &mut ActivityBody, root: &str, remote: Option<&str>) {
    if body.files.is_empty() {
        return;
    }
    for file in &mut body.files {
        *file = relative(&slashes(&resolved(file)), Some(&slashes(root)));
    }
    body.root = Some(slashes(root));
    body.repo = remote.and_then(normalize_remote);
}

/// The path with the symbolic links of its directory resolved, as `git rev-parse
/// --show-toplevel` shows the worktree (on macOS `/var` is `/private/var`). A path whose directory
/// does not exist stays as it is.
fn resolved(path: &str) -> String {
    let p = std::path::Path::new(path);
    match (
        p.parent().and_then(|d| d.canonicalize().ok()),
        p.file_name(),
    ) {
        (Some(dir), Some(name)) => dir.join(name).display().to_string(),
        _ => path.to_string(),
    }
}

/// Forward slashes, and no `\\?\` prefix of a canonical Windows path, as git shows paths.
fn slashes(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.strip_prefix("//?/")
        .map_or(path.clone(), str::to_string)
}

/// `git@github.com:Owner/name.git`, `https://user:tok@github.com/owner/name` and
/// `ssh://git@host:22/owner/name.git` all become `host/owner/name` (lowercase, no credentials,
/// no `.git`).
pub(crate) fn normalize_remote(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = match url.split_once("://") {
        Some((_, rest)) => rest.to_string(),
        None => url.replacen(':', "/", 1),
    };
    let rest = rest.rsplit_once('@').map_or(rest.as_str(), |(_, r)| r);
    let (host, path) = rest.split_once('/')?;
    let host = host.split(':').next()?.to_ascii_lowercase();
    let path = path.trim_matches('/').trim_end_matches(".git");
    (!host.is_empty() && !path.is_empty()).then(|| format!("{host}/{path}").to_ascii_lowercase())
}

/// Words of a command, quotes kept together.
fn words(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quote: Option<char> = None;
    for c in command.chars() {
        match quote {
            Some(q) => {
                word.push(c);
                if c == q {
                    quote = None;
                }
            }
            None if c.is_whitespace() => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
            }
            None => {
                if c == '\'' || c == '"' {
                    quote = Some(c);
                }
                word.push(c);
            }
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

fn secret_flag(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    w.starts_with('-')
        && ["token", "secret", "password", "passwd", "api-key", "apikey"]
            .iter()
            .any(|k| w.contains(k))
}

/// A header whose value is a credential.
fn secret_header(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    [
        "authorization:",
        "api-key:",
        "apikey:",
        "token:",
        "cookie:",
        "secret:",
        "password:",
    ]
    .iter()
    .any(|h| w.contains(h))
        || w.contains("-key:")
        || w.contains("-token:")
}

/// `scheme://user:pass@host` becomes `scheme://…@host`.
fn hide_userinfo(word: &str) -> String {
    if let Some(start) = word.find("://") {
        let rest = &word[start + 3..];
        let host_end = rest.find('/').unwrap_or(rest.len());
        if let Some(at) = rest[..host_end].rfind('@') {
            return format!("{}://…{}", &word[..start], &rest[at..]);
        }
    }
    word.to_string()
}

/// The command on one line with the values of environment assignments, of flags that carry a
/// secret and after `Bearer` replaced by `…`, cut to [`MAX_COMMAND`] characters.
pub(crate) fn redact_command(command: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut hide_next = false;
    let all = words(command);
    let fetcher = all
        .first()
        .is_some_and(|w| matches!(w.as_str(), "curl" | "wget" | "http" | "https" | "xh"));
    for word in all {
        if hide_next {
            hide_next = false;
            out.push("…".into());
            continue;
        }
        if let Some(colon) = word.find(':').filter(|_| secret_header(&word)) {
            let quote = word.chars().next().filter(|c| matches!(c, '\'' | '"'));
            out.push(format!(
                "{} …{}",
                &word[..=colon],
                quote.map(String::from).unwrap_or_default()
            ));
            continue;
        }
        if let Some(at) = word.to_ascii_lowercase().find("bearer ") {
            let keep = &word[..at + "bearer ".len()];
            let quote = word.chars().next().filter(|c| matches!(c, '\'' | '"'));
            out.push(format!(
                "{keep}…{}",
                quote.map(String::from).unwrap_or_default()
            ));
            continue;
        }
        if let Some((name, _)) = word.split_once('=') {
            let assignment = !name.is_empty()
                && !name.starts_with('-')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if assignment || secret_flag(name) {
                out.push(format!("{name}=…"));
                continue;
            }
        }
        hide_next = secret_flag(&word)
            || word.eq_ignore_ascii_case("bearer")
            || (fetcher && matches!(word.as_str(), "-u" | "--user"));
        out.push(hide_userinfo(&word));
    }
    let line = out.join(" ");
    if line.chars().count() <= MAX_COMMAND {
        return line;
    }
    let mut cut: String = line.chars().take(MAX_COMMAND - 1).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests;
