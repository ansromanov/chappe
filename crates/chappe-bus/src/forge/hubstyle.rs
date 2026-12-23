//! The payloads of Gitea and GitHub share one shape (Gitea took it from GitHub),
//! so one reader serves both; the adapters differ in their headers.

use serde_json::Value;

use super::{
    Comment, CommentAction, ForgeEvent, Merged, PullState, Pushed, Release, Run, RunOutcome,
};
use crate::tasks::facts::{
    ForgeState, MAX_TITLE_CHARS, TaskChange, TaskFact, TaskKind, closes, names, short,
};

fn text<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = v;
    for key in path {
        cur = cur.get(key)?;
    }
    cur.as_str()
}

pub(super) fn parse(event: &str, payload: &Value) -> Option<ForgeEvent> {
    let repo = text(payload, &["repository", "full_name"])?.to_string();
    match event {
        "issue_comment" => comment(payload, repo),
        "pull_request" => pull_request(payload, repo),
        "release" => release(payload, repo),
        "workflow_run" => run(payload, repo),
        _ => None,
    }
}

fn comment(payload: &Value, repo: String) -> Option<ForgeEvent> {
    let action = match payload["action"].as_str()? {
        "created" => CommentAction::Created,
        "edited" => CommentAction::Edited,
        "deleted" => CommentAction::Deleted,
        _ => return None,
    };
    Some(ForgeEvent::Comment(Comment {
        repo,
        issue: payload["issue"]["number"].as_i64().unwrap_or(0),
        title: payload["issue"]["title"].as_str().unwrap_or("").to_string(),
        comment_id: payload["comment"]["id"].as_i64()?,
        action,
        body: payload["comment"]["body"]
            .as_str()
            .unwrap_or("")
            .to_string(),
    }))
}

/// A pull request that was merged, closed without a merge, or got a new head commit.
fn pull_request(payload: &Value, repo: String) -> Option<ForgeEvent> {
    let pull = &payload["pull_request"];
    let number = pull["number"].as_i64();
    let branch = text(payload, &["pull_request", "head", "ref"]).map(str::to_string);
    let closed = Merged {
        repo: repo.clone(),
        number,
        branch: branch.clone(),
        head: text(payload, &["pull_request", "head", "sha"]).map(str::to_string),
        base: text(payload, &["pull_request", "base", "ref"]).map(str::to_string),
        default_branch: text(payload, &["repository", "default_branch"]).map(str::to_string),
    };
    match payload["action"].as_str()? {
        "closed" if pull["merged"].as_bool() == Some(true) => Some(ForgeEvent::Merged(closed)),
        "closed" => Some(ForgeEvent::Closed(closed)),
        // GitHub says `synchronize`, Gitea `synchronized`.
        "synchronize" | "synchronized" => Some(ForgeEvent::Pushed(Pushed {
            repo,
            number: number?,
            branch,
            head: text(payload, &["pull_request", "head", "sha"])?.to_string(),
            author: text(payload, &["sender", "login"])
                .unwrap_or("?")
                .to_string(),
        })),
        // Any other event of the pull request carries its state.
        _ => {
            let open = match pull["state"].as_str()? {
                "open" => true,
                "closed" => false,
                _ => return None,
            };
            Some(ForgeEvent::Pull(PullState {
                repo,
                number,
                branch: branch?,
                open,
                // `null` while the forge has not computed it.
                conflicting: pull["mergeable"].as_bool() == Some(false),
            }))
        }
    }
}

fn release(payload: &Value, repo: String) -> Option<ForgeEvent> {
    let release = &payload["release"];
    if payload["action"].as_str() != Some("published") || release["draft"].as_bool() == Some(true) {
        return None;
    }
    Some(ForgeEvent::Release(Release {
        repo,
        tag: release["tag_name"].as_str().unwrap_or("?").to_string(),
        url: release["html_url"].as_str().unwrap_or("").to_string(),
    }))
}

fn run(payload: &Value, repo: String) -> Option<ForgeEvent> {
    let run = &payload["workflow_run"];
    let outcome = if run["status"].as_str() != Some("completed") {
        RunOutcome::Other
    } else {
        match run["conclusion"].as_str() {
            Some("success") => RunOutcome::Passed,
            Some("failure") | Some("timed_out") => RunOutcome::Failed,
            _ => RunOutcome::Other,
        }
    };
    Some(ForgeEvent::Run(Run {
        repo,
        branch: run["head_branch"].as_str()?.to_string(),
        default_branch: text(payload, &["repository", "default_branch"])
            .unwrap_or("main")
            .to_string(),
        outcome,
        workflow: run["path"]
            .as_str()
            .or_else(|| run["name"].as_str())
            .unwrap_or("workflow")
            .to_string(),
        title: run["display_title"].as_str().map(str::to_string),
        url: run["html_url"].as_str().unwrap_or("").to_string(),
    }))
}

/// The facts of a task an `issues` or `pull_request` event carries (ADR 0002). Every action
/// carries the whole issue or pull request, so each is read the same way, except that a
/// deleted or transferred one is gone. Gitea names its assignment, label and milestone events
/// apart (`issue_assign`, `pull_request_label`, ...); they carry the same object.
pub(super) fn task(forge: &str, event: &str, payload: &Value) -> Option<TaskChange> {
    let repo = text(payload, &["repository", "full_name"])?.to_string();
    let (kind, item) = match event {
        "issues" | "issue_assign" | "issue_label" | "issue_milestone" => {
            (TaskKind::Issue, &payload["issue"])
        }
        "pull_request"
        | "pull_request_assign"
        | "pull_request_label"
        | "pull_request_milestone" => (TaskKind::Pull, &payload["pull_request"]),
        _ => return None,
    };
    // Gitea's issue of a pull request: its `pull_request` events carry it.
    if kind == TaskKind::Issue && item["pull_request"].is_object() {
        return None;
    }
    let number = item["number"].as_i64().filter(|n| *n > 0)?;
    if matches!(payload["action"].as_str(), Some("deleted" | "transferred")) {
        return Some(TaskChange::Gone {
            forge: forge.to_string(),
            repo,
            number,
            kind,
        });
    }
    let state = match item["state"].as_str()? {
        "open" => ForgeState::Open,
        "closed" if kind == TaskKind::Pull && item["merged"].as_bool() == Some(true) => {
            ForgeState::Merged
        }
        "closed" => ForgeState::Closed,
        _ => return None,
    };
    let title = item["title"].as_str().unwrap_or("");
    let list = |key: &str, field: &str| -> Vec<String> {
        let items = item[key].as_array().map(Vec::as_slice).unwrap_or_default();
        names(items.iter().filter_map(|v| v[field].as_str()))
    };
    let closes = match kind {
        TaskKind::Pull => closes(&format!("{title}\n{}", item["body"].as_str().unwrap_or(""))),
        TaskKind::Issue => vec![],
    };
    Some(TaskChange::Seen(TaskFact {
        forge: forge.to_string(),
        repo,
        number,
        kind,
        title: short(title, MAX_TITLE_CHARS),
        state,
        assignees: list("assignees", "login"),
        labels: list("labels", "name"),
        closes,
    }))
}

#[cfg(test)]
mod tests;
