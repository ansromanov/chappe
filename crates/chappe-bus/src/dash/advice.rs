//! Advice on accounts, by a fixed rule over the fresh weekly limit readings; the limits are
//! those of `chappe review` (`review.week_full_percent`, `review.week_half_percent`).

use super::facts::{AccountView, LimitReading};

#[derive(Debug, PartialEq, Eq)]
pub struct Advice {
    pub from: String,
    pub to: String,
    /// Of the weekly limit of `to`, in percent.
    pub free: i64,
}

fn fresh_week(a: &AccountView) -> impl Iterator<Item = &LimitReading> {
    a.limits
        .iter()
        .filter(|l| l.window == "seven_day" && !l.stale)
}

/// For each account at `full` percent or more: the account of the same tool with the most
/// room, if it has used less than `room` percent.
pub fn account_advice(accounts: &[AccountView], full: i64, room: i64) -> Vec<Advice> {
    let readings: Vec<&LimitReading> = accounts.iter().flat_map(fresh_week).collect();
    readings
        .iter()
        .filter(|l| l.used_percent >= full)
        .filter_map(|l| {
            let other = readings
                .iter()
                .filter(|o| o.tool == l.tool && o.account != l.account && o.used_percent < room)
                .min_by_key(|o| o.used_percent)?;
            Some(Advice {
                from: l.account.clone(),
                to: other.account.clone(),
                free: 100 - other.used_percent,
            })
        })
        .collect()
}
