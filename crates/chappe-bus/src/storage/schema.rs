//! The schema of both backends: one list of steps, each with its SQLite DDL and its
//! PostgreSQL DDL side by side (ADR 0004, decision 7).

mod postgres;
mod repos;
mod usage;

/// One step of the schema. Both fields are required, so a step cannot be added for one
/// backend only.
pub(crate) struct Migration {
    /// SQLite DDL. `PRAGMA user_version` records how many steps have been applied.
    pub sqlite: &'static str,
    /// PostgreSQL DDL. The one-row `schema_version` table records how many steps have
    /// been applied.
    pub postgres: &'static str,
}

/// The PostgreSQL side of the steps that shipped before the PostgreSQL backend existed.
/// A PostgreSQL database never was at those versions: the last of them creates its whole
/// schema at once ([`postgres::BASELINE`]). Every step after it carries real DDL for both.
const BEFORE_POSTGRES: &str = "";

/// Each entry moves the schema one version up. Never edit an entry that has shipped: add
/// one, with both its SQLite and its PostgreSQL DDL.
pub(crate) const MIGRATIONS: &[Migration] = &[
    Migration {
        sqlite: "
    CREATE TABLE rooms (name TEXT PRIMARY KEY) STRICT;

    CREATE TABLE messages (
        id INTEGER PRIMARY KEY,
        room TEXT NOT NULL REFERENCES rooms(name),
        topic TEXT NOT NULL,
        sender TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('announce', 'ask', 'answer', 'notice', 'owner')),
        text TEXT NOT NULL,
        created_at INTEGER NOT NULL
    ) STRICT;
    CREATE INDEX messages_by_room ON messages (room, id);

    CREATE TABLE tokens (
        name TEXT PRIMARY KEY,
        machine TEXT NOT NULL,
        tool TEXT NOT NULL,
        token_hash BLOB NOT NULL UNIQUE,
        created_at INTEGER NOT NULL,
        last_used_at INTEGER
    ) STRICT;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    CREATE TABLE sessions (
        handle TEXT PRIMARY KEY,
        machine TEXT NOT NULL,
        tool TEXT NOT NULL,
        roles TEXT NOT NULL,
        project TEXT NOT NULL,
        issue TEXT,
        branch TEXT,
        worktree TEXT,
        session_id TEXT,
        transcript TEXT,
        registered_at INTEGER NOT NULL,
        last_seen INTEGER NOT NULL,
        left_at INTEGER
    ) STRICT;
    CREATE INDEX sessions_by_project ON sessions (project, last_seen);
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- Rooms become projects, and a message belongs to a topic of a project.
    ALTER TABLE rooms RENAME TO projects;
    ALTER TABLE messages RENAME COLUMN room TO project;
    DROP INDEX messages_by_room;
    CREATE INDEX messages_by_topic ON messages (project, topic, id);
    CREATE TABLE topics (
        project TEXT NOT NULL REFERENCES projects(name),
        name TEXT NOT NULL,
        about TEXT,
        created_by TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        PRIMARY KEY (project, name)
    ) STRICT;
    -- Every project has a general topic that is always there.
    INSERT INTO topics (project, name, about, created_by, created_at)
        SELECT name, 'general', 'Project-wide topic, open to everyone', 'system', 0 FROM projects;
    -- Free-text topics of the first versions fold into general; the old topic
    -- stays readable as a prefix of the text.
    UPDATE messages SET text = '[' || topic || '] ' || text, topic = 'general';
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- Messages of agents: who they are for, the answer to an ask, the delivery
    -- to each receiving session, and what the rules turned away.
    ALTER TABLE messages ADD COLUMN target TEXT;
    ALTER TABLE messages ADD COLUMN to_handle TEXT;
    ALTER TABLE messages ADD COLUMN reply_by INTEGER;
    ALTER TABLE messages ADD COLUMN answers INTEGER REFERENCES messages(id);
    ALTER TABLE messages ADD COLUMN from_project TEXT;
    CREATE UNIQUE INDEX one_answer_per_ask ON messages (answers) WHERE answers IS NOT NULL;
    CREATE INDEX messages_by_sender ON messages (sender, created_at);
    CREATE TABLE deliveries (
        message_id INTEGER NOT NULL REFERENCES messages(id),
        handle TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('queued', 'delivered', 'expired')),
        delivered_at INTEGER,
        PRIMARY KEY (message_id, handle)
    ) STRICT;
    CREATE INDEX deliveries_by_handle ON deliveries (handle, state);
    CREATE TABLE rejections (
        id INTEGER PRIMARY KEY,
        at INTEGER NOT NULL,
        sender TEXT NOT NULL,
        project TEXT NOT NULL,
        kind TEXT NOT NULL,
        reason TEXT NOT NULL
    ) STRICT;
    CREATE INDEX rejections_by_time ON rejections (project, at);
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- Waking idle sessions: only an ask wakes (an answer when the ask said --wait).
    ALTER TABLE messages ADD COLUMN wait INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE wakes (
        id INTEGER PRIMARY KEY,
        handle TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        not_before INTEGER NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('pending', 'claimed', 'done', 'expired')),
        attempts INTEGER NOT NULL DEFAULT 0,
        note TEXT
    ) STRICT;
    CREATE INDEX wakes_by_handle ON wakes (handle, created_at);
    -- What the service tells a session itself, for example that an ask was not delivered.
    CREATE TABLE notes (
        id INTEGER PRIMARY KEY,
        handle TEXT NOT NULL,
        text TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        delivered_at INTEGER
    ) STRICT;
    CREATE INDEX notes_by_handle ON notes (handle, delivered_at);
    -- When the host daemon of a machine last asked for work: without one, nothing wakes.
    CREATE TABLE hosts (machine TEXT PRIMARY KEY, last_poll INTEGER NOT NULL) STRICT;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- The name the tool shows for a session (\"Graphics and sound\"), next to the handle.
    -- A message keeps the name its sender had when it was sent.
    ALTER TABLE sessions ADD COLUMN name TEXT;
    ALTER TABLE messages ADD COLUMN sender_name TEXT;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- Events from Gitea (webhooks): leases on shared resources, merged pull
    -- requests and claimed issues (counted, not posted), the state of main.
    CREATE TABLE gitea_deliveries (id TEXT PRIMARY KEY, at INTEGER NOT NULL) STRICT;
    CREATE TABLE leases (
        repo TEXT NOT NULL,
        issue INTEGER NOT NULL,
        comment_id INTEGER NOT NULL,
        title TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('using', 'exclusive', 'released')),
        agent TEXT NOT NULL,
        action TEXT,
        result TEXT,
        starts INTEGER,
        until INTEGER NOT NULL,
        created_at INTEGER NOT NULL,
        PRIMARY KEY (repo, comment_id)
    ) STRICT;
    CREATE INDEX leases_by_issue ON leases (repo, issue, agent, comment_id);
    CREATE TABLE activity (
        kind TEXT NOT NULL CHECK (kind IN ('merged', 'claimed')),
        repo TEXT NOT NULL,
        ref TEXT NOT NULL,
        project TEXT NOT NULL,
        at INTEGER NOT NULL,
        PRIMARY KEY (kind, repo, ref)
    ) STRICT;
    CREATE INDEX activity_by_time ON activity (project, at);
    CREATE TABLE main_state (
        repo TEXT NOT NULL,
        workflow TEXT NOT NULL,
        red INTEGER NOT NULL,
        since INTEGER NOT NULL,
        PRIMARY KEY (repo, workflow)
    ) STRICT;
    CREATE TABLE digests (project TEXT NOT NULL, day INTEGER NOT NULL, PRIMARY KEY (project, day)) STRICT;
    -- Every project has a topic where the lines from Gitea are written.
    INSERT OR IGNORE INTO topics (project, name, about, created_by, created_at)
        SELECT name, 'events', 'Gitea events: leases, red main, releases, daily summary', 'system', 0 FROM projects;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- An ask whose time ran out without an answer is closed once, and its sender told once.
    CREATE TABLE ask_closed (message_id INTEGER PRIMARY KEY, at INTEGER NOT NULL) STRICT;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- Issue claims from Gitea (`agent-lock` comments): which issue a branch or a
    -- worktree works on, so that the board can say it without the agent repeating it.
    CREATE TABLE claims (
        repo TEXT NOT NULL,
        issue INTEGER NOT NULL,
        comment_id INTEGER NOT NULL,
        title TEXT NOT NULL,
        agent TEXT,
        worktree TEXT,
        branch TEXT,
        state TEXT NOT NULL CHECK (state IN ('claimed', 'released', 'merged')),
        at INTEGER NOT NULL,
        PRIMARY KEY (repo, comment_id)
    ) STRICT;
    CREATE INDEX claims_by_branch ON claims (branch);
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- When the host daemon of the session's machine last found no process for it. A
    -- session silent for two hours with this set is gone (it never receives a question
    -- addressed to a role or a project); any signal from the session clears it.
    ALTER TABLE sessions ADD COLUMN process_gone_at INTEGER;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- The webhooks come from Gitea, GitHub or GitLab: the names say so.
    ALTER TABLE gitea_deliveries RENAME TO forge_deliveries;
    UPDATE messages SET sender = 'forge' WHERE sender = 'gitea';
    UPDATE topics SET about = 'Forge events: leases, red main, releases, daily summary'
        WHERE name = 'events' AND about = 'Gitea events: leases, red main, releases, daily summary';
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- Stewards: bots that follow pull requests (a tool listed in CHAPPE_STEWARD_TOOLS).
    -- The flag is set only at registration, by the service; an older session that
    -- merely has a role named steward stays an ordinary one.
    ALTER TABLE sessions ADD COLUMN steward INTEGER NOT NULL DEFAULT 0;
    -- A steward's budget: one notice per pull request, head commit and reason, per bot.
    CREATE TABLE steward_notices (
        agent TEXT NOT NULL,
        pull TEXT NOT NULL,
        head TEXT NOT NULL,
        reason TEXT NOT NULL,
        message_id INTEGER NOT NULL REFERENCES messages(id),
        at INTEGER NOT NULL,
        PRIMARY KEY (agent, pull, head, reason)
    ) STRICT;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- The hourly ceiling of a steward counts its notices of the last hour.
    CREATE INDEX steward_notices_by_time ON steward_notices (agent, at);
    -- Keys name a pull request in lowercase now, as the forges compare them.
    UPDATE OR IGNORE steward_notices SET pull = lower(pull);
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- The waiter of a session (an asyncRewake hook of Claude Code): when it started,
    -- that is when the session's turn ended, and when it last asked. The session is
    -- idle while no checkpoint has moved last_seen past idle_since.
    ALTER TABLE sessions ADD COLUMN idle_since INTEGER;
    ALTER TABLE sessions ADD COLUMN waiter_seen INTEGER;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- Two-step delivery of the waiter: a message handed to the hook is `handed` until
    -- the hook has printed it and says so; after a lease it returns to `queued`.
    CREATE TABLE deliveries_new (
        message_id INTEGER NOT NULL REFERENCES messages(id),
        handle TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('queued', 'handed', 'delivered', 'expired')),
        delivered_at INTEGER,
        handed_at INTEGER,
        PRIMARY KEY (message_id, handle)
    ) STRICT;
    INSERT INTO deliveries_new (message_id, handle, state, delivered_at)
        SELECT message_id, handle, state, delivered_at FROM deliveries;
    DROP TABLE deliveries;
    ALTER TABLE deliveries_new RENAME TO deliveries;
    CREATE INDEX deliveries_by_handle ON deliveries (handle, state);
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- What a live session is doing now (see activity.rs): the latest record only.
    ALTER TABLE sessions ADD COLUMN activity_tool TEXT;
    ALTER TABLE sessions ADD COLUMN activity_command TEXT;
    ALTER TABLE sessions ADD COLUMN activity_files TEXT;
    ALTER TABLE sessions ADD COLUMN activity_at INTEGER;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- Two sessions editing one path of one repository (see collision.rs): the repository of a
    -- session's paths, and when a pair was last told about a path.
    ALTER TABLE sessions ADD COLUMN activity_repo TEXT;
    ALTER TABLE sessions ADD COLUMN activity_root TEXT;
    CREATE TABLE collisions (
        repo TEXT NOT NULL,
        path TEXT NOT NULL,
        a TEXT NOT NULL,
        b TEXT NOT NULL,
        at INTEGER NOT NULL,
        PRIMARY KEY (repo, path, a, b)
    ) STRICT;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- A name given by hand is not replaced by the title the tool shows for the session.
    ALTER TABLE sessions ADD COLUMN name_by_hand INTEGER NOT NULL DEFAULT 0;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- How far the owner has read each topic (one owner, so one mark per topic).
    CREATE TABLE owner_reads (
        project TEXT NOT NULL,
        topic TEXT NOT NULL,
        last_id INTEGER NOT NULL,
        PRIMARY KEY (project, topic)
    ) STRICT;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- The conditions on the owner's notification list that the owner has seen.
    CREATE TABLE owner_seen (key TEXT PRIMARY KEY, at INTEGER NOT NULL) STRICT;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- Threads: a reply points at the first message of its thread; a thread is open unless it has
    -- a row here saying it is closed or archived.
    ALTER TABLE messages ADD COLUMN reply_to INTEGER REFERENCES messages(id);
    CREATE INDEX messages_by_reply ON messages (reply_to) WHERE reply_to IS NOT NULL;
    CREATE TABLE threads (
        root_id INTEGER PRIMARY KEY REFERENCES messages(id),
        state TEXT NOT NULL CHECK (state IN ('closed', 'archived')),
        at INTEGER NOT NULL
    ) STRICT;
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- Approval requests of agents: the card is a message (id = message id); the decision is here.
    CREATE TABLE approvals (
        id INTEGER PRIMARY KEY REFERENCES messages(id),
        handle TEXT NOT NULL,
        project TEXT NOT NULL,
        action TEXT NOT NULL,
        target TEXT NOT NULL,
        ref TEXT,
        state TEXT NOT NULL DEFAULT 'pending' CHECK (state IN ('pending', 'approved', 'denied', 'expired')),
        created_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        decided_at INTEGER
    ) STRICT;
    CREATE INDEX approvals_by_handle ON approvals (handle, created_at);
