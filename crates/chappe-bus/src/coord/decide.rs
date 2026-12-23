//! The decisions of leases, as a plain function.

use crate::storage::{BusLease, LeaseWait, Mode, Quiet};

/// What becomes of a request for a lease.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Grant,
    /// Another session holds it in a way that excludes this request.
    Held(BusLease),
    /// A session queued for it earlier goes first.
    Behind(String),
    /// A quiet request on the machine: no new exclusive lease but the asker's.
    Quiet(Quiet),
}

/// Whether `holder` gets `mode` now. `leases` are those of the resource, `ahead` the waits
/// queued for it before this request, `quiet` the quiet in force on it. A session that holds
/// the resource already changes its lease past the queue.
pub(crate) fn decide(
    holder: &str,
    mode: Mode,
    now: i64,
    leases: &[BusLease],
    ahead: &[LeaseWait],
    quiet: Option<&Quiet>,
) -> Decision {
    let excludes = |other: Mode| mode == Mode::Exclusive || other == Mode::Exclusive;
    let others = leases
        .iter()
        .filter(|l| l.holder != holder && l.until > now);
    if let Some(l) = others.clone().find(|l| excludes(l.mode)) {
        return Decision::Held(l.clone());
    }
    if let Some(q) = quiet.filter(|q| mode == Mode::Exclusive && q.asker != holder) {
        return Decision::Quiet(q.clone());
    }
    let holds = leases.iter().any(|l| l.holder == holder && l.until > now);
    match ahead
        .iter()
        .find(|w| w.holder != holder && excludes(w.mode))
    {
        Some(w) if !holds => Decision::Behind(w.holder.clone()),
        _ => Decision::Grant,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: i64 = 1_000;

    fn lease(holder: &str, mode: Mode) -> BusLease {
        BusLease {
            scope: "demo".into(),
            resource: "ci".into(),
            holder: holder.into(),
            mode,
            since: T0,
            until: T0 + 10,
        }
    }

    #[test]
    fn shared_leases_go_together_and_an_exclusive_one_only_alone() {
        let used = [lease("a", Mode::Use)];
        let d = |who, mode, now| decide(who, mode, now, &used, &[], None);
        assert_eq!(d("b", Mode::Use, T0), Decision::Grant);
        assert_eq!(d("b", Mode::Exclusive, T0), Decision::Held(used[0].clone()));
        // The holder itself upgrades when alone; an expired lease is not in the way.
        assert_eq!(d("a", Mode::Exclusive, T0), Decision::Grant);
        assert_eq!(d("b", Mode::Exclusive, T0 + 10), Decision::Grant);
    }

    #[test]
    fn a_queued_exclusive_request_is_not_passed() {
        let ahead = [LeaseWait {
            scope: "demo".into(),
            resource: "ci".into(),
            holder: "w".into(),
            mode: Mode::Exclusive,
            secs: 60,
            since: T0,
            give_up: T0 + 100,
        }];
        let used = [lease("a", Mode::Use)];
        assert_eq!(
            decide("b", Mode::Use, T0, &used, &ahead, None),
            Decision::Behind("w".into())
        );
        assert_eq!(
            decide("a", Mode::Use, T0, &used, &ahead, None),
            Decision::Grant
        );
    }
}
