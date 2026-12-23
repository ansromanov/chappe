//! The facts of a task as a forge's webhook carries them (ADR 0002): an issue or a pull
//! request, its title, state, assignees and labels, and for a pull request the issues it
//! closes. Bounded and flattened here, so nothing longer or stranger than a short line is
//! stored or shown.

use serde::Serialize;

/// Issues one pull request may close; more are not read.
pub const MAX_CLOSES: usize = 20;
/// Assignees or labels kept per task.
pub const MAX_NAMES: usize = 10;
/// Characters of a title.
pub const MAX_TITLE_CHARS: usize = 200;
/// Characters of an assignee or a label.
pub const MAX_NAME_CHARS: usize = 64;

/// What a forge calls the task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskKind {
    Issue,
    Pull,
}

impl TaskKind {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskKind::Issue => "issue",
            TaskKind::Pull => "pull",
        }
    }

    pub fn parse(s: &str) -> Option<TaskKind> {
        match s {
            "issue" => Some(TaskKind::Issue),
            "pull" => Some(TaskKind::Pull),
            _ => None,
        }
    }
}

/// The state the forge gives the task: chappe has none of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ForgeState {
    Open,
    Closed,
    /// A merged pull request.
    Merged,
}

impl ForgeState {
    pub fn as_str(self) -> &'static str {
        match self {
            ForgeState::Open => "open",
            ForgeState::Closed => "closed",
            ForgeState::Merged => "merged",
        }
    }

    pub fn parse(s: &str) -> Option<ForgeState> {
        match s {
            "open" => Some(ForgeState::Open),
            "closed" => Some(ForgeState::Closed),
            "merged" => Some(ForgeState::Merged),
            _ => None,
        }
    }
}

/// An issue or a pull request as the last signed event of it said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskFact {
    /// The forge that sent it: `github` or `gitea`.
    pub forge: String,
    /// `owner/name`.
    pub repo: String,
    pub number: i64,
    pub kind: TaskKind,
    pub title: String,
    pub state: ForgeState,
    pub assignees: Vec<String>,
    pub labels: Vec<String>,
    /// For a pull request: the issues of the same repository it closes, as its title and
    /// description say (`Closes #N`). Empty for an issue.
    pub closes: Vec<i64>,
}

/// What an `issues` or `pull_request` event tells about a task.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TaskChange {
    /// The task is as the fact says.
    Seen(TaskFact),
    /// The task is gone from the repository (deleted or transferred).
    Gone {
        forge: String,
        repo: String,
        number: i64,
        kind: TaskKind,
    },
}

impl TaskChange {
    /// The kind of event a repository's file asks for.
    pub fn event(&self) -> chappe_repo::Event {
        let kind = match self {
            TaskChange::Seen(f) => f.kind,
            TaskChange::Gone { kind, .. } => *kind,
        };
        match kind {
            TaskKind::Issue => chappe_repo::Event::Issues,
            TaskKind::Pull => chappe_repo::Event::PullRequest,
        }
    }

    pub fn repo(&self) -> &str {
        match self {
            TaskChange::Seen(f) => &f.repo,
            TaskChange::Gone { repo, .. } => repo,
        }
    }
}

/// The keywords that close an issue from a pull request, on GitHub and on Gitea.
const KEYWORDS: &[&str] = &[
    "close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved",
];

/// The issues of the same repository that `text` (a pull request's title or description)
/// closes: a keyword, an optional `:`, spaces, then `#N`. Each keyword closes one issue, as on
/// GitHub; a reference to another repository closes nothing here. In order, without repeats,
/// at most [`MAX_CLOSES`].
pub fn closes(text: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    for pair in words.windows(2) {
        // `Closes`, `Closes:`, `(fixes` and `- fixes` all count.
        let word = pair[0].trim_start_matches(|c: char| !c.is_alphanumeric());
        let keyword = word.strip_suffix(':').unwrap_or(word);
        // A keyword is a whole word: `encloses` and `prefixes` are not.
        if !KEYWORDS.contains(&keyword) {
            continue;
        }
        let Some(rest) = pair[1].strip_prefix('#') else {
            continue;
        };
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        let tail = &rest[digits.len()..];
        // `#12`, `#12,` or `#12.`; never `#12abc`.
        if tail.chars().any(|c| c.is_alphanumeric()) {
            continue;
        }
        match digits.parse::<i64>() {
            Ok(n) if n > 0 && !out.contains(&n) => out.push(n),
            _ => {}
        }
        if out.len() == MAX_CLOSES {
            break;
        }
    }
    out
}

/// One line: no control characters, spaces collapsed, at most `max` characters.
pub fn short(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max {
        let cut: String = flat.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    } else {
        flat
    }
}

/// Assignees or labels: short lines, empty ones dropped, at most [`MAX_NAMES`].
pub fn names<'a>(items: impl Iterator<Item = &'a str>) -> Vec<String> {
    items
        .map(|n| short(n, MAX_NAME_CHARS))
        .filter(|n| !n.is_empty())
        .take(MAX_NAMES)
        .collect()
}

#[cfg(test)]
mod tests;
