//! The step of the repository files (#313).

use super::Migration;

pub(super) const FILES: Migration = Migration {
    sqlite: "
    -- The `.chappe.yaml` of the repositories, as read from the default branch (#313).
    CREATE TABLE repo_files (
        forge TEXT NOT NULL, repo TEXT NOT NULL, file TEXT NOT NULL,
        good TEXT, error TEXT, at INTEGER NOT NULL,
        PRIMARY KEY (forge, repo)
    ) STRICT;
",
    postgres: "
    -- The `.chappe.yaml` of the repositories, as read from the default branch (#313).
    CREATE TABLE repo_files (
        forge TEXT NOT NULL, repo TEXT NOT NULL, file TEXT NOT NULL,
        good TEXT, error TEXT, at BIGINT NOT NULL,
        PRIMARY KEY (forge, repo)
    );
",
};
