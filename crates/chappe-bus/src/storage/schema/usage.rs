//! The step of the usage statistics (#309): numbers only.

use super::Migration;

pub(super) const COUNTERS: Migration = Migration {
    sqlite: "
    -- Usage of the sessions, numbers only (#309): counters per hour, daily after 30 days.
    CREATE TABLE usage_counts (
        machine TEXT NOT NULL, tool TEXT NOT NULL, session TEXT NOT NULL,
        subagent TEXT NOT NULL, model TEXT NOT NULL, at INTEGER NOT NULL,
        account TEXT NOT NULL, project TEXT NOT NULL, handle TEXT NOT NULL,
        input INTEGER NOT NULL, cache_read INTEGER NOT NULL, cache_write INTEGER NOT NULL,
        output INTEGER NOT NULL, calls INTEGER NOT NULL, direct INTEGER NOT NULL,
        PRIMARY KEY (machine, tool, session, subagent, model, at)
    ) STRICT;
    CREATE INDEX usage_counts_by_time ON usage_counts (at);
    CREATE TABLE usage_bus (
        machine TEXT NOT NULL, tool TEXT NOT NULL, session TEXT NOT NULL,
        project TEXT NOT NULL, handle TEXT NOT NULL, at INTEGER NOT NULL, n INTEGER NOT NULL,
        PRIMARY KEY (machine, tool, session, at)
    ) STRICT;
    CREATE TABLE usage_limits (
        account TEXT NOT NULL, tool TEXT NOT NULL, win TEXT NOT NULL, at INTEGER NOT NULL,
        used_permille INTEGER NOT NULL, resets_at INTEGER NOT NULL,
        observed_at INTEGER NOT NULL,
        PRIMARY KEY (account, tool, win, at)
    ) STRICT;
    CREATE TABLE usage_accounts (
        account TEXT NOT NULL, tool TEXT NOT NULL, plan TEXT NOT NULL, seen_at INTEGER NOT NULL,
        PRIMARY KEY (account, tool)
    ) STRICT;
    CREATE TABLE usage_formats (
        machine TEXT NOT NULL, tool TEXT NOT NULL, version TEXT NOT NULL,
        seen_at INTEGER NOT NULL,
        PRIMARY KEY (machine, tool, version)
    ) STRICT;
    CREATE TABLE usage_salt (one INTEGER PRIMARY KEY, salt TEXT NOT NULL) STRICT;
",
    postgres: "
    -- Usage of the sessions, numbers only (#309): counters per hour, daily after 30 days.
    CREATE TABLE usage_counts (
        machine TEXT NOT NULL, tool TEXT NOT NULL, session TEXT NOT NULL,
        subagent TEXT NOT NULL, model TEXT NOT NULL, at BIGINT NOT NULL,
        account TEXT NOT NULL, project TEXT NOT NULL, handle TEXT NOT NULL,
        input BIGINT NOT NULL, cache_read BIGINT NOT NULL, cache_write BIGINT NOT NULL,
        output BIGINT NOT NULL, calls BIGINT NOT NULL, direct BIGINT NOT NULL,
        PRIMARY KEY (machine, tool, session, subagent, model, at)
    );
    CREATE INDEX usage_counts_by_time ON usage_counts (at);
    CREATE TABLE usage_bus (
        machine TEXT NOT NULL, tool TEXT NOT NULL, session TEXT NOT NULL,
        project TEXT NOT NULL, handle TEXT NOT NULL, at BIGINT NOT NULL, n BIGINT NOT NULL,
        PRIMARY KEY (machine, tool, session, at)
    );
    CREATE TABLE usage_limits (
        account TEXT NOT NULL, tool TEXT NOT NULL, win TEXT NOT NULL, at BIGINT NOT NULL,
        used_permille BIGINT NOT NULL, resets_at BIGINT NOT NULL,
        observed_at BIGINT NOT NULL,
        PRIMARY KEY (account, tool, win, at)
    );
    CREATE TABLE usage_accounts (
        account TEXT NOT NULL, tool TEXT NOT NULL, plan TEXT NOT NULL, seen_at BIGINT NOT NULL,
        PRIMARY KEY (account, tool)
    );
    CREATE TABLE usage_formats (
        machine TEXT NOT NULL, tool TEXT NOT NULL, version TEXT NOT NULL,
        seen_at BIGINT NOT NULL,
        PRIMARY KEY (machine, tool, version)
    );
    CREATE TABLE usage_salt (one BIGINT PRIMARY KEY, salt TEXT NOT NULL);
",
};

/// Cache writes kept for an hour and messages inside a session are parts of two counters.
pub(super) const PARTS: Migration = Migration {
    sqlite: "
    ALTER TABLE usage_counts ADD COLUMN cache_write_1h INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE usage_counts ADD COLUMN direct_sub INTEGER NOT NULL DEFAULT 0;
",
    postgres: "
    ALTER TABLE usage_counts ADD COLUMN cache_write_1h BIGINT NOT NULL DEFAULT 0;
    ALTER TABLE usage_counts ADD COLUMN direct_sub BIGINT NOT NULL DEFAULT 0;
",
};