",
        postgres: BEFORE_POSTGRES,
    },
    Migration {
        sqlite: "
    -- What the /stats page shows and nothing else stored: how a webhook ended, and which machine
    -- reported a wake. Pruned after thirty days (see stats.rs).
    CREATE TABLE webhook_log (
        at INTEGER NOT NULL,
        forge TEXT NOT NULL,
        repo TEXT NOT NULL,
        event TEXT NOT NULL,
        outcome TEXT NOT NULL
    ) STRICT;
    CREATE INDEX webhook_log_by_time ON webhook_log (at);
    CREATE TABLE wake_log (
        at INTEGER NOT NULL,
        machine TEXT NOT NULL,
        outcome TEXT NOT NULL
    ) STRICT;
    CREATE INDEX wake_log_by_time ON wake_log (at);
",
        postgres: postgres::BASELINE,
    },
    Migration {
        sqlite: "
    -- The last report of the host daemon of each machine about its own setup (ADR 0005):
    -- checked, bounded JSON with no token and no path of a secret.
    CREATE TABLE host_report (
        machine TEXT PRIMARY KEY,
        reported_at INTEGER NOT NULL,
        body TEXT NOT NULL
    ) STRICT;
",
        postgres: "
    CREATE TABLE host_report (
        machine TEXT PRIMARY KEY,
        reported_at BIGINT NOT NULL,
        body TEXT NOT NULL
    );
",
    },
    Migration {
        sqlite: "
    -- The task board (ADR 0002): a cache of the facts of issues and pull requests that signed
    -- webhooks carried, never a record of chappe's own. Lists are one name per line; `closes`
    -- is the issue numbers a pull request closes, comma-separated.
    CREATE TABLE tasks (
        forge TEXT NOT NULL,
        repo TEXT NOT NULL,
        number INTEGER NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('issue', 'pull')),
        title TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('open', 'closed', 'merged')),
        assignees TEXT NOT NULL,
        labels TEXT NOT NULL,
        closes TEXT NOT NULL,
        first_seen INTEGER NOT NULL,
        updated_at INTEGER NOT NULL,
        PRIMARY KEY (forge, repo, number, kind)
    ) STRICT;
