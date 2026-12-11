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
            let calls: Vec<&Value> = match payload["tool_calls"].as_array() {
                Some(calls) => calls.iter().collect(),
                None if payload["tool_name"].is_string() => vec![payload],
                None => return None,
            };
            let cwd = payload["cwd"].as_str();
            let mut out = ActivityBody::default();
            for call in calls {
                let Some(name) = call["tool_name"].as_str() else {
                    continue;
                };
                let input = &call["tool_input"];
                out.command = (name == "Bash")
                    .then(|| input["command"].as_str().map(redact_command))
                    .flatten();
                out.tool = Some(name.to_string());
                if matches!(name, "Edit" | "Write" | "MultiEdit" | "NotebookEdit") {
                    let path = input["file_path"]
                        .as_str()
                        .or(input["notebook_path"].as_str());
                    if let Some(path) = path {
                        out.files.push(relative(path, cwd));
                    }
                }
            }
            out.tool.is_some().then_some(out)
        }
        _ => None,
    }
}

/// `path` below `cwd` is shown relative to it.
fn relative(path: &str, cwd: Option<&str>) -> String {
    cwd.map(|c| c.trim_end_matches('/'))
        .and_then(|c| path.strip_prefix(c))
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(path)
        .to_string()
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
