//! The usage area of the fake: the same upsert rules as the SQL, over plain maps.

use std::collections::BTreeMap;

use super::super::{
    AccountRow, AskOutcome, BusRow, FailedWakes, FormatRow, LimitRow, UsageRow, UsageStore,
    WakeState,
};
use super::{Fake, FakeTx, State};
use crate::message::Kind;
use crate::registry::Session;
use crate::store::Result;

type Key = (String, String, String, String, String, i64);
const DAY: i64 = 86_400;

#[derive(Clone, Debug, Default)]
pub(super) struct Usage {
    counts: BTreeMap<Key, UsageRow>,
    bus: BTreeMap<(String, String, String, i64), BusRow>,
    limits: BTreeMap<(String, String, String, i64), LimitRow>,
    accounts: BTreeMap<(String, String), AccountRow>,
    formats: BTreeMap<(String, String, String), FormatRow>,
    salt: Option<String>,
}

fn key(r: &UsageRow) -> Key {
    let (a, b) = (r.machine.clone(), r.tool.clone());
    (
        a,
        b,
        r.session.clone(),
        r.subagent.clone(),
        r.model.clone(),
        r.at,
    )
}

/// The session a message of `sender` to `to` is counted for: both are sessions, and not the
/// same one; a bot is none.
fn counted<'a>(st: &'a State, sender: &str, to: Option<&str>) -> Option<&'a Session> {
    to.filter(|to| *to != sender && st.sessions.contains_key(*to))?;
    st.sessions
        .get(sender)
        .map(|s| &s.session)
        .filter(|s| !s.steward)
}

fn bus_row(s: &Session, at: i64, n: i64) -> BusRow {
    BusRow {
        machine: s.machine.clone(),
        tool: s.tool.clone(),
        session: s.session_id.clone().unwrap_or_else(|| s.handle.clone()),
        project: s.project.clone(),
        handle: s.handle.clone(),
        at: at - at % 3600,
        n,
    }
}

/// Counts a message of one session to another, kept for when the message is deleted.
pub(super) fn count_bus(st: &mut State, sender: &str, to: Option<&str>, at: i64) {
    let Some(row) = counted(st, sender, to).map(|s| bus_row(s, at, 0)) else {
        return;
    };
    let key = (
        row.machine.clone(),
        row.tool.clone(),
        row.session.clone(),
        row.at,
    );
    st.usage.bus.entry(key).or_insert(row).n += 1;
}

/// The messages between sessions since `since`: from the messages, else from the counters.
fn bus_since(st: &State, since: i64) -> Vec<BusRow> {
    let mut derived: std::collections::BTreeMap<(String, String, String, i64), BusRow> =
        Default::default();
    let mut written = std::collections::BTreeSet::new();
    for m in st.messages.values() {
        let sender = st.sessions.get(&m.sender).map(|s| &s.session);
        if let Some(s) = sender {
            let r = bus_row(s, m.created_at, 0);
            written.insert((r.machine, r.tool, r.session, r.at));
        }
        if m.created_at < since {
            continue;
        }
        if let Some(s) = counted(st, &m.sender, m.to_handle.as_deref()) {
            let row = bus_row(s, m.created_at, 0);
            let key = (
                row.machine.clone(),
                row.tool.clone(),
                row.session.clone(),
                row.at,
            );
            derived.entry(key).or_insert(row).n += 1;
        }
    }
    let kept = st
        .usage
        .bus
        .iter()
        .filter(|(key, r)| {
            r.at >= since
                && !written.iter().any(|w: &(String, String, String, i64)| {
                    let span = if key.3 % 86_400 == 0 { 86_400 } else { 3600 };
                    (&w.0, &w.1, &w.2) == (&key.0, &key.1, &key.2)
                        && w.3 >= key.3
                        && w.3 < key.3 + span
                })
        })
        .map(|(_, r)| r.clone());
    derived.into_values().chain(kept).collect()
}

