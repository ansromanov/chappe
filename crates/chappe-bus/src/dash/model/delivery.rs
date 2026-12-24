//! How delivery went: shares in time, answers, wakes, why messages did not arrive.

use std::collections::BTreeMap;

use super::{DAY, DashMessage, Facts, PairCount, Thresholds, pairs, undelivered};
use crate::messaging::percentile;

/// Why messages did not arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    HostSilent,
    SessionEnded,
    Waiting,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Delivery {
    /// Of the messages queued for a session, the percentage read within the target.
    pub in_time: Option<i64>,
    pub asks: usize,
    pub answered: usize,
    pub median: Option<i64>,
    pub p90: Option<i64>,
    pub woken: i64,
    pub wake_tries: i64,
    /// Wakes the machine could not try at all.
    pub unsupported: i64,
    /// UTC day number, percentage in time, messages through chappe.
    pub days: Vec<(i64, Option<i64>, usize)>,
    pub why: Vec<(Reason, usize)>,
    pub pairs: Vec<PairCount>,
}

/// The percentage, rounded to the nearest whole; `None` of nothing.
pub fn percent(part: i64, whole: i64) -> Option<i64> {
    (whole > 0).then(|| (part * 100 + whole / 2) / whole)
}

/// How delivery went in the statistics window.
pub fn delivery(f: &Facts, th: &Thresholds) -> Delivery {
    let start = th.window_start(f.now);
    let messages: Vec<&DashMessage> = f
        .messages
        .iter()
        .filter(|m| m.created_at >= start)
        .collect();
    // A message younger than the target cannot be late yet.
    let judged = |m: &&&DashMessage| m.deliveries > 0 && f.now - m.created_at >= th.delivery_target;
    let in_time = |m: &&&DashMessage| {
        m.delivered_at
            .is_some_and(|at| at - m.created_at <= th.delivery_target)
    };
    let share = |set: &[&DashMessage]| {
        let all = set.iter().filter(judged).count() as i64;
        percent(
            set.iter().filter(judged).filter(in_time).count() as i64,
            all,
        )
    };
    let mut by_day: BTreeMap<i64, Vec<&DashMessage>> = BTreeMap::new();
    for day in start.div_euclid(DAY)..=f.now.div_euclid(DAY) {
        by_day.insert(day, Vec::new());
    }
    for m in &messages {
        by_day
            .entry(m.created_at.div_euclid(DAY))
            .or_default()
            .push(m);
    }
    let mut times: Vec<i64> = messages
        .iter()
        .filter(|m| m.kind == "ask")
        .filter_map(|m| Some((m.answered_at? - m.created_at).max(0)))
        .collect();
    times.sort_unstable();
    let mut why: BTreeMap<Reason, usize> = BTreeMap::new();
    for m in messages
        .iter()
        .filter(|m| undelivered(m, f.now, th.stuck_after))
    {
        let session = f
            .sessions
            .iter()
            .find(|s| Some(&s.handle) == m.to_handle.as_ref());
        let reason = match session {
            Some(s) if f.silent(&s.machine, th).is_some() => Reason::HostSilent,
            Some(s) if !s.ended(f.now) => Reason::Waiting,
            Some(_) => Reason::SessionEnded,
            // The list of sessions holds only those that have not ended.
            None if m.to_handle.is_some() => Reason::SessionEnded,
            None => Reason::Waiting,
        };
        *why.entry(reason).or_default() += 1;
    }
    let outcome = |o: &str| {
        f.wakes
            .iter()
            .filter(|w| w.outcome == o)
            .map(|w| w.count)
            .sum::<i64>()
    };
    let (woken, failed) = (outcome("woken"), outcome("failed"));
    Delivery {
        in_time: share(&messages),
        asks: messages.iter().filter(|m| m.kind == "ask").count(),
        answered: times.len(),
        median: percentile(&times, 50),
        p90: percentile(&times, 90),
        woken,
        wake_tries: woken + failed,
        unsupported: outcome("unsupported"),
        days: by_day
            .into_iter()
            .map(|(d, set)| (d, share(&set), set.len()))
            .collect(),
        why: why.into_iter().collect(),
        pairs: pairs(f, &messages),
    }
}
