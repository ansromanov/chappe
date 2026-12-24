//! The statements of the usage area, written once for both backends. Placeholders are `?N`;
//! PostgreSQL rewrites them to `$N` (no statement holds another question mark).

/// Upsert of one hour of counters. `greatest` is the name of the two-argument maximum of the
/// backend. The handle and the project of a registered session win over what was reported; a
/// subagent keeps the project of the directory it worked in.
pub(crate) fn put_usage(greatest: &str) -> String {
    let session = "FROM sessions s WHERE s.machine = ?1 AND s.tool = ?2 AND s.session_id = ?3
                   ORDER BY s.last_seen DESC LIMIT 1";
    let keep =
        |column: &str| format!("{column} = {greatest}(usage_counts.{column}, excluded.{column})");
    let counters = [
        "input",
        "cache_read",
        "cache_write",
        "output",
        "calls",
        "direct",
        "cache_write_1h",
        "direct_sub",
    ]
    .map(keep)
    .join(", ");
    format!(
        "INSERT INTO usage_counts (machine, tool, session, subagent, model, at, account, project,
             handle, input, cache_read, cache_write, output, calls, direct, cache_write_1h,
             direct_sub)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7,
             CASE WHEN ?4 <> '' AND ?8 <> '' THEN ?8
                  ELSE COALESCE((SELECT s.project {session}), ?8) END,
             COALESCE((SELECT s.handle {session}), ?9), ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
         ON CONFLICT (machine, tool, session, subagent, model, at) DO UPDATE SET
             account = CASE WHEN excluded.account = '' THEN usage_counts.account
                            ELSE excluded.account END,
             project = CASE WHEN excluded.handle = '' AND usage_counts.handle <> ''
                            THEN usage_counts.project ELSE excluded.project END,
             handle = CASE WHEN excluded.handle = '' THEN usage_counts.handle
                           ELSE excluded.handle END,
             {counters}"
    )
}

pub(crate) const USAGE_SINCE: &str =
    "SELECT machine, tool, session, subagent, model, at, account, project, handle, input,
     cache_read, cache_write, output, calls, direct, cache_write_1h, direct_sub
     FROM usage_counts WHERE at >= ?1";

/// Messages from a session to another, by sender and hour: from the messages themselves, so
/// that the count does not depend on when counting was switched on, and from the counters for
/// hours whose messages retention has deleted (a counter at midnight may be a rolled-up day). A bot, the owner, the forge and chappe are no
/// sessions here.
pub(crate) const BUS_SINCE: &str =
    "SELECT s.machine, s.tool, COALESCE(s.session_id, s.handle), s.project, s.handle,
         m.created_at - m.created_at % 3600, COUNT(*)
     FROM messages m
     JOIN sessions s ON s.handle = m.sender AND s.steward = 0
     JOIN sessions r ON r.handle = m.to_handle
     WHERE m.created_at >= ?1 AND m.to_handle <> m.sender
     GROUP BY 1, 2, 3, 4, 5, 6
     UNION ALL
     SELECT b.machine, b.tool, b.session, b.project, b.handle, b.at, b.n FROM usage_bus b
     WHERE b.at >= ?1 AND NOT EXISTS (
         SELECT 1 FROM messages m
         JOIN sessions s ON s.handle = m.sender
         WHERE s.machine = b.machine AND s.tool = b.tool
           AND COALESCE(s.session_id, s.handle) = b.session
           AND m.created_at >= b.at
           AND m.created_at < b.at + CASE WHEN b.at % 86400 = 0 THEN 86400 ELSE 3600 END)";

/// Hourly rows before the boundary are added into the row of their day (the row of hour 0),
/// then deleted.
pub(crate) const ROLL_UP: &[&str] = &[
    "INSERT INTO usage_counts (machine, tool, session, subagent, model, at, account, project,
         handle, input, cache_read, cache_write, output, calls, direct, cache_write_1h,
         direct_sub)
     SELECT machine, tool, session, subagent, model, at - at % 86400, MAX(account), MAX(project),
         MAX(handle), CAST(SUM(input) AS BIGINT), CAST(SUM(cache_read) AS BIGINT),
         CAST(SUM(cache_write) AS BIGINT), CAST(SUM(output) AS BIGINT),
         CAST(SUM(calls) AS BIGINT), CAST(SUM(direct) AS BIGINT),
         CAST(SUM(cache_write_1h) AS BIGINT), CAST(SUM(direct_sub) AS BIGINT)
     FROM usage_counts WHERE at < ?1 AND at % 86400 <> 0
     GROUP BY machine, tool, session, subagent, model, at - at % 86400
     ON CONFLICT (machine, tool, session, subagent, model, at) DO UPDATE SET
         input = usage_counts.input + excluded.input,
         cache_read = usage_counts.cache_read + excluded.cache_read,
         cache_write = usage_counts.cache_write + excluded.cache_write,
         output = usage_counts.output + excluded.output,
         calls = usage_counts.calls + excluded.calls,
         direct = usage_counts.direct + excluded.direct,
         cache_write_1h = usage_counts.cache_write_1h + excluded.cache_write_1h,
         direct_sub = usage_counts.direct_sub + excluded.direct_sub",
    "DELETE FROM usage_counts WHERE at < ?1 AND at % 86400 <> 0",
    "INSERT INTO usage_bus (machine, tool, session, project, handle, at, n)
     SELECT machine, tool, session, MAX(project), MAX(handle), at - at % 86400,
         CAST(SUM(n) AS BIGINT)
     FROM usage_bus WHERE at < ?1 AND at % 86400 <> 0
     GROUP BY machine, tool, session, at - at % 86400
     ON CONFLICT (machine, tool, session, at) DO UPDATE SET n = usage_bus.n + excluded.n",
    "DELETE FROM usage_bus WHERE at < ?1 AND at % 86400 <> 0",
];

