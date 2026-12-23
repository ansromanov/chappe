//! Events from the forge (Gitea, GitHub, GitLab): leases on shared resources, a
//! red `main`, releases and the digest of the day.
//!
//! The forge stays the record; the service reads it and shows it. A webhook says
//! that something happened; the service stores what the page needs (the leases
//! in force, the merged pull requests, the state of `main`) and writes a few
//! lines to the `events` topic of the project. Agents never receive these
//! lines. Merged pull requests and claimed issues are not written one by one:
//! they are counted, and one digest per project per day sums them up.
//!
//! A lease is a comment in the issue of a resource that begins with
//! `<!-- resource-lease: using|exclusive|released -->`, followed by `key: value`
//! lines (`agent`, `action`, `result`, `starts`, `until`), as the `AGENTS.md`
//! of the project says. A lease past its `until` is not in force.

use std::collections::HashMap;

use axum::http::HeaderMap;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::message::{FORGE, Kind, day_of, format_date};
use crate::messaging::{PullEvent, introduce_in, pull_follow_up_in, pushed_by};
use crate::policy::Policy;
use crate::storage::{DueDigest, ForgeActivity, ForgeHorizon, NewLease, NewRecord, Tx};
use crate::store::{Result, Store};
use crate::tasks::facts::TaskChange;

mod lease;
pub use lease::*;

/// The topic of every project where the lines from the forge are written.
pub const EVENTS: &str = "events";

mod gitea;
mod github;
mod gitlab;
mod hubstyle;

pub use gitea::Gitea;
pub use github::GitHub;
pub use gitlab::GitLab;

/// The forges the service can take webhooks from; each is served at `/hooks/<name>`.
pub fn forges() -> [&'static dyn Forge; 3] {
    [&Gitea, &GitHub, &GitLab]
}

// ------------------------------------------------------------------- forges

/// One forge: how to trust its webhooks and how to read them.
///
/// An adapter turns what a forge sends into [`ForgeEvent`]s; everything after that
/// is the same for every forge.
pub trait Forge: Sync {
    /// `gitea`, `github`, `gitlab`: the path of the webhook is `/hooks/<name>`.
    fn name(&self) -> &'static str;
    /// Whether the request comes from the forge that knows `secret`.
    fn verify(&self, secret: &str, headers: &HeaderMap, body: &[u8]) -> bool;
    /// The unique id of the delivery and the name of the event, from the headers.
    fn delivery(&self, headers: &HeaderMap) -> Option<Delivery>;
    /// The event in the terms of the service; `None` for what the service does not use.
    fn parse(&self, event: &str, payload: &Value) -> Option<ForgeEvent>;
    /// The facts of a task an `issues` or `pull_request` event carries, for the task board
    /// (ADR 0002); `None` for other events, and for a forge that does not feed the board.
    fn task(&self, _event: &str, _payload: &Value) -> Option<TaskChange> {
        None
    }
}

/// Which delivery of which event a webhook is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery {
    /// Unique per delivery: a delivery seen before changes nothing.
    pub id: String,
    pub event: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommentAction {
    Created,
    Edited,
    Deleted,
}

/// How a run on the default branch ended. Cancelled, skipped and unfinished runs
/// say nothing about the branch and are `Other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunOutcome {
    Passed,
    Failed,
    Other,
}

/// A comment on an issue, a pull request or a merge request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    /// `owner/name`.
    pub repo: String,
    pub issue: i64,
    pub title: String,
    pub comment_id: i64,
    pub action: CommentAction,
    pub body: String,
}

/// A merged pull request (merge request).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Merged {
    pub repo: String,
    pub number: Option<i64>,
    /// The branch the pull request came from.
    pub branch: Option<String>,
    /// The head commit of that branch when it was merged.
    pub head: Option<String>,
    /// The branch it was merged into.
    pub base: Option<String>,
    /// The default branch of the repository.
    pub default_branch: Option<String>,
}

/// A new head commit pushed to the branch of a pull request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pushed {
    pub repo: String,
    pub number: i64,
    pub branch: Option<String>,
    /// The new head commit.
    pub head: String,
    /// Who pushed, as the forge names them.
    pub author: String,
}

/// A pull request (merge request) that is open, or was closed without a merge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullState {
    pub repo: String,
    pub number: Option<i64>,
    /// The branch the pull request came from.
    pub branch: String,
    pub open: bool,
    /// The forge says it cannot be merged because of a conflict.
    pub conflicting: bool,
}

/// A published release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub repo: String,
    pub tag: String,
    pub url: String,
}

