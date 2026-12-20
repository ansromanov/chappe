//! [`ActivityStore`] over the fake's collections, for both the store and its transaction.

use super::{Fake, FakeTx};
use crate::activity::Activity;
use crate::storage::{ActivityStore, CollisionKey, ReportedEdits, ToldCollision};
use crate::store::Result;

fn key(k: &CollisionKey<'_>) -> (String, String, String, String) {
    (
        k.repo.to_string(),
        k.path.to_string(),
        k.a.to_string(),
        k.b.to_string(),
    )
}

macro_rules! activity_over_state {
    ($ty:ty) => {
        impl ActivityStore for $ty {
            fn set_activity(&self, handle: &str, record: &Activity) -> Result<()> {
                self.with(|st| {
                    if let Some(f) = st.sessions.get_mut(handle) {
                        f.session.activity = Some(record.clone());
                    }
                });
                Ok(())
            }

            fn reported_edits(
                &self,
                project: &str,
                live_since: i64,
                active_since: i64,
            ) -> Result<Vec<ReportedEdits>> {
                Ok(self.with(|st| {
                    st.sessions
                        .values()
                        .map(|f| &f.session)
                        .filter(|s| {
                            s.project == project
                                && s.left_at.is_none()
                                && !s.steward
                                && s.last_seen > live_since
                        })
                        .filter_map(|s| {
                            let a = s.activity.as_ref()?;
                            (a.repo.is_some() && a.at > active_since).then(|| ReportedEdits {
                                handle: s.handle.clone(),
                                root: a.root.clone(),
                                repo: a.repo.clone(),
                                files: a.files.clone(),
                                branch: s.branch.clone(),
                            })
                        })
                        .collect()
                }))
            }

            fn collision_told(&self, k: &CollisionKey<'_>) -> Result<Option<i64>> {
                Ok(self.with(|st| st.collisions.get(&key(k)).copied()))
            }

            fn record_collision(&self, k: &CollisionKey<'_>, at: i64) -> Result<()> {
                self.with(|st| st.collisions.insert(key(k), at));
                Ok(())
            }

            fn collisions_of(&self, handle: &str, since: i64) -> Result<Vec<ToldCollision>> {
                let mut found: Vec<ToldCollision> = self.with(|st| {
                    st.collisions
                        .iter()
                        .filter(|((_, _, a, b), at)| (a == handle || b == handle) && **at >= since)
                        .map(|((repo, path, a, b), at)| ToldCollision {
                            repo: repo.clone(),
                            path: path.clone(),
                            a: a.clone(),
                            b: b.clone(),
                            at: *at,
                        })
                        .collect()
                });
                found.sort_by(|x, y| (x.at, &x.repo, &x.path).cmp(&(y.at, &y.repo, &y.path)));
                Ok(found)
            }

            fn forget_collisions(&self, before: i64) -> Result<()> {
                self.with(|st| st.collisions.retain(|_, at| *at >= before));
                Ok(())
            }

            fn introduction_told(&self, a: &str, b: &str, head: &str) -> Result<Option<i64>> {
                let key = (a.to_string(), b.to_string(), head.to_string());
                Ok(self.with(|st| st.introductions.get(&key).copied()))
            }

            fn record_introduction(&self, a: &str, b: &str, head: &str, at: i64) -> Result<()> {
                let key = (a.to_string(), b.to_string(), head.to_string());
                self.with(|st| st.introductions.insert(key, at));
                Ok(())
            }

            fn forget_introductions(&self, before: i64) -> Result<()> {
                self.with(|st| st.introductions.retain(|_, at| *at >= before));
                Ok(())
            }
        }
    };
}

activity_over_state!(Fake);
activity_over_state!(FakeTx);
