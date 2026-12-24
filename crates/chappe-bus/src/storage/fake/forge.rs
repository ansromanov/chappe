//! [`ForgeStore`] over the fake's collections, for both the store and its transaction.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use super::{Fake, FakeTx, State};
use crate::dormant::BranchPull;
use crate::forge::{Claim, Lease, LeaseKind};
use crate::storage::{
    DueDigest, ForgeActivity, ForgeHorizon, ForgeStore, LeaseFacts, NewClaim, NewLease,
};
use crate::store::Result;

/// The forge's ledgers in the fake.
#[derive(Clone, Debug, Default)]
pub(super) struct ForgeState {
    deliveries: HashMap<String, i64>,
    /// By repository and comment.
    leases: HashMap<(String, i64), FakeLease>,
    /// By repository and comment.
    claims: HashMap<(String, i64), FakeClaim>,
    /// By kind, repository and reference: the project and when.
    activity: HashMap<(ForgeActivity, String, String), (String, i64)>,
    /// By repository and workflow: red, since.
    main_state: HashMap<(String, String), (bool, i64)>,
    /// By project and branch: open, green, and when.
    branch_pulls: HashMap<(String, String), (bool, bool, i64)>,
    digests: Vec<(String, i64)>,
    /// Webhook deliveries: when, the forge, the repository, the event and the outcome.
    pub(super) webhook_log: Vec<(i64, String, String, String, String)>,
}

#[derive(Clone, Debug)]
struct FakeLease {
    issue: i64,
    title: String,
    kind: LeaseKind,
    agent: String,
    action: Option<String>,
    until: i64,
}

#[derive(Clone, Debug)]
struct FakeClaim {
    issue: i64,
    title: String,
    agent: Option<String>,
    worktree: Option<String>,
    branch: Option<String>,
    state: ClaimState,
    at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClaimState {
    Claimed,
    Released,
    Merged,
}

fn own(s: Option<&str>) -> Option<String> {
    s.map(str::to_string)
}

/// `CAST(text AS INTEGER)` as SQLite does it: the leading integer, 0 when there is none.
fn leading_integer(text: &str) -> i64 {
    let text = text.trim_start();
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text.strip_prefix('+').unwrap_or(text)),
    };
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    sign * digits[..end].parse::<i64>().unwrap_or(0)
}

impl ForgeState {
    fn refs(&self, project: &str, day: i64, kind: ForgeActivity) -> Vec<String> {
        let mut refs: Vec<&String> = self
            .activity
            .iter()
            .filter(|((k, _, _), (p, at))| *k == kind && p == project && at / 86_400 == day)
            .map(|((_, _, r), _)| r)
            .collect();
        refs.sort_by_key(|r| (leading_integer(r), (*r).clone()));
        refs.into_iter().cloned().collect()
    }
}

fn leases_in_force(f: &ForgeState, now: i64) -> Vec<Lease> {
    let latest = |repo: &str, l: &FakeLease| {
        f.leases
            .iter()
            .filter(|((r, _), o)| r == repo && o.issue == l.issue && o.agent == l.agent)
            .map(|((_, id), _)| *id)
            .max()
    };
    let mut out: Vec<Lease> = f
        .leases
        .iter()
        .filter(|((repo, id), l)| {
            l.kind != LeaseKind::Released && l.until > now && latest(repo, l) == Some(*id)
        })
        .map(|((repo, _), l)| Lease {
            repo: repo.clone(),
            issue: l.issue,
            title: l.title.clone(),
            kind: l.kind,
            agent: l.agent.clone(),
            action: l.action.clone(),
            until: l.until,
        })
        .collect();
    out.sort_by(|a, b| (a.until, &a.repo, a.issue).cmp(&(b.until, &b.repo, b.issue)));
    out
}

fn open_claims(f: &ForgeState) -> Vec<Claim> {
    let mut held: Vec<(&(String, i64), &FakeClaim)> = f
        .claims
        .iter()
        .filter(|(_, c)| c.state != ClaimState::Released)
        .collect();
    held.sort_by_key(|((repo, id), c)| (c.at, *id, repo.clone()));
    held.into_iter()
        .map(|((repo, _), c)| Claim {
            repo: repo.clone(),
            issue: c.issue,
            title: c.title.clone(),
            agent: c.agent.clone(),
            worktree: c.worktree.clone(),
            branch: c.branch.clone(),
            merged: c.state == ClaimState::Merged,
            at: c.at,
        })
        .collect()
}

fn due_digests(f: &ForgeState, today: i64, from_day: i64) -> Vec<DueDigest> {
    let mut due: Vec<(i64, String)> = f
        .activity
        .values()
        .map(|(project, at)| (at / 86_400, project.clone()))
        .filter(|(day, project)| {
            *day < today
                && *day >= from_day
                && !f.digests.iter().any(|(p, d)| p == project && d == day)
        })
        .collect();
    due.sort();
    due.dedup();
    due.into_iter()
        .map(|(day, project)| DueDigest {
            merged: f.refs(&project, day, ForgeActivity::Merged),
            claimed: f.refs(&project, day, ForgeActivity::Claimed).len(),
            project,
            day,
        })
        .collect()
}

