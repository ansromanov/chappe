//! Watched pull requests: events instead of polling. The session working on a branch is told
//! once when its pull request is merged, red or conflicting; a session that watches a pull
//! request gets one event (merged, closed or red) and the watch ends. All of it is read from
//! the webhooks: what a forge does not send is not known.

use super::*;
use crate::forge::{ForgeEvent, RunOutcome};
use crate::messaging::canonical_pull;
use crate::storage::PullSeen;

/// How long ago a session was seen to count as the one working on the branch.
const AUTHOR_SEEN_SECS: i64 = 86_400;

/// A red pull request is stored as `red` and the workflows that failed, one a line.
fn is_red(state: &str) -> bool {
    state == "red" || state.starts_with("red\n")
}

/// The state after `workflow` failed, or passed (`failed` false): green again (`open`) only
/// when no failed workflow is left.
fn checked(state: &str, workflow: &str, failed: bool) -> String {
    let mut red: Vec<&str> = state.lines().skip(1).filter(|w| *w != workflow).collect();
    if failed {
        red.push(workflow);
    }
    match red.is_empty() {
        true => "open".to_string(),
        false => format!("red\n{}", red.join("\n")),
    }
}

/// What the watchers of a pull request are told of.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Happened {
    Merged,
    Closed,
    Red,
    Conflicting,
}

impl Happened {
    fn state(self) -> &'static str {
        match self {
            Happened::Merged => "merged",
            Happened::Closed => "closed",
            Happened::Red => "red",
            Happened::Conflicting => "conflicting",
        }
    }
}

struct Facts<'a> {
    tx: &'a dyn Tx,
    repo: String,
    project: String,
    now: i64,
    policy: &'a Policy,
}

impl Facts<'_> {
    fn key(&self, branch: &str, what: &str) -> String {
        format!("{} {branch} {what}", self.repo)
    }

    fn seen(&self, number: i64, branch: &str, state: &str) -> StoreResult<()> {
        self.tx.put_pull_seen(&PullSeen {
            repo: self.repo.clone(),
            number,
            branch: branch.to_string(),
            state: state.to_string(),
            at: self.now,
        })
    }

    /// Tells the watchers of `number` and ends their watch.
    fn watchers(&self, number: i64, what: Happened, pages: &mut Pages) -> StoreResult<()> {
        // A conflict does not end a watch: it says merged, closed or red.
        if what == Happened::Conflicting {
            return Ok(());
        }
        let text = format!(
            "{}#{number} is {}. Your watch of it has ended.",
            self.repo,
            what.state()
        );
        for handle in self.tx.watchers(&self.repo, number)? {
            tell_one(self.tx, &handle, &text, true, self.now, self.policy, pages)?;
        }
        self.tx.drop_watches(&self.repo, number)
    }

    /// Tells the session working on `branch`, once. A watcher of the pull request hears it
    /// from its watch.
    fn author(
        &self,
        number: Option<i64>,
        branch: &str,
        what: Happened,
        pages: &mut Pages,
    ) -> StoreResult<()> {
        let notify = self.policy.notify(&self.repo);
        let wanted = match what {
            Happened::Merged => notify.merged(),
            Happened::Red => notify.red(),
            Happened::Conflicting => notify.conflict(),
            Happened::Closed => false,
        };
        if !crate::dormant::names_work(branch) || !wanted {
            return Ok(());
        }
        let since = self.now - AUTHOR_SEEN_SECS;
        let mut found = self.tx.branch_sessions(&self.project, branch, since)?;
        found.sort_by_key(|s| std::cmp::Reverse(s.last_seen));
        let Some(author) = found.into_iter().next() else {
            return Ok(());
        };
        if let Some(n) = number
            && what != Happened::Conflicting
            && self.tx.watchers(&self.repo, n)?.contains(&author.handle)
        {
            return Ok(());
        }
        // A merge is of one pull request; red and conflicting are of the branch as it is now.
        let key = match what {
            Happened::Merged => self.key(branch, &format!("merged {number:?}")),
            _ => self.key(branch, what.state()),
        };
        if !self.tx.mark_told(&key, self.now)? {
            return Ok(());
        }
        let pull = number.map_or(String::new(), |n| format!("#{n}"));
        let state = match what {
            Happened::Conflicting => "in conflict with its base",
            other => other.state(),
        };
        let text = format!(
            "Your pull request {}{pull} (branch {branch}) is {state}.",
            self.repo
        );
        tell(
            self.tx,
            &[author],
            &text,
            true,
            self.now,
            self.policy,
            pages,
        )
    }

    /// The branch moved or passed: what was told of it may be told again.
    fn fresh(&self, branch: &str) -> StoreResult<()> {
        for what in [Happened::Red, Happened::Conflicting] {
            self.tx.forget_told(&self.key(branch, what.state()))?;
        }
        Ok(())
    }
}

