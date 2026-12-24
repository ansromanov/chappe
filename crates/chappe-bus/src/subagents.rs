//! The subagents that work right now, per session. Kept in the process only: a hook inside a
//! subagent says it works with every batch of tools, so a restart of the service loses nothing
//! that the next batch does not bring back. One is counted until its `SubagentStop`, or until it
//! has said nothing for `dashboard.subagent_live_after`.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use crate::registry::{Result, SessionError, owned_in};
use crate::store::{Agent, Store};

/// More than this per session are not kept: what one token can make the service hold.
const MAX_PER_SESSION: usize = 256;

#[derive(Debug, Default)]
pub struct Subagents(Mutex<HashMap<String, BTreeMap<String, i64>>>);

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

impl Store {
    /// A subagent of `handle` works (`done` false) or stopped. Returns whether the number of
    /// them changed.
    pub fn subagent_seen(
        &self,
        agent: &Agent,
        handle: &str,
        id: &str,
        done: bool,
        now: i64,
    ) -> Result<bool> {
        if !valid_id(id) {
            return Err(SessionError::Invalid("bad subagent id".into()));
        }
        self.atomic(|tx| owned_in(tx, agent, handle))??;
        let mut all = self.subagents.0.lock().unwrap_or_else(|e| e.into_inner());
        let own = all.entry(handle.to_string()).or_default();
        Ok(if done {
            own.remove(id).is_some()
        } else if own.len() < MAX_PER_SESSION || own.contains_key(id) {
            own.insert(id.to_string(), now).is_none()
        } else {
            false
        })
    }

    /// How many subagents of each session were heard of within `ttl`; the others are forgotten.
    pub fn live_subagents(&self, now: i64, ttl: i64) -> BTreeMap<String, usize> {
        let mut all = self.subagents.0.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|_, own| {
            own.retain(|_, at| now - *at < ttl);
            !own.is_empty()
        });
        all.iter().map(|(h, own)| (h.clone(), own.len())).collect()
    }
}