/// A finished run of a pipeline or a workflow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub repo: String,
    pub branch: String,
    pub default_branch: String,
    pub outcome: RunOutcome,
    /// What tells one workflow of the repository from another.
    pub workflow: String,
    pub title: Option<String>,
    pub url: String,
}

/// What a webhook says, in the terms of the service and not of one forge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgeEvent {
    Comment(Comment),
    Merged(Merged),
    /// A pull request closed without a merge.
    Closed(Merged),
    Pushed(Pushed),
    Pull(PullState),
    Release(Release),
    Run(Run),
}

impl ForgeEvent {
    /// A name for the metrics: bounded, ours.
    pub fn kind(&self) -> &'static str {
        match self {
            ForgeEvent::Comment(_) => "comment",
            ForgeEvent::Merged(_) => "merged",
            ForgeEvent::Closed(_) => "closed",
            ForgeEvent::Pushed(_) => "pushed",
            ForgeEvent::Pull(_) => "pull",
            ForgeEvent::Release(_) => "release",
            ForgeEvent::Run(_) => "run",
        }
    }

    /// The kind of event a repository's file asks for.
    pub fn event(&self) -> chappe_repo::Event {
        use chappe_repo::Event;
        match self {
            ForgeEvent::Comment(_) => Event::IssueComment,
            ForgeEvent::Merged(_)
            | ForgeEvent::Closed(_)
            | ForgeEvent::Pushed(_)
            | ForgeEvent::Pull(_) => Event::PullRequest,
            ForgeEvent::Release(_) => Event::Release,
            ForgeEvent::Run(_) => Event::WorkflowRun,
        }
    }

    pub fn repo(&self) -> &str {
        match self {
            ForgeEvent::Comment(e) => &e.repo,
            ForgeEvent::Merged(e) | ForgeEvent::Closed(e) => &e.repo,
            ForgeEvent::Pushed(e) => &e.repo,
            ForgeEvent::Pull(e) => &e.repo,
            ForgeEvent::Release(e) => &e.repo,
            ForgeEvent::Run(e) => &e.repo,
        }
    }
}
/// A lease without `until` holds for this long.
const DEFAULT_LEASE_SECS: i64 = 2 * 3600;
const KEEP_DELIVERIES_SECS: i64 = 7 * 24 * 3600;
/// A lease stays this long after it ran out (a release finds its lease in it).
const KEEP_LEASES_SECS: i64 = 30 * 24 * 3600;
const KEEP_ACTIVITY_SECS: i64 = 60 * 24 * 3600;
/// Digests are written for days up to this long ago.
const DIGEST_DAYS: i64 = 7;
const MAX_LINE_CHARS: usize = 560;
/// Pull requests named in a digest.
const DIGEST_LISTED: usize = 8;

// ---------------------------------------------------------------- signature

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new();
    inner.update(block.map(|b| b ^ 0x36));
    inner.update(message);
    let mut outer = Sha256::new();
    outer.update(block.map(|b| b ^ 0x5c));
    outer.update(inner.finalize());
    outer.finalize().into()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether two byte strings are equal, without an early exit on the first
/// difference.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A header as text.
pub(crate) fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// Whether `signature` (hex, with or without a `sha256=` prefix, as Gitea and
/// GitHub send it) is the HMAC-SHA256 of `body` under `secret`.
pub fn signature_matches(secret: &str, body: &[u8], signature: &str) -> bool {
    let expected = hex(&hmac_sha256(secret.as_bytes(), body));
    let given = signature
        .trim()
        .strip_prefix("sha256=")
        .unwrap_or(signature.trim());
    constant_time_eq(expected.as_bytes(), given.as_bytes())
}

// ------------------------------------------------------------------ helpers

/// The project of a repository: its name, lowercase, other characters as `-`.
pub fn project_of(full_name: &str) -> Option<String> {
    let name = full_name.rsplit('/').next()?.to_lowercase();
    let name: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_lowercase() || c.is_ascii_digit() {
                c
            } else {
                '-'
            }
        })
        .collect();
    let name: String = name.trim_matches('-').chars().take(32).collect();
    let name = name.trim_end_matches('-').to_string();
    (!name.is_empty()).then_some(name)
}

/// One line for the page: no control characters, not too long.
fn line(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > MAX_LINE_CHARS {
        let cut: String = flat.chars().take(MAX_LINE_CHARS - 1).collect();
        format!("{cut}…")
    } else {
        flat
    }
}