/// What an event of a forge means for watchers and authors.
pub(crate) fn on_forge_in(
    tx: &dyn Tx,
    event: &ForgeEvent,
    now: i64,
    policy: &Policy,
) -> StoreResult<Vec<String>> {
    let Some(project) = policy.project_of(event.repo()) else {
        return Ok(vec![]);
    };
    let f = Facts {
        tx,
        repo: event.repo().to_ascii_lowercase(),
        project,
        now,
        policy,
    };
    let mut pages = Pages::default();
    match event {
        ForgeEvent::Merged(m) | ForgeEvent::Closed(m) => {
            let what = match event {
                ForgeEvent::Merged(_) => Happened::Merged,
                _ => Happened::Closed,
            };
            let branch = m.branch.as_deref();
            if let (Some(number), Some(branch)) = (m.number, branch) {
                f.seen(number, branch, what.state())?;
            }
            if let Some(branch) = branch {
                f.author(m.number, branch, what, &mut pages)?;
            }
            if let Some(number) = m.number {
                f.watchers(number, what, &mut pages)?;
            }
        }
        ForgeEvent::Pushed(p) => {
            if let Some(branch) = p.branch.as_deref() {
                f.seen(p.number, branch, "open")?;
                f.fresh(branch)?;
            }
        }
        ForgeEvent::Pull(p) => {
            if let Some(number) = p.number {
                let state = match (p.open, tx.pull_seen(&f.repo, number)?) {
                    (false, _) => "closed".to_string(),
                    // An event that only edits the pull request says nothing of its checks.
                    (true, Some(old)) if is_red(&old.state) => old.state,
                    (true, _) => "open".to_string(),
                };
                f.seen(number, &p.branch, &state)?;
            }
            if p.open && p.conflicting {
                f.author(p.number, &p.branch, Happened::Conflicting, &mut pages)?;
            }
        }
        ForgeEvent::Run(r) if r.branch != r.default_branch => {
            let failed = match r.outcome {
                RunOutcome::Failed => true,
                RunOutcome::Passed => false,
                RunOutcome::Other => return Ok(vec![]),
            };
            let mut pulls = tx.pulls_on(&f.repo, &r.branch)?;
            pulls.retain(|p| p.state == "open" || is_red(&p.state));
            let mut red = false;
            for pull in &pulls {
                let state = checked(&pull.state, &r.workflow, failed);
                red |= is_red(&state);
                f.seen(pull.number, &r.branch, &state)?;
            }
            if !failed {
                if !red {
                    f.fresh(&r.branch)?;
                }
            } else if let Some(last) = pulls.last() {
                f.author(Some(last.number), &r.branch, Happened::Red, &mut pages)?;
                for pull in &pulls {
                    f.watchers(pull.number, Happened::Red, &mut pages)?;
                }
            }
        }
        _ => {}
    }
    Ok(pages.into_vec())
}

/// What became of a watch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Watched {
    /// There is nothing to wait for: the state it is in.
    Already(String),
    /// Accepted; `quiet_since` is the last webhook of a repository silent for too long.
    Waiting { quiet_since: Option<i64> },
}

impl Store {
    /// The session waits for `pull` (`owner/repo#7`) to be merged, closed or red. Returns
    /// what it is already, when there is nothing to wait for.
    pub fn watch(
        &self,
        agent: &Agent,
        handle: &str,
        pull: &str,
        now: i64,
    ) -> Result<Watched, SessionError> {
        let Some(pull) = canonical_pull(pull) else {
            return Err(SessionError::Invalid(
                "a pull request is OWNER/REPO#NUMBER".into(),
            ));
        };
        let Some((repo, number)) = pull
            .split_once('#')
            .and_then(|(r, n)| Some((r, n.parse::<i64>().ok()?)))
        else {
            return Err(SessionError::Invalid(
                "a pull request is OWNER/REPO#NUMBER".into(),
            ));
        };
        self.atomic_write(|tx| {
            if let Err(e) = caller(tx, agent, handle, now)? {
                return Ok(Err(e));
            }
            if let Some(seen) = tx.pull_seen(repo, number)?
                && seen.state != "open"
            {
                let state = seen.state.lines().next().unwrap_or_default();
                return Ok(Ok(Watched::Already(state.to_string())));
            }
            let Some(last) = tx.webhook_last(&repo.to_ascii_lowercase())? else {
                return Ok(Err(SessionError::Invalid(format!(
                    "no webhook of {repo} has ever come, so nothing would be told of it. Connect it: `chappe-bus forges add github --mode app` (for Gitea or GitLab `forges add gitea|gitlab --repo {repo}`), see docs/forges.md"
                ))));
            };
            let quiet_since =
                (now - last > crate::policy::globals::watch_stale_after()).then_some(last);
            tx.add_watch(repo, number, handle, now)?;
            Ok(Ok(Watched::Waiting { quiet_since }))
        })?
    }
}
