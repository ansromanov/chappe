//! [`RetentionStore`] over the fake's collections, for both the store and its transaction.

use super::stats::source;
use super::{Fake, FakeTx, State};
use crate::message::{FORGE, Kind, OWNER};
use crate::messaging::ApprovalState;
use crate::retention::PruneRow;
use crate::storage::RetentionStore;
use crate::store::Result;

const DAY: i64 = 86_400;

fn prune_rows(st: &State, before: i64, now: i64, below: i64, limit: usize) -> Vec<PruneRow> {
    let mut ids: Vec<i64> = st
        .messages
        .values()
        .filter(|m| m.created_at < before && m.id < below)
        .map(|m| m.id)
        .collect();
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids.truncate(limit);
    let top = ids.clone();
    // The asks that the answers in the batch answer come along, so a pair stays together.
    let asks: Vec<i64> = ids
        .iter()
        .filter_map(|id| st.messages.get(id).and_then(|m| m.answers))
        .collect();
    ids.extend(asks);
    ids.sort_unstable();
    ids.dedup();
    ids.iter()
        .filter_map(|id| st.messages.get(id))
        .map(|m| {
            let answered = st.messages.values().any(|a| a.answers == Some(m.id));
            let waiting_ask = m.kind.stored() == Kind::Ask.stored()
                && m.reply_by.is_none_or(|by| by >= now)
                && !answered;
            let pending_card = st
                .approvals
                .get(&m.id)
                .is_some_and(|a| a.state == ApprovalState::Pending && a.expires_at >= now);
            let undelivered = st
                .deliveries
                .iter()
                .any(|d| d.message_id == m.id && matches!(d.state, "queued" | "handed"));
            PruneRow {
                id: m.id,
                created_at: m.created_at,
                open: waiting_ask || pending_card || undelivered,
                pinned: st.messages.values().any(|x| {
                    (x.answers == Some(m.id) || x.reply_to == Some(m.id))
                        && ids.binary_search(&x.id).is_err()
                }),
                answers: m.answers,
                reply_to: m.reply_to,
                pulled: !top.contains(&m.id),
            }
        })
        .collect()
}

/// The same figures as the SQL backends fold: see `sqlite/retention.rs`.
fn prune_messages(st: &mut State, ids: &[i64], now: i64) -> usize {
    let tool = |st: &State, handle: &str| {
        st.sessions
            .get(handle)
            .map_or_else(|| "?".to_string(), |s| s.session.tool.clone())
    };
    for id in ids {
        let Some(m) = st.messages.get(id) else {
            continue;
        };
        let answered = st.messages.values().any(|a| a.answers == Some(m.id));
        let is_ask = m.kind.stored() == Kind::Ask.stored();
        let (from_tool, to_tool) = match m.to_handle.as_deref() {
            None => (String::new(), String::new()),
            Some(to) => (
                match m.sender.as_str() {
                    OWNER | FORGE => m.sender.clone(),
                    s => tool(st, s),
                },
                tool(st, to),
            ),
        };
        let key = (
            m.created_at / DAY,
            m.project.clone(),
            m.topic.clone(),
            m.kind.stored().to_string(),
            source(&m.sender).to_string(),
            from_tool,
            to_tool,
        );
        let expired = is_ask && !answered && m.reply_by.is_some_and(|by| by < now);
        let closed = st.ask_closed.contains_key(&m.id);
        let row = st.message_rollup.entry(key).or_default();
        row.n += 1;
        row.answered += i64::from(is_ask && answered);
        row.expired += i64::from(expired);
        row.closed += i64::from(closed);
        let delivered: Vec<i64> = st
            .deliveries
            .iter()
            .filter(|d| d.message_id == m.id && d.state == "delivered")
            .filter_map(|d| d.delivered_at)
            .collect();
        for at in delivered {
            let key = (at / DAY, "delivery", String::new(), at - m.created_at);
            *st.latency_rollup.entry(key).or_insert(0) += 1;
        }
        if let Some(ask) = m.answers.and_then(|a| st.messages.get(&a)) {
            let key = (
                m.created_at / DAY,
                "answer",
                ask.project.clone(),
                m.created_at - ask.created_at,
            );
            *st.latency_rollup.entry(key).or_insert(0) += 1;
        }
    }
    let mut gone = 0;
    for id in ids {
        st.deliveries.retain(|d| d.message_id != *id);
        st.threads.remove(id);
        st.approvals.remove(id);
        st.pull_offers.remove(id);
        st.steward_notices.retain(|n| n.5 != *id);
        st.ask_closed.remove(id);
        gone += usize::from(st.messages.remove(id).is_some());
    }
    gone
}

macro_rules! retention_over_state {
    ($ty:ty) => {
        impl RetentionStore for $ty {
            fn prune_rows(
                &self,
                before: i64,
                now: i64,
                below: i64,
                limit: usize,
            ) -> Result<Vec<PruneRow>> {
                Ok(self.with(|st| prune_rows(st, before, now, below, limit)))
            }
            fn prune_messages(&self, ids: &[i64], now: i64) -> Result<usize> {
                Ok(self.with(|st| prune_messages(st, ids, now)))
            }
        }
    };
}

retention_over_state!(Fake);
retention_over_state!(FakeTx);