/// Writes a line to the `events` topic of `project`. It is nobody's message:
/// it has no receiver and counts toward no noise number.
fn post_event(tx: &dyn Tx, project: &str, text: &str, now: i64) -> Result<()> {
    tx.ensure_project(project)?;
    let text = line(text);
    tx.add_message(&NewRecord::plain(
        project,
        EVENTS,
        FORGE,
        Kind::Notice,
        &text,
        now,
    ))?;
    Ok(())
}

// ------------------------------------------------------------------- events

/// Pages to refresh after an event: `msg:<project>/events`, `board`.
pub type Refresh = Vec<String>;

/// What is old enough to forget at `now`.
fn horizon(now: i64) -> ForgeHorizon {
    ForgeHorizon {
        deliveries: now - KEEP_DELIVERIES_SECS,
        leases: now - KEEP_LEASES_SECS,
        activity: now - KEEP_ACTIVITY_SECS,
    }
}

/// The event to act on and its project: none for a delivery seen before, for what the
/// service does not use, or for a repository that names no project.
fn to_handle<'a>(
    fresh: bool,
    event: Option<&'a ForgeEvent>,
    policy: &Policy,
) -> Option<(&'a ForgeEvent, String)> {
    let event = event.filter(|_| fresh)?;
    Some((event, policy.project_of(event.repo())?))
}

impl Store {
    /// Takes an event of a forge. `delivery` is the unique id of the webhook: a
    /// delivery seen before (forges redeliver) changes nothing.
    pub fn forge_event(
        &self,
        delivery: &str,
        event: Option<&ForgeEvent>,
        now: i64,
    ) -> Result<Refresh> {
        self.forge_delivery(delivery, event, None, now)
    }

    /// Takes a delivery of a forge: its event, and the facts of a task it carries for the
    /// task board (ADR 0002). Only a receiver that checked the signature calls it. A delivery
    /// seen before changes nothing, the task cache included.
    pub fn forge_delivery(
        &self,
        delivery: &str,
        event: Option<&ForgeEvent>,
        task: Option<&TaskChange>,
        now: i64,
    ) -> Result<Refresh> {
        let policy = self.policy();
        // What the repository's file does not ask for is not taken (#313).
        let event = event.filter(|e| policy.accepts(e.repo(), e.event()));
        let task = task.filter(|t| policy.accepts(t.repo(), t.event()));
        self.atomic(|tx| {
            tx.forget_forge_before(&horizon(now))?;
            let fresh = tx.note_delivery(delivery, now)?;
            if fresh && let Some(task) = task {
                crate::tasks::keep(&*tx, task, now)?;
            }
            let Some((event, project)) = to_handle(fresh, event, &policy) else {
                return Ok(vec![]);
            };
            let mut out = Posted::default();
            let tx: &dyn Tx = tx;
            match event {
                ForgeEvent::Comment(e) => issue_comment(tx, e, &project, now, &mut out)?,
                ForgeEvent::Merged(e) => pull_request(tx, e, &project, now, &mut out, &policy)?,
                ForgeEvent::Closed(e) => {
                    let event = PullEvent::Closed;
                    if let Some(branch) = e.branch.as_deref() {
                        tx.note_branch_pull(&project, branch, false, now)?;
                    }
                    pull_follow_up(tx, &e.repo, e.number, &event, now, &mut out)?;
                }
                ForgeEvent::Pushed(e) => {
                    if let Some(branch) = e.branch.as_deref() {
                        tx.note_branch_pull(&project, branch, true, now)?;
                    }
                    pushed(tx, e, &project, now, &mut out)?
                }
                ForgeEvent::Pull(e) => {
                    tx.note_branch_pull(&project, &e.branch, e.open, now)?;
                }
                ForgeEvent::Release(e) => release(tx, e, &project, now, &mut out)?,
                ForgeEvent::Run(e) => workflow_run(tx, e, &project, now, &mut out)?,
            }
            out.pages
                .extend(crate::coord::on_forge_in(tx, event, now, &policy)?);
            Ok(out.refresh())
        })
    }

    /// The leases in force at `now`: the last record of an agent in a resource
    /// issue, if it is not a release and has not run out.
    pub fn leases(&self, now: i64) -> Result<Vec<Lease>> {
        self.forge().leases_in_force(now)
    }

    /// The claims of issues that are held or whose pull request was merged, oldest first.
    pub fn claims(&self) -> Result<Vec<Claim>> {
        self.forge().open_claims()
    }

