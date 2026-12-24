//! The steps of what the bus knows about a session's process (#306, #329).

use super::Migration;

pub(super) const WAKE_BLOCKED: Migration = Migration {
    sqlite: "
    -- Why a session cannot be woken: set by a wake that failed for good, cleared when the
    -- session registers again (#306).
    ALTER TABLE sessions ADD COLUMN wake_blocked TEXT;
",
    postgres: "
    ALTER TABLE sessions ADD COLUMN wake_blocked TEXT;
",
};

pub(super) const ALIVE_AT: Migration = Migration {
    sqlite: "
    -- When the host daemon last saw a live process of the session (#329): such a session is
    -- not gone for silence.
    ALTER TABLE sessions ADD COLUMN alive_at INTEGER;
",
    postgres: "
    ALTER TABLE sessions ADD COLUMN alive_at BIGINT;
",
};
