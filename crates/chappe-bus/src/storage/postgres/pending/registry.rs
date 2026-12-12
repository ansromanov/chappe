//! The registry area on PostgreSQL: not implemented yet (#126). Every method fails loudly.

use crate::registry::{Filter, NewSession, Session};
use crate::storage::postgres::{Postgres, PostgresTx, not_yet};
use crate::storage::registry::*;
use crate::store::{Agent, Result, TokenEntry};

macro_rules! pending {
    ($backend:ty) => {
        impl RegistryStore for $backend {
            fn session(&self, _handle: &str) -> Result<Option<Session>> {
                not_yet("registry", "session")
            }

            fn live_sessions(&self, _filter: Filter<'_>, _now: i64) -> Result<Vec<Session>> {
                not_yet("registry", "live_sessions")
            }

            fn purge_sessions(&self, _seen_before: i64, _silent_before: i64) -> Result<()> {
                not_yet("registry", "purge_sessions")
            }

            fn find_registered(
                &self,
                _agent: &Agent,
                _session_id: &str,
                _seen_after: i64,
            ) -> Result<Option<String>> {
                not_yet("registry", "find_registered")
            }

            fn insert_session(
                &self,
                _handle: &str,
                _agent: &Agent,
                _new: &NewSession,
                _steward: bool,
                _now: i64,
            ) -> Result<()> {
                not_yet("registry", "insert_session")
            }

            fn update_registered(
                &self,
                _handle: &str,
                _new: &NewSession,
                _steward: bool,
                _now: i64,
            ) -> Result<()> {
                not_yet("registry", "update_registered")
            }

            fn end_other_stewards(&self, _agent: &Agent, _keep: &str, _now: i64) -> Result<()> {
                not_yet("registry", "end_other_stewards")
            }

            fn live_steward_tools(&self) -> Result<Vec<String>> {
                not_yet("registry", "live_steward_tools")
            }

            fn end_stewards_of_tool(&self, _tool: &str, _now: i64) -> Result<()> {
                not_yet("registry", "end_stewards_of_tool")
            }

            fn rename_unless_by_hand(&self, _handle: &str, _name: &str) -> Result<()> {
                not_yet("registry", "rename_unless_by_hand")
            }

            fn move_place(
                &self,
                _handle: &str,
                _worktree: Option<&str>,
                _branch: Option<&str>,
            ) -> Result<bool> {
                not_yet("registry", "move_place")
            }

            fn touch(&self, _handle: &str, _now: i64) -> Result<()> {
                not_yet("registry", "touch")
            }

            fn end_session(&self, _handle: &str, _now: i64) -> Result<()> {
                not_yet("registry", "end_session")
            }

            fn stored_tokens(&self) -> Result<Vec<StoredToken>> {
                not_yet("registry", "stored_tokens")
            }

            fn replace_token(&self, _entry: &TokenEntry, _now: i64) -> Result<()> {
                not_yet("registry", "replace_token")
            }

            fn remove_token(&self, _name: &str, _now: i64) -> Result<()> {
                not_yet("registry", "remove_token")
            }

            fn token_owner(&self, _hash: &[u8; 32]) -> Result<Option<(String, Agent)>> {
                not_yet("registry", "token_owner")
            }

            fn touch_token(&self, _name: &str, _now: i64, _not_after: i64) -> Result<()> {
                not_yet("registry", "touch_token")
            }
        }
    };
}

pending!(Postgres);
pending!(PostgresTx<'_>);
