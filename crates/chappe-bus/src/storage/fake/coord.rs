//! [`CoordStore`] over the fake's collections, for both the store and its transaction.

use std::collections::{BTreeMap, BTreeSet};

use super::{Fake, FakeTx};
use crate::storage::coord::{
    BusLease, CoordStore, LeaseWait, PullSeen, Quiet, QuietMember, RepoFileRow, WebhookUse,
};
use crate::store::Result;

type Key = (String, String, String);

#[derive(Clone, Debug, Default)]
pub(super) struct CoordState {
    leases: BTreeMap<Key, BusLease>,
    waits: BTreeMap<Key, LeaseWait>,
    quiets: BTreeMap<i64, Quiet>,
    members: BTreeMap<(i64, String), QuietMember>,
    pub(super) pulls: BTreeMap<(String, i64), PullSeen>,
    watches: BTreeMap<(String, i64, String), i64>,
    repos: BTreeMap<(String, String), RepoFileRow>,
    told: BTreeMap<String, i64>,
}

fn key(scope: &str, resource: &str, holder: &str) -> Key {
    (scope.into(), resource.into(), holder.into())
}

macro_rules! coord_over_state {
    ($t:ty) => {
        impl CoordStore for $t {
            fn bus_leases(&self) -> Result<Vec<BusLease>> {
                Ok(self.with(|st| st.coord.leases.values().cloned().collect()))
            }
            fn put_lease(&self, l: &BusLease) -> Result<()> {
                self.with(|st| {
                    let k = key(&l.scope, &l.resource, &l.holder);
                    st.coord.leases.insert(k, l.clone())
                });
                Ok(())
            }
            fn drop_lease(&self, scope: &str, resource: &str, holder: &str) -> Result<bool> {
                Ok(self.with(|st| {
                    st.coord
                        .leases
                        .remove(&key(scope, resource, holder))
                        .is_some()
                }))
            }
            fn lease_waits(&self) -> Result<Vec<LeaseWait>> {
                let mut waits: Vec<LeaseWait> =
                    self.with(|st| st.coord.waits.values().cloned().collect());
                waits.sort_by(|a, b| (a.since, &a.holder).cmp(&(b.since, &b.holder)));
                Ok(waits)
            }
            fn put_wait(&self, w: &LeaseWait) -> Result<()> {
                self.with(|st| {
                    let k = key(&w.scope, &w.resource, &w.holder);
                    let since = st.coord.waits.get(&k).map_or(w.since, |old| old.since);
                    st.coord.waits.insert(k, LeaseWait { since, ..w.clone() })
                });
                Ok(())
            }
            fn drop_wait(&self, scope: &str, resource: &str, holder: &str) -> Result<()> {
                self.with(|st| st.coord.waits.remove(&key(scope, resource, holder)));
                Ok(())
            }
            fn quiets(&self, since: i64) -> Result<Vec<Quiet>> {
                Ok(self.with(|st| {
                    let all = st.coord.quiets.values();
                    all.filter(|q| q.by_at > since).cloned().collect()
                }))
            }
            fn add_quiet(&self, q: &Quiet) -> Result<i64> {
                Ok(self.with(|st| {
                    let id = st.coord.quiets.keys().next_back().map_or(1, |id| id + 1);
                    let stored = Quiet {
                        id,
                        reported_at: None,
                        ..q.clone()
                    };
                    st.coord.quiets.insert(id, stored);
                    id
                }))
            }
            fn report_quiet(&self, id: i64, at: i64) -> Result<()> {
                self.with(|st| {
                    if let Some(q) = st.coord.quiets.get_mut(&id) {
                        q.reported_at = Some(at);
                    }
                });
                Ok(())
            }
            fn quiet_members(&self, id: i64) -> Result<Vec<QuietMember>> {
                Ok(self.with(|st| {
                    let all = st.coord.members.iter();
                    all.filter(|((q, _), _)| *q == id)
                        .map(|(_, m)| m.clone())
                        .collect()
                }))
            }
            fn put_quiet_member(&self, id: i64, m: &QuietMember) -> Result<()> {
                self.with(|st| st.coord.members.insert((id, m.handle.clone()), m.clone()));
                Ok(())
            }
            fn pull_seen(&self, repo: &str, number: i64) -> Result<Option<PullSeen>> {
                Ok(self.with(|st| st.coord.pulls.get(&(repo.into(), number)).cloned()))
            }
            fn pulls_on(&self, repo: &str, branch: &str) -> Result<Vec<PullSeen>> {
                Ok(self.with(|st| {
                    let all = st.coord.pulls.values();
                    all.filter(|p| p.repo == repo && p.branch == branch)
                        .cloned()
                        .collect()
                }))
            }
            fn put_pull_seen(&self, p: &PullSeen) -> Result<()> {
                self.with(|st| st.coord.pulls.insert((p.repo.clone(), p.number), p.clone()));
                Ok(())
            }
            fn watchers(&self, repo: &str, number: i64) -> Result<Vec<String>> {
                Ok(self.with(|st| {
                    let all = st.coord.watches.keys();
                    all.filter(|(r, n, _)| r == repo && *n == number)
                        .map(|(_, _, h)| h.clone())
                        .collect()
                }))
            }
            fn add_watch(&self, repo: &str, number: i64, handle: &str, at: i64) -> Result<()> {
                self.with(|st| {
                    let k = (repo.into(), number, handle.into());
                    st.coord.watches.entry(k).or_insert(at);
                });
                Ok(())
            }
            fn drop_watches(&self, repo: &str, number: i64) -> Result<()> {
                self.with(|st| {
                    let watches = &mut st.coord.watches;
                    watches.retain(|(r, n, _), _| r != repo || *n != number);
                });
                Ok(())
            }
            fn mark_told(&self, key: &str, at: i64) -> Result<bool> {
                Ok(self.with(|st| {
                    let new = !st.coord.told.contains_key(key);
                    st.coord.told.entry(key.into()).or_insert(at);
                    new
                }))
            }
            fn forget_told(&self, key: &str) -> Result<()> {
                self.with(|st| st.coord.told.remove(key));
                Ok(())
            }
            fn repo_files(&self) -> Result<Vec<RepoFileRow>> {
                Ok(self.with(|st| st.coord.repos.values().cloned().collect()))
            }
            fn put_repo_file(&self, row: &RepoFileRow) -> Result<()> {
                self.with(|st| {
                    let key = (row.forge.clone(), row.repo.clone());
                    st.coord.repos.insert(key, row.clone());
                });
                Ok(())
            }
            fn drop_repo_file(&self, forge: &str, repo: &str) -> Result<()> {
                self.with(|st| {
                    st.coord
                        .repos
                        .remove(&(forge.to_string(), repo.to_string()));
                });
                Ok(())
            }
            fn purge_coord(&self, before: i64) -> Result<()> {
                self.with(|st| {
                    let c = &mut st.coord;
                    c.quiets.retain(|_, q| q.by_at >= before);
                    let quiets: BTreeSet<i64> = c.quiets.keys().copied().collect();
                    c.members.retain(|(q, _), _| quiets.contains(q));
                    c.waits.retain(|_, w| w.give_up >= before);
                    c.watches.retain(|_, at| *at >= before);
                    c.pulls.retain(|_, p| p.at >= before);
                    c.told.retain(|_, at| *at >= before);
                });
                Ok(())
            }
            fn webhook_uses(&self, since: i64) -> Result<Vec<WebhookUse>> {
                Ok(self.with(|st| {
                    let mut uses: BTreeMap<(String, String), (i64, i64)> = BTreeMap::new();
                    let log = st.forge.webhook_log.iter().filter(|e| e.0 > since);
                    for (_, forge, repo, _, outcome) in log {
                        let n = uses.entry((forge.clone(), repo.clone())).or_default();
                        n.0 += i64::from(outcome == "accepted");
                        n.1 += i64::from(outcome == "ignored");
                    }
                    uses.into_iter()
                        .map(|((forge, repo), (used, ignored))| WebhookUse {
                            forge,
                            repo,
                            used,
                            ignored,
                        })
                        .collect()
                }))
            }
        }
    };
}

coord_over_state!(Fake);
coord_over_state!(FakeTx);