",
        postgres: "
    CREATE TABLE tasks (
        forge TEXT NOT NULL,
        repo TEXT NOT NULL,
        number BIGINT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('issue', 'pull')),
        title TEXT NOT NULL,
        state TEXT NOT NULL CHECK (state IN ('open', 'closed', 'merged')),
        assignees TEXT NOT NULL,
        labels TEXT NOT NULL,
        closes TEXT NOT NULL,
        first_seen BIGINT NOT NULL,
        updated_at BIGINT NOT NULL,
        PRIMARY KEY (forge, repo, number, kind)
    );
",
    },
    Migration {
        sqlite: "
    -- A steward's notice offered to the project's developers, because nobody works on its
    -- branch: the text the owner gets if nobody takes it in time, the session that took it
    -- (the first: taking and falling back are conditional updates of this one row), and when
    -- the owner got it.
    CREATE TABLE pull_offers (
        message_id INTEGER PRIMARY KEY REFERENCES messages(id),
        agent TEXT NOT NULL,
        pull TEXT NOT NULL,
        head TEXT NOT NULL,
        reason TEXT NOT NULL,
        project TEXT NOT NULL,
        topic TEXT NOT NULL,
        sender TEXT NOT NULL,
        text TEXT NOT NULL,
        at INTEGER NOT NULL,
        taken_by TEXT,
        taken_at INTEGER,
        fell_back_at INTEGER,
        UNIQUE (agent, pull, head, reason)
    ) STRICT;
    CREATE INDEX pull_offers_by_pull ON pull_offers (pull);
",
        postgres: "
    CREATE TABLE pull_offers (
        message_id BIGINT PRIMARY KEY REFERENCES messages(id),
        agent TEXT NOT NULL,
        pull TEXT NOT NULL,
        head TEXT NOT NULL,
        reason TEXT NOT NULL,
        project TEXT NOT NULL,
        topic TEXT NOT NULL,
        sender TEXT NOT NULL,
        text TEXT NOT NULL,
        at BIGINT NOT NULL,
        taken_by TEXT,
        taken_at BIGINT,
        fell_back_at BIGINT,
        UNIQUE (agent, pull, head, reason)
    );
    CREATE INDEX pull_offers_by_pull ON pull_offers (pull);
",
    },
    Migration {
        sqlite: "
    -- What the forge's webhooks say about the pull request of a branch, for the dormant claim
    -- (`dormant.rs`): whether it is open and whether the last run of its branch passed.
    CREATE TABLE branch_pulls (
        project TEXT NOT NULL,
        branch TEXT NOT NULL,
        open INTEGER NOT NULL,
        green INTEGER NOT NULL,
        at INTEGER NOT NULL,
        PRIMARY KEY (project, branch)
    ) STRICT;
",
        postgres: "
    CREATE TABLE branch_pulls (
        project TEXT NOT NULL,
        branch TEXT NOT NULL,
        open BIGINT NOT NULL,
        green BIGINT NOT NULL,
        at BIGINT NOT NULL,
        PRIMARY KEY (project, branch)
    );
",
    },
    Migration {
        sqlite: "
    -- The pairs of sessions introduced after a merge into the default branch (see
    -- messaging/introduce.rs), once per merged head. The pair is in order, as in collisions.
    CREATE TABLE introductions (
        a TEXT NOT NULL,
        b TEXT NOT NULL,
        head TEXT NOT NULL,
        at INTEGER NOT NULL,
        PRIMARY KEY (a, b, head)
    ) STRICT;
",
        postgres: "
    CREATE TABLE introductions (
        a TEXT NOT NULL,
        b TEXT NOT NULL,
        head TEXT NOT NULL,
        at BIGINT NOT NULL,
        PRIMARY KEY (a, b, head)
    );
",
    },
    Migration {
        sqlite: "
    -- What the stats count of the messages that retention deleted (retention.rs): per UTC day,
    -- project, topic, kind, source and, for a direct message, the tools of its sender and
    -- recipient; and the seconds of each delivery and answer, counted, by the day it happened.
    CREATE TABLE message_rollup (
        day INTEGER NOT NULL,
        project TEXT NOT NULL,
        topic TEXT NOT NULL,
        kind TEXT NOT NULL,
        source TEXT NOT NULL,
        from_tool TEXT NOT NULL,
        to_tool TEXT NOT NULL,
        n INTEGER NOT NULL,
        answered INTEGER NOT NULL,
        expired INTEGER NOT NULL,
        closed INTEGER NOT NULL,
        PRIMARY KEY (day, project, topic, kind, source, from_tool, to_tool)
    ) STRICT;
    CREATE TABLE latency_rollup (
        day INTEGER NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('delivery', 'answer')),
        project TEXT NOT NULL,
        secs INTEGER NOT NULL,
        n INTEGER NOT NULL,
        PRIMARY KEY (day, kind, project, secs)
    ) STRICT;
