//! What the host daemon of a machine reports about its own setup, sent with its once-a-minute
//! `running` report in `POST /v1/host/claim` (ADR 0005). The service keeps only a bounded,
//! scrubbed copy: a closed list of check names, short texts, no token and no path.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The checks a daemon may report, one per fact it can establish cheaply on its own machine.
/// A check of another name is dropped, so a newer daemon does not fail on an older service.
pub const CHECK_NAMES: &[&str] = &[
    "host_token_file",
    "hooks_on_path",
    "wait_hook",
    "token_files",
];
/// At most this many checks and tools are kept of one report.
pub const MAX_CHECKS: usize = 16;
pub const MAX_TOOLS: usize = 16;
/// The longest detail of a check that is kept, in bytes.
pub const MAX_DETAIL_BYTES: usize = 200;
/// The longest version or system name that is kept, in bytes.
const MAX_SHORT_BYTES: usize = 64;

/// The report as the daemon sends it and as the service stores it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HostReport {
    /// The version of `chappe-host`.
    #[serde(default)]
    pub version: String,
    /// The operating system: `linux`, `macos`, `windows`.
    #[serde(default)]
    pub os: String,
    /// The tools the daemon has an adapter for.
    #[serde(default)]
    pub served_tools: Vec<String>,
    /// Per tool, what the daemon found out about it.
    #[serde(default)]
    pub tools: BTreeMap<String, ToolReport>,
    #[serde(default)]
    pub checks: Vec<Check>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ToolReport {
    /// Whether the daemon finds the tool's command; `None` when it cannot tell.
    #[serde(default)]
    pub binary_found: Option<bool>,
}

/// One fact of the setup: `ok` is `None` when it does not apply or cannot be told.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub name: String,
    #[serde(default)]
    pub ok: Option<bool>,
    #[serde(default)]
    pub detail: String,
}

/// Whether `tool` is a name a token may carry, and not the daemon's own.
fn valid_tool(tool: &str) -> bool {
    tool != "host" && crate::auth::parse_name(&format!("m.{tool}")).is_some()
}

/// At most `max` bytes of `text`, cut at a character.
fn cut(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// A word that looks like a file path: it starts with `/`, `~` or a drive letter.
fn looks_like_path(word: &str) -> bool {
    let b = word.as_bytes();
    word.starts_with('/')
        || word.starts_with('~')
        || word.starts_with('\\')
        || (b.len() > 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/'))
}

/// A text of a report as the service keeps it: no control characters, no path, nothing that
/// looks like a token or a key, and at most `max` bytes.
pub fn scrub(text: &str, max: usize) -> String {
    if crate::message::looks_like_secret(text) {
        return "(withheld: it looked like a secret)".into();
    }
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let words: Vec<&str> = flat
        .split(' ')
        .map(|w| if looks_like_path(w) { "<path>" } else { w })
        .collect();
    cut(words.join(" ").trim(), max)
}

impl HostReport {
    /// What the service keeps of a report: valid tool names, known checks (the first of a
    /// name), scrubbed texts, and at most [`MAX_TOOLS`] and [`MAX_CHECKS`] of each.
    pub fn bounded(self) -> HostReport {
        let mut served: Vec<String> = Vec::new();
        for tool in self.served_tools {
            if valid_tool(&tool) && !served.contains(&tool) && served.len() < MAX_TOOLS {
                served.push(tool);
            }
        }
        let tools = self
            .tools
            .into_iter()
            .filter(|(t, _)| valid_tool(t))
            .take(MAX_TOOLS)
            .collect();
        let mut checks: Vec<Check> = Vec::new();
        for c in self.checks {
            let known = CHECK_NAMES.contains(&c.name.as_str());
            if known && !checks.iter().any(|k| k.name == c.name) && checks.len() < MAX_CHECKS {
                checks.push(Check {
                    detail: scrub(&c.detail, MAX_DETAIL_BYTES),
                    ..c
                });
            }
        }
        HostReport {
            version: scrub(&self.version, MAX_SHORT_BYTES),
            os: scrub(&self.os, MAX_SHORT_BYTES),
            served_tools: served,
            tools,
            checks,
        }
    }
}

#[cfg(test)]
mod tests;
