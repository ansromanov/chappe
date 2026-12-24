//! [`RegistryStore`] over the fake's collections, for both the store and its transaction.

use super::{Fake, FakeSession, FakeTx, State};
use crate::registry::{Filter, NewSession, Session, ephemeral_ttl};
use crate::storage::{RegistryStore, StoredToken};
use crate::store::{Agent, Result, TokenEntry};

fn live(s: &Session, filter: &Filter<'_>, now: i64) -> bool {
    let heard = s.last_seen.max(s.alive_at.unwrap_or(0));
    s.left_at.is_none()
        && (heard > now - crate::policy::globals::gone_after() || s.steward)
        && filter.project.is_none_or(|p| s.project == p)
        && (s.process_gone_at.is_none()
            || s.last_seen > now - crate::policy::globals::process_gone_after()
            || s.steward)
        && (!s.ephemeral || heard > now - ephemeral_ttl() || s.steward)
        && filter.branch.is_none_or(|b| s.branch.as_deref() == Some(b))
        && (filter.include_stewards || !s.steward)
        && filter
            .role
            .is_none_or(|role| s.roles.iter().any(|r| r == role))
}

fn end_stewards(state: &mut State, now: i64, which: impl Fn(&Session) -> bool) {
    for f in state.sessions.values_mut() {
        let s = &mut f.session;
        if s.steward && s.left_at.is_none() && which(s) {
            s.left_at = Some(now);
        }
    }
}

fn session_mut<'a>(state: &'a mut State, handle: &str) -> Option<&'a mut FakeSession> {
    state.sessions.get_mut(handle)
}