    /// Writes the digest of every finished day that has activity and no digest
    /// yet, one line per project and day. Returns the projects that got one.
    pub fn post_digests(&self, now: i64) -> Result<Refresh> {
        let today = day_of(now);
        self.atomic(|tx| {
            let mut out = Posted::default();
            for due in tx.due_digests(today, today - DIGEST_DAYS)? {
                post_event(
                    &*tx,
                    &due.project,
                    &digest_text(&due),
                    digest_stamp(due.day),
                )?;
                tx.record_digest(&due.project, due.day)?;
                out.add(&due.project);
            }
            Ok(out.refresh())
        })
    }
}

/// The line of a digest: the merged pull requests (the first few by number) and the
/// claimed issues of the day.
fn digest_text(due: &DueDigest) -> String {
    let mut parts = Vec::new();
    if !due.merged.is_empty() {
        let listed: Vec<String> = due
            .merged
            .iter()
            .take(DIGEST_LISTED)
            .map(|n| format!("#{n}"))
            .collect();
        let more = due.merged.len().saturating_sub(DIGEST_LISTED);
        let more = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        parts.push(format!(
            "PRs merged — {} ({}{more})",
            due.merged.len(),
            listed.join(", ")
        ));
    }
    if due.claimed > 0 {
        parts.push(format!("issues claimed — {}", due.claimed));
    }
    format!(
        "Summary for {}: {}.",
        format_date(due.day * 86_400),
        parts.join("; ")
    )
}

/// A digest is stamped at the end of its day, so that it sits among the day's lines.
fn digest_stamp(day: i64) -> i64 {
    (day + 1) * 86_400 - 1
}

/// The projects whose `events` topic got a line.
#[derive(Default)]
struct Posted {
    projects: Vec<String>,
    /// Pages of threads that got a follow-up, as `msg:<project>/<topic>`.
    pages: Vec<String>,
    board: bool,
}

impl Posted {
    fn add(&mut self, project: &str) {
        if !self.projects.iter().any(|p| p == project) {
            self.projects.push(project.to_string());
        }
    }

    fn refresh(self) -> Refresh {
        let mut out: Refresh = self
            .projects
            .iter()
            .map(|p| format!("msg:{p}/{EVENTS}"))
            .collect();
        for page in self.pages {
            if !out.contains(&page) {
                out.push(page);
            }
        }
        if self.board {
            out.push("board".into());
        }
        out
    }
}

fn issue_comment(
    tx: &dyn Tx,
    comment: &Comment,
    project: &str,
    now: i64,
    out: &mut Posted,
) -> Result<()> {
    let (repo, comment_id, issue) = (comment.repo.as_str(), comment.comment_id, comment.issue);
    if comment.action == CommentAction::Deleted {
        tx.forget_comment(repo, comment_id)?;
        out.board = true;
        return Ok(());
    }
    let body = comment.body.as_str();
    if let Some(claim) = parse_claim(body) {
        record_claim(tx, comment, &claim, now)?;
        out.board = true;
    }
    if counts_as_claim(comment) {
        let reference = comment_id.to_string();
        tx.count_activity(ForgeActivity::Claimed, repo, &reference, project, now)?;
    }
    let Some(record) = parse_lease(body) else {
        return Ok(());
    };
    let until = lease_until(&record, now);
    let facts = tx.lease_facts(repo, issue, &record.agent, comment_id)?;
    tx.record_lease(&NewLease {
        repo,
        issue,
        comment_id,
        title: &comment.title,
        kind: record.kind,
        agent: &record.agent,
        action: record.action.as_deref(),
        result: record.result.as_deref(),
        starts: record.starts,
        until,
        created_at: now,
    })?;
    out.board = true;
    let Some((text, to_all)) = lease_notice(comment, &record, until, &facts) else {
        return Ok(());
    };
    post_event(tx, project, &text, now)?;
    out.add(project);
    if to_all && project != "all" {
        post_event(tx, "all", &text, now)?;
        out.add("all");
    }
    Ok(())
}

fn pull_request(
    tx: &dyn Tx,
    merged: &Merged,
    project: &str,
    now: i64,
    out: &mut Posted,
    policy: &Policy,
) -> Result<()> {
    let repo = merged.repo.as_str();
    if let Some(number) = merged.number {
        tx.count_activity(
            ForgeActivity::Merged,
            repo,
            &number.to_string(),
            project,
            now,
        )?;
    }
    pull_follow_up(tx, repo, merged.number, &PullEvent::Merged, now, out)?;
    // Only the default branch moving makes the others need a rebase.
    if let (Some(base), Some(default)) = (merged.base.as_deref(), merged.default_branch.as_deref())
        && base == default
    {
        let (number, branch) = (merged.number, merged.branch.as_deref());
        let head = merged.head.as_deref();
        out.pages.extend(introduce_in(
            tx, repo, number, branch, head, project, now, policy,
        )?);
    }
    // The work of the branch is done: the board says so next to its issue.
    if let Some(branch) = merged.branch.as_deref() {
        out.board |= tx.mark_branch_merged(repo, branch)? > 0;
        // And so is the dormant claim of its session.
        tx.note_branch_pull(project, branch, false, now)?;
    }
    Ok(())
}