/// Counts a message of one session to another (`?3`), kept for when the message is deleted.
pub(crate) const COUNT_BUS: &str =
    "INSERT INTO usage_bus (machine, tool, session, project, handle, at, n)
     SELECT machine, tool, COALESCE(session_id, handle), project, handle,
         CAST(?2 AS BIGINT) - CAST(?2 AS BIGINT) % 3600, 1
     FROM sessions WHERE handle = ?1 AND steward = 0 AND handle <> CAST(?3 AS TEXT)
         AND EXISTS (SELECT 1 FROM sessions WHERE handle = CAST(?3 AS TEXT))
     ON CONFLICT (machine, tool, session, at) DO UPDATE SET n = usage_bus.n + 1";

pub(crate) const PUT_LIMIT: &str =
    "INSERT INTO usage_limits (account, tool, win, at, used_permille, resets_at, observed_at)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
     ON CONFLICT (account, tool, win, at) DO UPDATE SET used_permille = excluded.used_permille,
         resets_at = excluded.resets_at, observed_at = excluded.observed_at
     WHERE excluded.observed_at >= usage_limits.observed_at";

pub(crate) const LIMITS_SINCE: &str =
    "SELECT account, tool, win, at, used_permille, resets_at, observed_at
     FROM usage_limits WHERE at >= ?1 ORDER BY account, tool, win, at";

pub(crate) const PRUNE_LIMITS: &str = "DELETE FROM usage_limits WHERE at < ?1";

pub(crate) const PUT_ACCOUNT: &str =
    "INSERT INTO usage_accounts (account, tool, plan, seen_at) VALUES (?1, ?2, ?3, ?4)
     ON CONFLICT (account, tool) DO UPDATE SET
         plan = CASE WHEN excluded.plan = '' THEN usage_accounts.plan ELSE excluded.plan END,
         seen_at = excluded.seen_at";

pub(crate) const ACCOUNTS: &str =
    "SELECT account, tool, plan, seen_at FROM usage_accounts ORDER BY account, tool";

pub(crate) const PUT_FORMAT: &str =
    "INSERT INTO usage_formats (machine, tool, version, seen_at) VALUES (?1, ?2, ?3, ?4)
     ON CONFLICT (machine, tool, version) DO UPDATE SET seen_at = excluded.seen_at";

pub(crate) const FORMATS_SINCE: &str =
    "SELECT machine, tool, version, seen_at FROM usage_formats WHERE seen_at >= ?1
     ORDER BY machine, tool, version";

pub(crate) const PUT_SALT: &str =
    "INSERT INTO usage_salt (one, salt) VALUES (1, ?1) ON CONFLICT (one) DO NOTHING";

pub(crate) const SALT: &str = "SELECT salt FROM usage_salt WHERE one = 1";

pub(crate) const ASK_OUTCOMES: &str = "SELECT m.project, COUNT(*),
         CAST(SUM(CASE WHEN EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)
                  THEN 1 ELSE 0 END) AS BIGINT),
         CAST(SUM(CASE WHEN m.reply_by < ?2
                   AND NOT EXISTS (SELECT 1 FROM messages a WHERE a.answers = m.id)
                  THEN 1 ELSE 0 END) AS BIGINT),
         CAST(SUM(CASE WHEN m.reply_by < (SELECT MIN(a.created_at) FROM messages a
                        WHERE a.answers = m.id) THEN 1 ELSE 0 END) AS BIGINT)
     FROM messages m WHERE m.kind = 'ask' AND m.created_at >= ?1
     GROUP BY m.project ORDER BY m.project";

pub(crate) const REFUSALS_SINCE: &str =
    "SELECT project, reason, COUNT(*) FROM rejections WHERE at >= ?1
     GROUP BY project, reason ORDER BY project, reason";

pub(crate) const FAILED_WAKES_SINCE: &str =
    "SELECT s.machine, s.tool, COALESCE(w.note, ''), COUNT(*)
     FROM wakes w JOIN sessions s ON s.handle = w.handle
     WHERE w.state = 'expired' AND w.attempts > 0 AND w.created_at >= ?1
     GROUP BY s.machine, s.tool, COALESCE(w.note, '')
     ORDER BY s.machine, s.tool, COALESCE(w.note, '')";