fn put(st: &mut State, r: &UsageRow) {
    let mut new = r.clone();
    let registered = st
        .sessions
        .values()
        .map(|s| &s.session)
        .filter(|s| {
            s.machine == r.machine
                && s.tool == r.tool
                && s.session_id.as_deref() == Some(r.session.as_str())
        })
        .max_by_key(|s| s.last_seen);
    if let Some(s) = registered {
        new.handle = s.handle.clone();
        if new.subagent.is_empty() || new.project.is_empty() {
            new.project = s.project.clone();
        }
    }
    let Some(old) = st.usage.counts.get_mut(&key(&new)) else {
        st.usage.counts.insert(key(&new), new);
        return;
    };
    if !new.account.is_empty() {
        old.account = new.account;
    }
    if !new.handle.is_empty() {
        old.handle = new.handle;
        old.project = new.project;
    } else if old.handle.is_empty() {
        old.project = new.project;
    }
    old.input = old.input.max(new.input);
    old.cache_read = old.cache_read.max(new.cache_read);
    old.cache_write = old.cache_write.max(new.cache_write);
    old.output = old.output.max(new.output);
    old.calls = old.calls.max(new.calls);
    old.direct = old.direct.max(new.direct);
    old.cache_write_1h = old.cache_write_1h.max(new.cache_write_1h);
    old.direct_sub = old.direct_sub.max(new.direct_sub);
}

fn roll_up(u: &mut Usage, before: i64) {
    let old = |at: i64| at < before && at % DAY != 0;
    let rows: Vec<_> = u.counts.values().filter(|r| old(r.at)).cloned().collect();
    for mut r in rows {
        u.counts.remove(&key(&r));
        r.at -= r.at % DAY;
        match u.counts.get_mut(&key(&r)) {
            Some(d) => {
                d.input += r.input;
                d.cache_read += r.cache_read;
                d.cache_write += r.cache_write;
                d.output += r.output;
                d.calls += r.calls;
                d.direct += r.direct;
                d.cache_write_1h += r.cache_write_1h;
                d.direct_sub += r.direct_sub;
            }
            None => {
                u.counts.insert(key(&r), r);
            }
        }
    }
    let rows: Vec<_> = u.bus.values().filter(|r| old(r.at)).cloned().collect();
    for mut r in rows {
        u.bus
            .remove(&(r.machine.clone(), r.tool.clone(), r.session.clone(), r.at));
        r.at -= r.at % DAY;
        let n = r.n;
        let k = (r.machine.clone(), r.tool.clone(), r.session.clone(), r.at);
        match u.bus.get_mut(&k) {
            Some(d) => d.n += n,
            None => {
                u.bus.insert(k, r);
            }
        }
    }
}