/// Tells under the notice of the pull request what happened to it, when it has one.
fn pull_follow_up(
    tx: &dyn Tx,
    repo: &str,
    number: Option<i64>,
    event: &PullEvent,
    now: i64,
    out: &mut Posted,
) -> Result<()> {
    if let Some(number) = number
        && let Some(page) = pull_follow_up_in(tx, repo, number, event, now)?
    {
        out.pages.push(page);
    }
    Ok(())
}

fn pushed(tx: &dyn Tx, push: &Pushed, project: &str, now: i64, out: &mut Posted) -> Result<()> {
    let by = pushed_by(tx, project, push.branch.as_deref(), &push.author, now)?;
    let event = PullEvent::Pushed {
        head: push.head.clone(),
        by,
    };
    pull_follow_up(tx, &push.repo, Some(push.number), &event, now, out)
}

/// The line of a published release.
fn release_notice(release: &Release) -> String {
    format!(
        "Release published: {} {}. {}",
        release.repo, release.tag, release.url
    )
}

fn release(
    tx: &dyn Tx,
    release: &Release,
    project: &str,
    now: i64,
    out: &mut Posted,
) -> Result<()> {
    post_event(tx, project, &release_notice(release), now)?;
    out.add(project);
    Ok(())
}

/// What a run says about the default branch: red, green, or nothing (another branch, or
/// a run that was cancelled or skipped).
fn run_red(run: &Run) -> Option<bool> {
    if run.branch != run.default_branch {
        return None;
    }
    match run.outcome {
        RunOutcome::Passed => Some(false),
        RunOutcome::Failed => Some(true),
        RunOutcome::Other => None,
    }
}

/// The line when the run turns the default branch red or green again: the branch is red
/// while any workflow's last run on it failed. `red_before` are the workflows red before
/// the run; `red` is what the run says.
fn main_notice(red_before: &[String], run: &Run, red: bool) -> Option<String> {
    let workflow = run.workflow.as_str();
    let was_red = !red_before.is_empty();
    let is_red = red || red_before.iter().any(|w| w != workflow);
    if was_red == is_red {
        return None;
    }
    let (repo, main, url) = (run.repo.as_str(), run.default_branch.as_str(), &run.url);
    Some(if is_red {
        let title = run.title.as_deref().unwrap_or(workflow);
        format!("{main} turned red: {repo}, {title}. {url}")
    } else {
        format!("{main} is green again: {repo}. {url}")
    })
}

fn workflow_run(tx: &dyn Tx, run: &Run, project: &str, now: i64, out: &mut Posted) -> Result<()> {
    // A run of another branch says whether its pull request is green (the last run wins).
    if run.branch != run.default_branch {
        match run.outcome {
            RunOutcome::Passed => tx.note_branch_checks(project, &run.branch, true)?,
            RunOutcome::Failed => tx.note_branch_checks(project, &run.branch, false)?,
            RunOutcome::Other => {}
        }
    }
    let Some(red) = run_red(run) else {
        return Ok(());
    };
    let red_before = tx.red_workflows(&run.repo)?;
    tx.set_main_state(&run.repo, &run.workflow, red, now)?;
    if let Some(text) = main_notice(&red_before, run, red) {
        post_event(tx, project, &text, now)?;
        out.add(project);
    }
    Ok(())
}

/// Feeds a Gitea payload to a store as the webhook receiver would; for tests.
#[cfg(test)]
pub(crate) trait GiteaFeed {
    fn gitea_event(
        &self,
        event: &str,
        delivery: &str,
        payload: &Value,
        now: i64,
    ) -> Result<Refresh>;
}

#[cfg(test)]
impl GiteaFeed for Store {
    fn gitea_event(
        &self,
        event: &str,
        delivery: &str,
        payload: &Value,
        now: i64,
    ) -> Result<Refresh> {
        self.forge_event(delivery, Gitea.parse(event, payload).as_ref(), now)
    }
}

#[cfg(test)]
mod tests;