fn activity_counts(st: &State, since: i64) -> HashMap<String, (i64, i64)> {
    let mut out: HashMap<String, (i64, i64)> = HashMap::new();
    for ((kind, _, _), (project, at)) in &st.forge.activity {
        if *kind == ForgeActivity::Merged && *at > since {
            out.entry(project.clone()).or_default().0 += 1;
        }
    }
    for w in st.wakes.values().filter(|w| w.created_at > since) {
        if let Some(s) = st.sessions.get(&w.handle) {
            out.entry(s.session.project.clone()).or_default().1 += 1;
        }
    }
    out
}

macro_rules! forge_over_state {
    ($ty:ty) => {
        impl ForgeStore for $ty {
            fn forget_forge_before(&self, h: &ForgeHorizon) -> Result<()> {
                self.with(|st| {
                    let f = &mut st.forge;
                    f.deliveries.retain(|_, at| *at >= h.deliveries);
                    f.leases.retain(|_, l| l.until >= h.leases);
                    f.claims.retain(|_, c| c.at >= h.leases);
                    f.activity.retain(|_, (_, at)| *at >= h.activity);
                    f.branch_pulls.retain(|_, (_, _, at)| *at >= h.activity);
                });
                Ok(())
            }

            fn note_delivery(&self, id: &str, at: i64) -> Result<bool> {
                Ok(
                    self.with(|st| match st.forge.deliveries.entry(id.to_string()) {
                        Entry::Occupied(_) => false,
                        Entry::Vacant(v) => {
                            v.insert(at);
                            true
                        }
                    }),
                )
            }

            fn forget_comment(&self, repo: &str, comment_id: i64) -> Result<()> {
                self.with(|st| {
                    let key = (repo.to_string(), comment_id);
                    st.forge.leases.remove(&key);
                    st.forge.claims.remove(&key);
                });
                Ok(())
            }

            fn record_claim(&self, c: &NewClaim<'_>) -> Result<()> {
                self.with(|st| {
                    let key = (c.repo.to_string(), c.comment_id);
                    let entry = st.forge.claims.entry(key).or_insert_with(|| FakeClaim {
                        issue: c.issue,
                        title: String::new(),
                        agent: None,
                        worktree: None,
                        branch: None,
                        state: ClaimState::Claimed,
                        at: c.at,
                    });
                    entry.title = c.title.to_string();
                    entry.agent = own(c.agent);
                    entry.worktree = own(c.worktree);
                    entry.branch = own(c.branch);
                });
                Ok(())
            }

            fn release_claims(&self, repo: &str, issue: i64, agent: Option<&str>) -> Result<()> {
                self.with(|st| {
                    for ((r, _), c) in st.forge.claims.iter_mut() {
                        let whose = match (agent, c.agent.as_deref()) {
                            (None, _) | (_, None) => true,
                            (Some(a), Some(b)) => a == b,
                        };
                        if r == repo && c.issue == issue && c.state == ClaimState::Claimed && whose
                        {
                            c.state = ClaimState::Released;
                        }
                    }
                });
                Ok(())
            }

            fn count_activity(
                &self,
                kind: ForgeActivity,
                repo: &str,
                reference: &str,
                project: &str,
                at: i64,
            ) -> Result<()> {
                self.with(|st| {
                    st.forge
                        .activity
                        .entry((kind, repo.to_string(), reference.to_string()))
                        .or_insert_with(|| (project.to_string(), at));
                });
                Ok(())
            }

            fn lease_facts(
                &self,
                repo: &str,
                issue: i64,
                agent: &str,
                comment_id: i64,
            ) -> Result<LeaseFacts> {
                Ok(self.with(|st| {
                    let leases = &st.forge.leases;
                    let before = leases
                        .iter()
                        .filter(|((r, id), l)| {
                            r == repo && l.issue == issue && l.agent == agent && *id < comment_id
                        })
                        .max_by_key(|((_, id), _)| *id)
                        .map(|(_, l)| l.kind);
                    LeaseFacts {
                        seen: leases.contains_key(&(repo.to_string(), comment_id)),
                        before,
                    }
                }))
            }

            fn record_lease(&self, l: &NewLease<'_>) -> Result<()> {
                self.with(|st| {
                    let key = (l.repo.to_string(), l.comment_id);
                    let issue = st.forge.leases.get(&key).map_or(l.issue, |o| o.issue);
                    st.forge.leases.insert(
                        key,
                        FakeLease {
                            issue,
                            title: l.title.to_string(),
                            kind: l.kind,
                            agent: l.agent.to_string(),
                            action: own(l.action),
                            until: l.until,
                        },
                    );
                });
                Ok(())
            }

            fn mark_branch_merged(&self, repo: &str, branch: &str) -> Result<usize> {
                Ok(self.with(|st| {
                    let mut changed = 0;
                    for ((r, _), c) in st.forge.claims.iter_mut() {
                        if r == repo
                            && c.branch.as_deref() == Some(branch)
                            && c.state == ClaimState::Claimed
                        {
                            c.state = ClaimState::Merged;
                            changed += 1;
                        }
                    }
                    changed
                }))
            }

            fn note_branch_pull(
                &self,
                project: &str,
                branch: &str,
                open: bool,
                at: i64,
            ) -> Result<()> {
                self.with(|st| {
                    let key = (project.to_string(), branch.to_string());
                    let green = st.forge.branch_pulls.get(&key).is_some_and(|p| p.1);
                    st.forge.branch_pulls.insert(key, (open, green, at));
                });
                Ok(())
            }

            fn note_branch_checks(&self, project: &str, branch: &str, green: bool) -> Result<()> {
                self.with(|st| {
                    let key = (project.to_string(), branch.to_string());
                    if let Some(p) = st.forge.branch_pulls.get_mut(&key) {
                        p.1 = green;
                    }
                });
                Ok(())
            }

            fn branch_pull(&self, project: &str, branch: &str) -> Result<Option<BranchPull>> {
                Ok(self.with(|st| {
                    let key = (project.to_string(), branch.to_string());
                    st.forge
                        .branch_pulls
                        .get(&key)
                        .map(|&(open, green, _)| BranchPull { open, green })
                }))
            }

            fn red_workflows(&self, repo: &str) -> Result<Vec<String>> {
                Ok(self.with(|st| {
                    let mut red: Vec<String> = st
                        .forge
                        .main_state
                        .iter()
                        .filter(|((r, _), (red, _))| r == repo && *red)
                        .map(|((_, w), _)| w.clone())
                        .collect();
                    red.sort();
                    red
                }))
            }

            fn set_main_state(
                &self,
                repo: &str,
                workflow: &str,
                red: bool,
                since: i64,
            ) -> Result<()> {
                self.with(|st| {
                    st.forge
                        .main_state
                        .insert((repo.to_string(), workflow.to_string()), (red, since))
                });
                Ok(())
            }

            fn leases_in_force(&self, now: i64) -> Result<Vec<Lease>> {
                Ok(self.with(|st| leases_in_force(&st.forge, now)))
            }

            fn open_claims(&self) -> Result<Vec<Claim>> {
                Ok(self.with(|st| open_claims(&st.forge)))
            }

            fn due_digests(&self, today: i64, from_day: i64) -> Result<Vec<DueDigest>> {
                Ok(self.with(|st| due_digests(&st.forge, today, from_day)))
            }

            fn record_digest(&self, project: &str, day: i64) -> Result<()> {
                self.with(|st| st.forge.digests.push((project.to_string(), day)));
                Ok(())
            }

            fn activity_counts(&self, since: i64) -> Result<HashMap<String, (i64, i64)>> {
                Ok(self.with(|st| activity_counts(st, since)))
            }

            fn log_webhook(
                &self,
                forge: &str,
                repo: &str,
                event: &str,
                outcome: &str,
                now: i64,
            ) -> Result<()> {
                self.with(|st| {
                    let log = &mut st.forge.webhook_log;
                    log.push((now, forge.into(), repo.into(), event.into(), outcome.into()));
                    let newest: std::collections::HashMap<String, i64> =
                        log.iter()
                            .fold(Default::default(), |mut m, (at, _, r, ..)| {
                                let e = m.entry(r.clone()).or_insert(*at);
                                *e = (*e).max(*at);
                                m
                            });
                    log.retain(|(at, _, r, ..)| {
                        *at >= now - crate::stats::KEEP_LOGS_SECS || newest.get(r) == Some(at)
                    });
                });
                Ok(())
            }

            fn webhook_last(&self, repo: &str) -> Result<Option<i64>> {
                Ok(self.with(|st| {
                    st.forge
                        .webhook_log
                        .iter()
                        .filter(|(_, _, r, ..)| r.to_lowercase() == repo)
                        .map(|(at, ..)| *at)
                        .max()
                }))
            }
        }
    };
}

forge_over_state!(Fake);
forge_over_state!(FakeTx);

#[cfg(test)]
mod tests {
    use super::leading_integer;

    #[test]
    fn a_reference_is_ordered_by_its_leading_integer_as_sqlite_casts_it() {
        assert_eq!(leading_integer("572"), 572);
        assert_eq!(leading_integer(" 12abc"), 12);
        assert_eq!(leading_integer("-3"), -3);
        assert_eq!(leading_integer("x9"), 0);
        assert_eq!(leading_integer(""), 0);
    }
}
