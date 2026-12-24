//! The decisions of the task board (ADR 0002), pure: the state shown for an issue and who owns
//! it, from the forge's facts, the claims and the sessions. Nothing here is stored; the page
//! computes it each time it is drawn.

use serde::Serialize;

use super::facts::{ForgeState, TaskKind};
use crate::forge::{Claim, claim_of, project_of};
use crate::registry::Session;
use crate::storage::StoredTask;

/// A claim on a session silent this long, or a claim this old with no session, is stale; a
/// closed issue is shown this long after its last event.
pub const DAY_SECS: i64 = 86_400;

/// What the board says of an issue. The order is the order of the page: what needs a look
/// first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardState {
    /// Claimed, and nobody has been heard from on it for more than a day.
    Stale,
    /// A session works on it.
    Claimed,
    /// An open pull request closes it.
    InReview,
    /// Open, and nobody took it.
    Open,
    /// Closed in the last day.
    Closed,
}

impl BoardState {
    pub fn as_str(self) -> &'static str {
        match self {
            BoardState::Stale => "stale",
            BoardState::Claimed => "claimed",
            BoardState::InReview => "in_review",
            BoardState::Open => "open",
            BoardState::Closed => "closed",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BoardState::Stale => crate::i18n::t("stale", "залежалась"),
            BoardState::Claimed => crate::i18n::t("claimed", "взята"),
            BoardState::InReview => crate::i18n::t("in review", "на проверке"),
            BoardState::Open => crate::i18n::t("open", "открыта"),
            BoardState::Closed => crate::i18n::t("closed", "закрыта"),
        }
    }
}

/// Where the name of the owner comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OwnerKind {
    /// The session whose branch or worktree the claim names.
    Session,
    /// The agent the claim names, with no session of it in the registry.
    Claim,
    /// The forge's assignees.
    Assignee,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Owner {
    pub kind: OwnerKind,
    pub name: String,
}

/// One issue on the board.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TaskRow {
    pub forge: String,
    pub repo: String,
    pub number: i64,
    pub title: String,
    pub state: BoardState,
    pub owner: Option<Owner>,
    pub assignees: Vec<String>,
    pub labels: Vec<String>,
    /// The pull requests that close it, by number.
    pub pulls: Vec<i64>,
    /// When its last event arrived.
    pub updated_at: i64,
}

/// The issues of one project, in the order of the page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProjectTasks {
    pub project: String,
    pub tasks: Vec<TaskRow>,
}

/// The claim held on an issue, with the newest signal of the session working on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hold<'a> {
    pub claim: &'a Claim,
    pub session: Option<&'a Session>,
}

/// The state of an issue at `now`, or `None` when it is not shown (closed more than a day
/// ago). `in_review`: an open pull request closes it. The forge's state comes first: a closed
/// issue is closed, whatever claims say.
pub fn board_state(
    state: ForgeState,
    updated_at: i64,
    hold: Option<Hold<'_>>,
    in_review: bool,
    now: i64,
) -> Option<BoardState> {
    if state != ForgeState::Open {
        return (now - updated_at < DAY_SECS).then_some(BoardState::Closed);
    }
    if in_review {
        return Some(BoardState::InReview);
    }
    let Some(hold) = hold else {
        return Some(BoardState::Open);
    };
    let heard = hold.session.map_or(hold.claim.at, |s| s.last_seen);
    Some(if now - heard > DAY_SECS {
        BoardState::Stale
    } else {
        BoardState::Claimed
    })
}

/// Who owns the issue: the session of the claim, else the agent the claim names, else the
/// assignees.
pub fn owner(hold: Option<Hold<'_>>, assignees: &[String]) -> Option<Owner> {
    if let Some(hold) = hold {
        if let Some(s) = hold.session {
            return Some(Owner {
                kind: OwnerKind::Session,
                name: s.handle.clone(),
            });
        }
        if let Some(agent) = hold.claim.agent.as_deref() {
            return Some(Owner {
                kind: OwnerKind::Claim,
                name: agent.to_string(),
            });
        }
    }
    (!assignees.is_empty()).then(|| Owner {
        kind: OwnerKind::Assignee,
        name: assignees.join(", "),
    })
}

/// The newest claim held on issue `number` of `repo` (a claim whose branch was merged holds
/// nothing), with the session that matches it, the most recently heard first.
pub fn hold_of<'a>(
    repo: &str,
    number: i64,
    claims: &'a [Claim],
    sessions: &'a [Session],
) -> Option<Hold<'a>> {
    let claim = claims
        .iter()
        .filter(|c| c.repo == repo && c.issue == number && !c.merged)
        .max_by_key(|c| c.at)?;
    let session = sessions
        .iter()
        .filter(|s| {
            claim_of(
                s.branch.as_deref(),
                s.worktree.as_deref(),
                std::slice::from_ref(claim),
            )
            .is_some()
        })
        .max_by_key(|s| s.last_seen);
    Some(Hold { claim, session })
}

/// The board: every issue shown at `now`, by project (by name), each project in the order of
/// [`BoardState`], then by repository and number. Pull requests are not rows of their own:
/// they are listed with the issues they close.
pub fn board(
    tasks: &[StoredTask],
    claims: &[Claim],
    sessions: &[Session],
    now: i64,
) -> Vec<ProjectTasks> {
    board_in(tasks, claims, sessions, now, &project_of)
}

/// [`board`] with the project of each repository decided by `project_of`.
pub fn board_in(
    tasks: &[StoredTask],
    claims: &[Claim],
    sessions: &[Session],
    now: i64,
    project_of: &dyn Fn(&str) -> Option<String>,
) -> Vec<ProjectTasks> {
    let mut projects: Vec<ProjectTasks> = Vec::new();
    for t in tasks.iter().filter(|t| t.fact.kind == TaskKind::Issue) {
        let f = &t.fact;
        let Some(project) = project_of(&f.repo) else {
            continue;
        };
        let closing: Vec<&StoredTask> = tasks
            .iter()
            .filter(|p| {
                let p = &p.fact;
                p.kind == TaskKind::Pull
                    && p.forge == f.forge
                    && p.repo == f.repo
                    && p.closes.contains(&f.number)
            })
            .collect();
        let in_review = closing.iter().any(|p| p.fact.state == ForgeState::Open);
        let hold = hold_of(&f.repo, f.number, claims, sessions);
        let Some(state) = board_state(f.state, t.updated_at, hold, in_review, now) else {
            continue;
        };
        let mut pulls: Vec<i64> = closing.iter().map(|p| p.fact.number).collect();
        pulls.sort_unstable();
        let row = TaskRow {
            forge: f.forge.clone(),
            repo: f.repo.clone(),
            number: f.number,
            title: f.title.clone(),
            state,
            owner: owner(hold, &f.assignees),
            assignees: f.assignees.clone(),
            labels: f.labels.clone(),
            pulls,
            updated_at: t.updated_at,
        };
        match projects.iter_mut().find(|p| p.project == project) {
            Some(p) => p.tasks.push(row),
            None => projects.push(ProjectTasks {
                project,
                tasks: vec![row],
            }),
        }
    }
    projects.sort_by(|a, b| a.project.cmp(&b.project));
    for p in &mut projects {
        p.tasks.sort_by(|a, b| {
            (a.state, &a.repo, a.number, &a.forge).cmp(&(b.state, &b.repo, b.number, &b.forge))
        });
    }
    projects
}

#[cfg(test)]
mod tests;
