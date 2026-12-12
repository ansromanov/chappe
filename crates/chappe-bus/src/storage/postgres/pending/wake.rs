//! The wake area on PostgreSQL: not implemented yet (#126). Every method fails loudly.

use crate::storage::postgres::{Postgres, PostgresTx, not_yet};
use crate::storage::wake::*;
use crate::store::Result;

macro_rules! pending {
    ($backend:ty) => {
        impl WakeStore for $backend {
            fn host_seen(&self, _machine: &str, _now: i64) -> Result<()> {
                not_yet("wake", "host_seen")
            }

            fn host_last_poll(&self, _machine: &str) -> Result<Option<i64>> {
                not_yet("wake", "host_last_poll")
            }

            fn waiter(&self, _handle: &str) -> Result<Option<WaiterSeen>> {
                not_yet("wake", "waiter")
            }

            fn waiter_started(&self, _handle: &str, _now: i64) -> Result<()> {
                not_yet("wake", "waiter_started")
            }

            fn waiter_polled(&self, _handle: &str, _now: i64) -> Result<()> {
                not_yet("wake", "waiter_polled")
            }

            fn end_idle(&self, _handle: &str) -> Result<()> {
                not_yet("wake", "end_idle")
            }

            fn process_records(
                &self,
                _machine: &str,
                _tool: &str,
                _seen_after: i64,
            ) -> Result<Vec<ProcessRecord>> {
                not_yet("wake", "process_records")
            }

            fn set_process_gone(&self, _handle: &str, _at: Option<i64>) -> Result<()> {
                not_yet("wake", "set_process_gone")
            }

            fn open_wake(&self, _handle: &str) -> Result<Option<StoredWake>> {
                not_yet("wake", "open_wake")
            }

            fn wakes_since(&self, _handle: &str, _since: i64) -> Result<i64> {
                not_yet("wake", "wakes_since")
            }

            fn add_wake(
                &self,
                _handle: &str,
                _state: WakeState,
                _note: Option<&str>,
                _now: i64,
            ) -> Result<()> {
                not_yet("wake", "add_wake")
            }

            fn stale_wakes(&self, _created_by: i64) -> Result<Vec<StoredWake>> {
                not_yet("wake", "stale_wakes")
            }

            fn due_wakes(
                &self,
                _machine: &str,
                _now: i64,
                _limit: usize,
            ) -> Result<Vec<StoredWake>> {
                not_yet("wake", "due_wakes")
            }

            fn wake(&self, _id: i64) -> Result<Option<StoredWake>> {
                not_yet("wake", "wake")
            }

            fn update_wake(&self, _id: i64, _update: WakeUpdate<'_>) -> Result<()> {
                not_yet("wake", "update_wake")
            }

            fn log_wake(&self, _machine: &str, _outcome: &str, _now: i64) -> Result<()> {
                not_yet("wake", "log_wake")
            }
        }
    };
}

pending!(Postgres);
pending!(PostgresTx<'_>);