macro_rules! usage_store {
    ($t:ty) => {
        impl UsageStore for $t {
            fn put_usage(&self, rows: &[UsageRow]) -> Result<()> {
                self.with(|st| rows.iter().for_each(|r| put(st, r)));
                Ok(())
            }
            fn usage_since(&self, since: i64) -> Result<Vec<UsageRow>> {
                Ok(self.with(|st| {
                    let rows = st.usage.counts.values();
                    rows.filter(|r| r.at >= since).cloned().collect()
                }))
            }
            fn bus_since(&self, since: i64) -> Result<Vec<BusRow>> {
                Ok(self.with(|st| bus_since(st, since)))
            }
            fn roll_up_usage(&self, before: i64) -> Result<()> {
                self.with(|st| roll_up(&mut st.usage, before));
                Ok(())
            }
            fn put_limits(&self, rows: &[LimitRow]) -> Result<()> {
                self.with(|st| {
                    for r in rows {
                        let k = (r.account.clone(), r.tool.clone(), r.window.clone(), r.at);
                        let newer = st
                            .usage
                            .limits
                            .get(&k)
                            .is_none_or(|o| r.observed_at >= o.observed_at);
                        if newer {
                            st.usage.limits.insert(k, r.clone());
                        }
                    }
                });
                Ok(())
            }
            fn limits_since(&self, since: i64) -> Result<Vec<LimitRow>> {
                Ok(self.with(|st| {
                    let rows = st.usage.limits.values();
                    rows.filter(|r| r.at >= since).cloned().collect()
                }))
            }
            fn prune_limits(&self, before: i64) -> Result<()> {
                self.with(|st| st.usage.limits.retain(|_, r| r.at >= before));
                Ok(())
            }
            fn put_accounts(&self, rows: &[AccountRow]) -> Result<()> {
                self.with(|st| {
                    for r in rows {
                        let mut new = r.clone();
                        let k = (r.account.clone(), r.tool.clone());
                        if let Some(old) = st.usage.accounts.get(&k)
                            && new.plan.is_empty()
                        {
                            new.plan = old.plan.clone();
                        }
                        st.usage.accounts.insert(k, new);
                    }
                });
                Ok(())
            }
            fn accounts(&self) -> Result<Vec<AccountRow>> {
                Ok(self.with(|st| st.usage.accounts.values().cloned().collect()))
            }
            fn put_formats(&self, rows: &[FormatRow]) -> Result<()> {
                self.with(|st| {
                    for r in rows {
                        let k = (r.machine.clone(), r.tool.clone(), r.version.clone());
                        st.usage.formats.insert(k, r.clone());
                    }
                });
                Ok(())
            }
            fn formats_since(&self, since: i64) -> Result<Vec<FormatRow>> {
                Ok(self.with(|st| {
                    let rows = st.usage.formats.values();
                    rows.filter(|r| r.seen_at >= since).cloned().collect()
                }))
            }
            fn usage_salt(&self, candidate: &str) -> Result<String> {
                Ok(self.with(|st| {
                    st.usage
                        .salt
                        .get_or_insert_with(|| candidate.to_string())
                        .clone()
                }))
            }
            fn ask_outcomes(&self, since: i64, now: i64) -> Result<Vec<AskOutcome>> {
                Ok(self.with(|st| {
                    let mut out: BTreeMap<String, AskOutcome> = BTreeMap::new();
                    for m in st.messages.values() {
                        if m.kind != Kind::Ask || m.created_at < since {
                            continue;
                        }
                        let answered = st.messages.values().any(|a| a.answers == Some(m.id));
                        let o = out.entry(m.project.clone()).or_insert_with(|| AskOutcome {
                            project: m.project.clone(),
                            ..AskOutcome::default()
                        });
                        o.asks += 1;
                        let first = st.messages.values().filter(|a| a.answers == Some(m.id));
                        let first = first.map(|a| a.created_at).min();
                        o.late += i64::from(m.reply_by.zip(first).is_some_and(|(by, at)| by < at));
                        o.answered += i64::from(answered);
                        o.expired += i64::from(!answered && m.reply_by.is_some_and(|t| t < now));
                    }
                    out.into_values().collect()
                }))
            }
            fn refusals_since(&self, since: i64) -> Result<Vec<(String, String, i64)>> {
                Ok(self.with(|st| {
                    let mut out: BTreeMap<(String, String), i64> = BTreeMap::new();
                    for (at, project, reason) in &st.rejections {
                        if *at >= since {
                            *out.entry((project.clone(), reason.clone())).or_default() += 1;
                        }
                    }
                    out.into_iter().map(|((p, r), n)| (p, r, n)).collect()
                }))
            }
            fn failed_wakes_since(&self, since: i64) -> Result<Vec<FailedWakes>> {
                Ok(self.with(|st| {
                    let mut out: BTreeMap<(String, String, String), i64> = BTreeMap::new();
                    for w in st.wakes.values() {
                        if w.state != WakeState::Expired || w.attempts == 0 || w.created_at < since
                        {
                            continue;
                        }
                        let Some(s) = st.sessions.get(&w.handle) else {
                            continue;
                        };
                        let k = (
                            s.session.machine.clone(),
                            s.session.tool.clone(),
                            w.note.clone().unwrap_or_default(),
                        );
                        *out.entry(k).or_default() += 1;
                    }
                    out.into_iter()
                        .map(|((machine, tool, reason), n)| FailedWakes {
                            machine,
                            tool,
                            reason,
                            n,
                        })
                        .collect()
                }))
            }
        }
    };
}

usage_store!(Fake);
usage_store!(FakeTx);