macro_rules! registry_over_state {
    ($ty:ty) => {
        impl RegistryStore for $ty {
            fn session(&self, handle: &str) -> Result<Option<Session>> {
                Ok(self.with(|st| st.sessions.get(handle).map(|f| f.session.clone())))
            }

            fn live_sessions(&self, filter: Filter<'_>, now: i64) -> Result<Vec<Session>> {
                Ok(self.with(|st| {
                    st.sessions
                        .values()
                        .map(|f| &f.session)
                        .filter(|s| live(s, &filter, now))
                        .cloned()
                        .collect()
                }))
            }

            fn branch_sessions(
                &self,
                project: &str,
                branch: &str,
                seen_after: i64,
            ) -> Result<Vec<Session>> {
                Ok(self.with(|st| {
                    st.sessions
                        .values()
                        .map(|f| &f.session)
                        .filter(|s| {
                            s.project == project
                                && s.branch.as_deref() == Some(branch)
                                && !s.steward
                                && s.last_seen > seen_after
                        })
                        .cloned()
                        .collect()
                }))
            }

            fn purge_sessions(&self, seen_before: i64, silent_before: i64) -> Result<()> {
                self.with(|st| {
                    st.sessions.retain(|_, f| {
                        let s = &f.session;
                        !(s.last_seen < seen_before
                            && s.alive_at.is_none_or(|t| t < seen_before)
                            && (s.left_at.is_some() || (s.last_seen < silent_before && !s.steward)))
                    })
                });
                Ok(())
            }

            fn find_registered(
                &self,
                agent: &Agent,
                new: &NewSession,
                seen_after: i64,
            ) -> Result<Option<String>> {
                Ok(self.with(|st| {
                    st.sessions
                        .values()
                        .map(|f| &f.session)
                        .filter(|s| {
                            s.machine == agent.machine
                                && s.tool == agent.tool
                                && (s.last_seen > seen_after || s.steward)
                                && match &new.session_id {
                                    Some(id) => s.session_id.as_deref() == Some(id),
                                    None => new.roles.first().is_some_and(|role| {
                                        s.project == new.project
                                            && s.roles.iter().any(|r| r == role)
                                            && new.name.is_some()
                                            && s.name == new.name
                                    }),
                                }
                        })
                        .min_by_key(|s| {
                            (
                                s.left_at.is_some(),
                                std::cmp::Reverse(s.last_seen),
                                &s.handle,
                            )
                        })
                        .map(|s| s.handle.clone())
                }))
            }

            fn insert_session(
                &self,
                handle: &str,
                agent: &Agent,
                new: &NewSession,
                steward: bool,
                now: i64,
            ) -> Result<()> {
                let session = Session {
                    handle: handle.to_string(),
                    machine: agent.machine.clone(),
                    tool: agent.tool.clone(),
                    roles: new.roles.clone(),
                    project: new.project.clone(),
                    issue: new.issue.clone(),
                    branch: new.branch.clone(),
                    worktree: new.worktree.clone(),
                    session_id: new.session_id.clone(),
                    transcript: new.transcript.clone(),
                    name: new.name.clone(),
                    registered_at: now,
                    last_seen: now,
                    left_at: None,
                    process_gone_at: None,
                    alive_at: None,
                    steward,
                    activity: None,
                    ephemeral: new.ephemeral,
                };
                let name_by_hand = new.name_by_hand && new.name.is_some();
                self.with(|st| {
                    st.sessions.insert(
                        handle.to_string(),
                        FakeSession {
                            session,
                            name_by_hand,
                            roles_by_hand: new.roles_by_hand,
                            project_by_hand: new.project_by_hand,
                            idle_since: None,
                            waiter_seen: None,
                            wake_blocked: None,
                        },
                    )
                });
                Ok(())
            }

            fn update_registered(
                &self,
                handle: &str,
                new: &NewSession,
                steward: bool,
                now: i64,
            ) -> Result<()> {
                self.with(|st| {
                    let Some(f) = session_mut(st, handle) else {
                        return;
                    };
                    let s = &mut f.session;
                    if new.roles_by_hand || !f.roles_by_hand {
                        s.roles = new.roles.clone();
                    }
                    if new.project_by_hand || !f.project_by_hand {
                        s.project = new.project.clone();
                    }
                    s.issue = new.issue.clone();
                    s.branch = new.branch.clone();
                    s.worktree = new.worktree.clone();
                    s.transcript = new.transcript.clone();
                    s.last_seen = now;
                    if new.name_by_hand || !f.name_by_hand {
                        s.name = new.name.clone().or(s.name.take());
                    }
                    f.name_by_hand = (new.name_by_hand && new.name.is_some()) || f.name_by_hand;
                    f.roles_by_hand |= new.roles_by_hand;
                    f.project_by_hand |= new.project_by_hand;
                    s.process_gone_at = None;
                    s.left_at = None;
                    s.steward = steward;
                    s.ephemeral = new.ephemeral;
                    f.wake_blocked = None;
                });
                Ok(())
            }

            fn end_other_stewards(&self, agent: &Agent, keep: &str, now: i64) -> Result<()> {
                self.with(|st| {
                    end_stewards(st, now, |s| {
                        s.machine == agent.machine && s.tool == agent.tool && s.handle != keep
                    })
                });
                Ok(())
            }

            fn live_steward_tools(&self) -> Result<Vec<String>> {
                Ok(self.with(|st| {
                    let tools: std::collections::BTreeSet<String> = st
                        .sessions
                        .values()
                        .map(|f| &f.session)
                        .filter(|s| s.steward && s.left_at.is_none())
                        .map(|s| s.tool.clone())
                        .collect();
                    tools.into_iter().collect()
                }))
            }

            fn end_stewards_of_tool(&self, tool: &str, now: i64) -> Result<()> {
                self.with(|st| end_stewards(st, now, |s| s.tool == tool));
                Ok(())
            }

            fn rename_unless_by_hand(&self, handle: &str, name: &str) -> Result<()> {
                self.with(|st| {
                    if let Some(f) = session_mut(st, handle).filter(|f| !f.name_by_hand) {
                        f.session.name = Some(name.to_string());
                    }
                });
                Ok(())
            }

            fn move_place(
                &self,
                handle: &str,
                worktree: Option<&str>,
                branch: Option<&str>,
            ) -> Result<bool> {
                Ok(self.with(|st| {
                    let Some(f) = session_mut(st, handle) else {
                        return false;
                    };
                    let s = &mut f.session;
                    let worktree = worktree.map(str::to_string).or(s.worktree.clone());
                    let branch = branch.map(str::to_string).or(s.branch.clone());
                    if worktree == s.worktree && branch == s.branch {
                        return false;
                    }
                    s.worktree = worktree;
                    s.branch = branch;
                    true
                }))
            }

            fn move_project(&self, handle: &str, project: &str) -> Result<bool> {
                Ok(self.with(|st| {
                    let Some(f) = session_mut(st, handle) else {
                        return false;
                    };
                    if f.session.project == project {
                        return false;
                    }
                    f.session.project = project.to_string();
                    true
                }))
            }

            fn touch(&self, handle: &str, now: i64) -> Result<()> {
                self.with(|st| {
                    if let Some(f) = session_mut(st, handle) {
                        f.session.last_seen = now;
                        f.session.process_gone_at = None;
                        f.idle_since = None;
                    }
                });
                Ok(())
            }

            fn end_session(&self, handle: &str, now: i64) -> Result<()> {
                self.with(|st| {
                    if let Some(f) = session_mut(st, handle) {
                        f.session.left_at.get_or_insert(now);
                    }
                });
                Ok(())
            }

            fn stored_tokens(&self) -> Result<Vec<StoredToken>> {
                Ok(self.with(|st| st.tokens.values().cloned().collect()))
            }

            fn replace_token(&self, e: &TokenEntry, _now: i64) -> Result<()> {
                self.with(|st| {
                    st.tokens
                        .retain(|name, t| !(t.hash == e.hash && *name != e.name));
                    let t = st
                        .tokens
                        .entry(e.name.clone())
                        .or_insert_with(|| StoredToken {
                            name: e.name.clone(),
                            machine: String::new(),
                            tool: String::new(),
                            hash: Vec::new(),
                            last_used_at: None,
                        });
                    t.machine = e.machine.clone();
                    t.tool = e.tool.clone();
                    t.hash = e.hash.to_vec();
                });
                Ok(())
            }

            fn remove_token(&self, name: &str, now: i64) -> Result<()> {
                self.with(|st| {
                    if let Some(t) = st.tokens.remove(name) {
                        end_stewards(st, now, |s| s.machine == t.machine && s.tool == t.tool);
                    }
                });
                Ok(())
            }

            fn token_owner(&self, hash: &[u8; 32]) -> Result<Option<(String, Agent)>> {
                Ok(self.with(|st| {
                    st.tokens.values().find(|t| t.hash == hash).map(|t| {
                        (
                            t.name.clone(),
                            Agent {
                                machine: t.machine.clone(),
                                tool: t.tool.clone(),
                            },
                        )
                    })
                }))
            }

            fn touch_token(&self, name: &str, now: i64, not_after: i64) -> Result<()> {
                self.with(|st| {
                    if let Some(t) = st.tokens.get_mut(name)
                        && t.last_used_at.is_none_or(|l| l <= not_after)
                    {
                        t.last_used_at = Some(now);
                    }
                });
                Ok(())
            }
        }
    };
}

registry_over_state!(Fake);
registry_over_state!(FakeTx);