",
        postgres: "
    CREATE TABLE message_rollup (
        day BIGINT NOT NULL,
        project TEXT NOT NULL,
        topic TEXT NOT NULL,
        kind TEXT NOT NULL,
        source TEXT NOT NULL,
        from_tool TEXT NOT NULL,
        to_tool TEXT NOT NULL,
        n BIGINT NOT NULL,
        answered BIGINT NOT NULL,
        expired BIGINT NOT NULL,
        closed BIGINT NOT NULL,
        PRIMARY KEY (day, project, topic, kind, source, from_tool, to_tool)
    );
    CREATE TABLE latency_rollup (
        day BIGINT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('delivery', 'answer')),
        project TEXT NOT NULL,
        secs BIGINT NOT NULL,
        n BIGINT NOT NULL,
        PRIMARY KEY (day, kind, project, secs)
    );
",
    },
    Migration {
        sqlite: "
    -- Roles and project set by hand survive hook registration.
    ALTER TABLE sessions ADD COLUMN roles_by_hand INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE sessions ADD COLUMN project_by_hand INTEGER NOT NULL DEFAULT 0;
",
        postgres: "
    ALTER TABLE sessions ADD COLUMN roles_by_hand BIGINT NOT NULL DEFAULT 0;
    ALTER TABLE sessions ADD COLUMN project_by_hand BIGINT NOT NULL DEFAULT 0;
",
    },
    Migration {
        sqlite: "
    -- A short-lived run that never leaves (#271): gone soon after its last signal.
    ALTER TABLE sessions ADD COLUMN ephemeral INTEGER NOT NULL DEFAULT 0;
",
        postgres: "
    ALTER TABLE sessions ADD COLUMN ephemeral BIGINT NOT NULL DEFAULT 0;
",
    },
    Migration {
        sqlite: "
    -- How often the waiter handed the delivery to its hook: an ask handed twice and
    -- never shown is given up and reported to its sender (#287).
    ALTER TABLE deliveries ADD COLUMN hands INTEGER NOT NULL DEFAULT 0;
",
        postgres: "
    ALTER TABLE deliveries ADD COLUMN hands BIGINT NOT NULL DEFAULT 0;
",
    },
    Migration {
        sqlite: "
    -- Where a message to a branch went and the address it was meant for, decided at send time,
    -- so the page does not read them from the text (#228).
    ALTER TABLE messages ADD COLUMN route TEXT;
    ALTER TABLE messages ADD COLUMN meant_for TEXT;
",
        postgres: "
    ALTER TABLE messages ADD COLUMN route TEXT;
    ALTER TABLE messages ADD COLUMN meant_for TEXT;
",
    },
    Migration {
        sqlite: "
    -- Why a session cannot be woken: set by a wake that failed for good, cleared when the
    -- session registers again (#306).
    ALTER TABLE sessions ADD COLUMN wake_blocked TEXT;
",
        postgres: "
    ALTER TABLE sessions ADD COLUMN wake_blocked TEXT;
",
    },
    Migration {
        sqlite: "
    -- Leases, quiet requests and watched pull requests (#307). `scope` is the project of a
    -- resource, empty for a machine (`host:<name>`), which every project shares.
    ALTER TABLE messages ADD COLUMN wakes INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE bus_leases (
        scope TEXT NOT NULL,
        resource TEXT NOT NULL,
        holder TEXT NOT NULL,
        mode TEXT NOT NULL CHECK (mode IN ('use', 'exclusive')),
        since INTEGER NOT NULL,
        until INTEGER NOT NULL,
        PRIMARY KEY (scope, resource, holder)
    ) STRICT;
    CREATE TABLE lease_waits (
        scope TEXT NOT NULL,
        resource TEXT NOT NULL,
        holder TEXT NOT NULL,
        mode TEXT NOT NULL CHECK (mode IN ('use', 'exclusive')),
        secs INTEGER NOT NULL,
        since INTEGER NOT NULL,
        give_up INTEGER NOT NULL,
        PRIMARY KEY (scope, resource, holder)
    ) STRICT;
    CREATE TABLE quiets (
        id INTEGER PRIMARY KEY,
        host TEXT NOT NULL,
        asker TEXT NOT NULL,
        why TEXT NOT NULL,
        at INTEGER NOT NULL,
        by_at INTEGER NOT NULL,
        reported_at INTEGER
    ) STRICT;
    CREATE TABLE quiet_members (
        quiet_id INTEGER NOT NULL REFERENCES quiets(id) ON DELETE CASCADE,
        handle TEXT NOT NULL,
        ready INTEGER,
        busy_until INTEGER,
        PRIMARY KEY (quiet_id, handle)
    ) STRICT;
    CREATE TABLE pull_seen (
        repo TEXT NOT NULL,
        number INTEGER NOT NULL,
        branch TEXT NOT NULL,
        state TEXT NOT NULL,
        at INTEGER NOT NULL,
        PRIMARY KEY (repo, number)
    ) STRICT;
    CREATE TABLE watches (
        repo TEXT NOT NULL,
        number INTEGER NOT NULL,
        handle TEXT NOT NULL,
        at INTEGER NOT NULL,
        PRIMARY KEY (repo, number, handle)
    ) STRICT;
    CREATE TABLE told_once (
        key TEXT PRIMARY KEY,
        at INTEGER NOT NULL
    ) STRICT;
",
        postgres: "
    -- Leases, quiet requests and watched pull requests (#307). `scope` is the project of a
    -- resource, empty for a machine (`host:<name>`), which every project shares.
    ALTER TABLE messages ADD COLUMN wakes BIGINT NOT NULL DEFAULT 0;
    CREATE TABLE bus_leases (
        scope TEXT NOT NULL,
        resource TEXT NOT NULL,
        holder TEXT NOT NULL,
        mode TEXT NOT NULL CHECK (mode IN ('use', 'exclusive')),
        since BIGINT NOT NULL,
        until BIGINT NOT NULL,
        PRIMARY KEY (scope, resource, holder)
    );
    CREATE TABLE lease_waits (
        scope TEXT NOT NULL,
        resource TEXT NOT NULL,
        holder TEXT NOT NULL,
        mode TEXT NOT NULL CHECK (mode IN ('use', 'exclusive')),
        secs BIGINT NOT NULL,
        since BIGINT NOT NULL,
        give_up BIGINT NOT NULL,
        PRIMARY KEY (scope, resource, holder)
    );
    CREATE TABLE quiets (
        id BIGINT GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY,
        host TEXT NOT NULL,
        asker TEXT NOT NULL,
        why TEXT NOT NULL,
        at BIGINT NOT NULL,
        by_at BIGINT NOT NULL,
        reported_at BIGINT
    );
    CREATE TABLE quiet_members (
        quiet_id BIGINT NOT NULL REFERENCES quiets(id) ON DELETE CASCADE,
        handle TEXT NOT NULL,
        ready BIGINT,
        busy_until BIGINT,
        PRIMARY KEY (quiet_id, handle)
    );
    CREATE TABLE pull_seen (
        repo TEXT NOT NULL,
        number BIGINT NOT NULL,
        branch TEXT NOT NULL,
        state TEXT NOT NULL,
        at BIGINT NOT NULL,
        PRIMARY KEY (repo, number)
    );
    CREATE TABLE watches (
        repo TEXT NOT NULL,
        number BIGINT NOT NULL,
        handle TEXT NOT NULL,
        at BIGINT NOT NULL,
        PRIMARY KEY (repo, number, handle)
    );
    CREATE TABLE told_once (
        key TEXT PRIMARY KEY,
        at BIGINT NOT NULL
    );
",
    },
    usage::COUNTERS,
    repos::FILES,
];

/// The index of the first step whose PostgreSQL side is not [`BEFORE_POSTGRES`].
#[cfg(test)]
pub(crate) const POSTGRES_FROM: usize = 22;

#[cfg(test)]
#[allow(
    clippy::disallowed_types,
    reason = "tests read sqlite_master directly (ADR 0004)"
)]
mod tests;
