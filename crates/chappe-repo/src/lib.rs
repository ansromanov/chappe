//! `.chappe.yaml`: how a repository uses chappe. The service reads it from the default
//! branch; the client reads the one of the working copy for the project name only.

use serde::de::Error as _;
use serde::{Deserialize, Deserializer};

/// The names the file may have; having both is an error.
pub const NAMES: [&str; 2] = [".chappe.yaml", "chappe.yaml"];
/// A file over this size is refused.
pub const MAX_BYTES: usize = 16 * 1024;

/// A kind of forge event a repository can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    PullRequest,
    WorkflowRun,
    Issues,
    IssueComment,
    Release,
}

impl Event {
    pub const ALL: [Event; 5] = [
        Event::PullRequest,
        Event::WorkflowRun,
        Event::Issues,
        Event::IssueComment,
        Event::Release,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Event::PullRequest => "pull_request",
            Event::WorkflowRun => "workflow_run",
            Event::Issues => "issues",
            Event::IssueComment => "issue_comment",
            Event::Release => "release",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    #[serde(default, deserialize_with = "per_hour")]
    pub messages_per_hour: Option<i64>,
}

/// Who is told of what happens to a pull request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Audience {
    #[default]
    Author,
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Notify {
    pub merged: Option<Audience>,
    pub red: Option<Audience>,
    pub conflict: Option<Audience>,
}

impl Notify {
    pub fn merged(&self) -> bool {
        self.merged != Some(Audience::None)
    }
    pub fn red(&self) -> bool {
        self.red != Some(Audience::None)
    }
    pub fn conflict(&self) -> bool {
        self.conflict != Some(Audience::None)
    }
}

/// What a file says; what it does not say is `None` or empty, for the defaults to fill.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RepoFile {
    version: Version,
    #[serde(deserialize_with = "project")]
    pub project: Option<String>,
    pub events: Option<Vec<Event>>,
    #[serde(deserialize_with = "resources")]
    pub resources: Vec<String>,
    pub limits: Limits,
    pub notify: Notify,
}

impl RepoFile {
    /// Whether events of this kind are taken; without `events`, all are.
    pub fn wants(&self, event: Event) -> bool {
        self.events.as_ref().is_none_or(|e| e.contains(&event))
    }
}

/// `version`: only 1 is known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Version;

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Version, D::Error> {
        match u64::deserialize(d)? {
            1 => Ok(Version),
            v => Err(D::Error::custom(format!(
                "version: {v} is not known, only 1"
            ))),
        }
    }
}

// The checks run while the value is read, so that the error carries its line.

fn project<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let name = String::deserialize(d)?;
    let ok = (1..=32).contains(&name.len())
        && name != "all"
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    match ok {
        true => Ok(Some(name)),
        false => Err(D::Error::custom(format!(
            "project: {name:?}: lowercase letters, digits and '-', up to 32 characters, not \"all\""
        ))),
    }
}

fn resources<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let names = Vec::<String>::deserialize(d)?;
    let ok = |n: &str| {
        (1..=40).contains(&n.len())
            && n.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    match names.iter().find(|n| !ok(n)) {
        Some(n) => Err(D::Error::custom(format!(
            "resources: {n:?}: letters, digits, '.', '_' and '-', up to 40 characters"
        ))),
        None => Ok(names),
    }
}

fn per_hour<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    let n = i64::deserialize(d)?;
    match (1..=10_000).contains(&n) {
        true => Ok(Some(n)),
        false => Err(D::Error::custom(format!(
            "messages_per_hour: {n} is not a value from 1 to 10000"
        ))),
    }
}

/// Why a file is refused, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileError {
    pub line: usize,
    pub reason: String,
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "line {}: {}", self.line, self.reason)
    }
}

/// Reads a file. An empty one, or one of comments, is the defaults.
pub fn parse(text: &str) -> Result<RepoFile, FileError> {
    if text.len() > MAX_BYTES {
        return Err(FileError {
            line: 1,
            reason: format!("the file is over {MAX_BYTES} bytes"),
        });
    }
    match serde_yaml_ng::from_str::<Option<RepoFile>>(text) {
        Ok(file) => Ok(file.unwrap_or_default()),
        Err(e) => {
            let line = e.location().map_or(1, |l| l.line());
            // The message ends with " at line N column M"; the line is kept apart.
            let text = e.to_string();
            let reason = text.split(" at line ").next().unwrap_or_default();
            Err(FileError {
                line,
                reason: reason.chars().take(200).collect(),
            })
        }
    }
}

/// The file that counts of the two names, with its name.
pub fn pick(
    dotted: Option<String>,
    plain: Option<String>,
) -> Result<Option<(&'static str, String)>, String> {
    match (dotted, plain) {
        (Some(_), Some(_)) => Err(format!(
            "both {} and {} are there; keep one",
            NAMES[0], NAMES[1]
        )),
        (Some(text), None) => Ok(Some((NAMES[0], text))),
        (None, Some(text)) => Ok(Some((NAMES[1], text))),
        (None, None) => Ok(None),
    }
}

#[cfg(test)]
mod tests;
