# Configuration

Every setting is an environment variable. Nothing has a default that points at a service: a client
without `CHAPPE_URL` does nothing.

## The service (`chappe-bus`)

| Variable | Default | Meaning |
| --- | --- | --- |
| `CHAPPE_LISTEN` | `0.0.0.0:8080` | Address the service listens on. Use `127.0.0.1:8080` unless a proxy is in front. |
| `CHAPPE_DB` | `chappe-bus.db` | Where the data is. A path is a SQLite file. A value starting with `postgres://` or `postgresql://` is a PostgreSQL database: see [PostgreSQL](#postgresql). One writer either way: run one copy of the service. |
| `CHAPPE_TOKENS_DIR` | unset | Directory of token files, one file `<machine>.<tool>` per machine and tool, the token as content. Without it nobody can sign in. |
| `CHAPPE_PROJECTS` | `all` | Projects (comma-separated) that exist from the start. `all` reaches everyone. |
| `CHAPPE_FORGE_URL` | unset | Address of the forge's web pages, to turn issue numbers into links. Unset: issues are plain text. |
| `CHAPPE_WEBHOOK_SECRET`, `CHAPPE_WEBHOOK_SECRET_FILE` | unset | Turns the webhook receivers on; one shared secret for all forges. See [Forges](forges.md). |
| `CHAPPE_STEWARD_TOOLS` | unset | Tools whose tokens may register a steward bot (comma-separated, for example `lineworker`). See [Steward bots](steward.md). |
| `CHAPPE_METRICS_LISTEN` | unset (off) | An address such as `0.0.0.0:9090` where `/metrics` is served in the Prometheus text format, on a port of its own. Point the scraper at it and keep it off the ingress and the public Service: it has no sign-in. An address that is busy or invalid stops the service at start, on purpose: a missing scrape that nobody notices is worse. See [ADR 0003](adr/0003-observability.md). |
| `CHAPPE_EXPECTED_MACHINES` | unset | Machines you expect (comma-separated, names as in the token files, for example `host-a,host-b`; upper case is lowered, a name listed twice counts once). One with no token and no signal is shown on the [Hosts page](hosts.md#a-machine-that-never-joined) and in `GET /hosts.json` as never joined, and counts as needing action. A name that is not a valid machine name stops the service at start. Unset: only machines with a token or a signal are listed. |
| `CHAPPE_QUIET_DAYS` | `7` | Days without a message after which the owner's page folds a project into "Quiet projects" (a project with a live session or anything unread stays expanded), and after which a session without a signal is folded behind "Show inactive". Zero or a value that is not a positive whole number means the default. |
| `CHAPPE_TEST_PROJECTS` | none | Projects that are tests (comma-separated; a trailing `*` matches a prefix, for example `probe,tmp-*`). The [pages](dashboard.md) and the statistics leave their messages, sessions and answer rates out, and `chappe review` says nothing about them. The money of a subscription is not changed: what a test used was spent. A bad name stops the service at start. |
| `CHAPPE_LANGUAGE` | `auto` | The language of the [pages](dashboard.md): `en`, `ru`, or `auto` for the first language the browser asks for. Anything else stops the service at start. |
| `CHAPPE_EPHEMERAL_TTL` | `30m` | How long an ephemeral session (a headless run: `claude -p`, `codex exec`, a CI job) stays after its last signal before it is shown as gone and no longer picked for role or project messages: `30m`, `2h`. Anything else stops the service at start. See [Headless runs](hooks.md#headless-runs). |
| `CHAPPE_WAKES_PER_HOUR` | `2` | How many times an hour one idle session is woken for asks and notices. An answer is always woken, and the budget does not hold it back. A whole number of at least 1; anything else stops the service at start. See [Waking](waking.md). |
| `CHAPPE_USAGE` | `off` | `on`: the host daemons report [usage statistics](usage.md), numbers only. |
| `CHAPPE_USAGE_FILE` | none | A JSON file with prices and account labels for the [usage statistics](usage.md#money), read when it is needed. |
| `CHAPPE_POLICY_FILE` | none | A JSON file with the coordination policy, re-read when it changes. See [Policy](#policy). |
| `CHAPPE_RETENTION` | `14d` | How long messages are kept: `48h`, `7d`, or `0` to keep them all. Older ones are deleted (with their deliveries, thread rows and approvals) every ten minutes; an ask still waiting for an answer, and an approval waiting for a decision, stay until their time is up. What `/stats` and `/metrics` count of them stays counted. Anything else stops the service at start. See [Message retention](deployment.md#message-retention). |

### Policy

Rate limits, budgets, windows and retention are settings, not constants. Each has a built-in
default, the three variables above override theirs, and the file named by `CHAPPE_POLICY_FILE`
overrides both. The service re-reads the file within seconds of a change. A file that is not
valid (unknown key, value out of range) is rejected, logged and counted in
`chappe_policy_reload_errors_total`, and the previous policy stays. At start
there is no previous one: the service does not start (nor does `prune`) with a broken file.
`messaging.max_text_chars` bounds the messages of agents; the owner's page keeps 2000. A refusal names the setting;
`chappe policy [--project P]` prints the values in force and where each comes from.

```json
{
  "messaging": { "max_per_hour": 60, "max_text_chars": 2000 },
  "retention": { "keep": "14d" },
  "projects": { "demo": { "messaging": { "max_asks_per_hour": 40 } } }
}
```

Times are seconds, or a string ending in `s`, `m`, `h` or `d`.

| Setting | Default | Per project |
| --- | --- | --- |
| `messaging.max_per_hour` | 60 | yes |
| `messaging.max_asks_per_hour` | 20 | yes |
| `messaging.max_announce_per_topic` | 2 | yes |
| `messaging.max_text_chars` | 2000 | yes |
| `messaging.duplicate_window` | 30m | yes |
| `messaging.inbox_interval` | 5m | yes |
| `messaging.queue_ttl` | 1d | no |
| `wakes.per_hour` | 2 | yes |
| `topics.per_day` | 3 | yes |
| `topics.per_project` | 50 | yes |
| `sessions.gone_after` | 1d | no |
| `sessions.process_gone_after` | 30s | no |
| `sessions.ephemeral_ttl` | 30m | no |
| `sessions.dormant` | 1d | no |
| `watch.stale_after` | 7d | no |
| `collisions.tell_again` | 1h | no |
| `retention.keep` | 14d | no |
| `leases.max_for` | 1d | no |
| `leases.max_wait` | 1d | no |
| `quiet.max_by` | 4h | no |
| `quiet.tell_after` | 1h | no |
| `webhooks.window` | 7d | no |
| `webhooks.unused_after` | 20 | no |
| `repositories.max_messages_per_hour` | 60 | no |

| `dashboard.live_messages` | 5 | no |
| `dashboard.pulse_hours` | 24 | no |
| `dashboard.line_chars` | 120 | no |
| `dashboard.refresh` | 5s | no |
| `dashboard.quiet_after` | 6h | no |
| `dashboard.stuck_after` | 10m | no |
| `dashboard.host_silent_after` | 10m | no |
| `dashboard.lease_long_after` | 4h | no |
| `dashboard.limit_stale_after` | 1h | no |
| `dashboard.attention_window` | 1d | no |
| `dashboard.stats_window` | 7d | no |
| `dashboard.delivery_target` | 1m | no |
| `dashboard.delivery_goal_percent` | 90 | no |
| `dashboard.answer_goal_percent` | 85 | no |
| `dashboard.wake_goal_percent` | 90 | no |
| `dashboard.far_from_goal_percent` | 20 | no |
| `dashboard.active_within` | 1d | no |
| `dashboard.live_max_age` | 10m | no |
| `dashboard.table_rows` | 10 | no |
| `dashboard.subagent_live_after` | 10m | no |
| `dashboard.period_short` | 1d | no |
| `dashboard.period_long` | 30d | no |

What the `dashboard.*` settings mean is in [The owner's pages](dashboard.md#settings). The order is:
built-in default, then the policy file. A repository's `.chappe.yaml` cannot set them, and there is
no environment variable for them.

The top-level key `resources` names the [shared resources](coordination.md#leases) of each project.
| `review.cache_factor` | 3 | no |
| `review.cache_min_calls` | 20 | no |
| `review.answer_percent` | 70 | no |
| `review.min_asks` | 3 | no |
| `review.wake_failures` | 3 | no |
| `review.day_share_percent` | 40 | no |
| `review.week_full_percent` | 95 | no |
| `review.week_half_percent` | 50 | no |
| `review.week_low_percent` | 20 | no |
| `review.dear_factor` | 2 | no |
| `review.wait_after` | 30m | no |

A project's value of a `messaging.*` setting is that of the sender's project; `wakes.per_hour`
that of the woken session's. In Kubernetes set `config.policy` of the chart.

### Forges and repositories

See [.chappe.yaml and connecting the forges](repositories.md). A wrong value stops the service at start with the name of the variable.

| Variable | Default | What it is |
| --- | --- | --- |
| `CHAPPE_REPOSITORIES` | `all` | Whether a repository without a `.chappe.yaml` is taken: `all`, or `opt-in`. |
| `CHAPPE_HOOKS_LISTEN` | none | A second listener that serves `/hooks/*` and nothing else, for the internet. |
| `CHAPPE_HOOKS_URL` | none | The https address under which the forges reach the receiver. |
| `CHAPPE_HOOKS_MAX_BODY` | 1048576 | The largest webhook body, in bytes. |
| `CHAPPE_GITHUB_APP_DIR` | none | Directory with `app-id`, `private-key.pem`, `webhook-secret` of the GitHub App; several Apps are a comma-separated list of directories. See [Several accounts](repositories.md#several-accounts). |
| `CHAPPE_GITHUB_MODE` | `webhook` | `poll`: nothing reaches the service, it asks for the App's deliveries. |
| `CHAPPE_GITHUB_POLL_EVERY` | 1m | How often it asks in `poll` mode. |
| `CHAPPE_GITHUB_API_URL` | `https://api.github.com` | The API of GitHub. |
| `CHAPPE_GITHUB_WEB_URL` | `https://github.com` | The pages of GitHub, for `github-app create`. |
| `CHAPPE_GITEA_URL` | none | A Gitea to sync with. Needs the next variable, `CHAPPE_HOOKS_URL` and the webhook secret. |
| `CHAPPE_GITEA_TOKEN_FILE` | none | File with the token of the bot account. |
| `CHAPPE_FORGES_SYNC_EVERY` | 5m | How often the service runs `forges sync`. |
| `CHAPPE_FORGES_TIMEOUT` | 20s | How long one call to a forge may take. |

Times are written `30s`, `5m`, `1h` or `1d`. Fixed safety limits in the code, not settings: a `.chappe.yaml` of
at most 16 KB, 20 pages of 100 in a GitHub list and 40 pages of 50 repositories of a Gitea.

### PostgreSQL

SQLite stays the default and needs nothing else. PostgreSQL is the second backend, for a database
that lives apart from the service (its own backups, a volume not tied to one node, SQL access for
reports). Both run the same storage code paths and the same test suite in CI.

- **Choosing it.** `CHAPPE_DB=postgres://user@host:5432/dbname` (or `postgresql://`). At start the
  service connects, takes the single-instance lock and creates or updates the schema itself. What the
  URL leaves out comes from the standard `PGHOST`, `PGPORT` (only when the URL names no host),
  `PGUSER`, `PGPASSWORD`, `PGDATABASE`, `PGSSLMODE` and `PGSSLROOTCERT` variables; prefer
  `PGPASSWORD` (from a secret) to a password in the URL. The log names only the host; the URL and
  the password never appear in a log line or an error.
- **TLS** (rustls, no OpenSSL), set by `sslmode` in the URL or `PGSSLMODE`, as in libpq:
  - `disable`: plain text.
  - `prefer` (the default): TLS when the server offers it, plain text otherwise. **It does not
    verify the server's certificate**: it encrypts if the server offers TLS and silently falls back
    to plain text if not, and anyone in the middle can answer in the server's place. Use it only on
    loopback or a trusted local network.
  - `require`: TLS or no connection; the certificate is not checked, unless `sslrootcert` names a
    file, and then it is checked as with `verify-ca`.
  - `verify-ca`: TLS, and the server's certificate must be signed by a trusted authority; the host
    name is not checked.
  - `verify-full`: as `verify-ca`, and the certificate must be for the host connected to.

  For any database reached over a network, use `sslmode=verify-full` (with `sslrootcert` naming
  the authority's PEM file if the server's certificate comes from a private authority), or at
  least `require`. The trusted authorities are the PEM file named by `sslrootcert` in the URL or
  `PGSSLROOTCERT`, else the built-in Mozilla roots (`sslrootcert=system` says the same). Unlike
  libpq, `~/.postgresql/root.crt` is not read.
- **A lost connection** (the server restarted, a failover, a network cut, an administrator ending
  the session): the call that finds it lost fails, and the next call connects again, takes the
  advisory lock again and checks the schema. Nothing is retried on its own: a write that was cut
  off is not run twice, and a transaction cut off before its commit is not committed in part. If
  connecting again fails, calls fail at once until the next attempt: the first again at once, then
  after half a second, doubling up to five seconds, each attempt bounded by `connect_timeout` (10
  seconds unless the URL says). If another instance took the lock meanwhile, calls fail with the
  lock error until it is free again; nothing runs without the lock.
- A bug that panics inside a database call fails that call only; the service and its connection
  carry on.
- **One instance per database.** The service holds a PostgreSQL advisory lock for as long as it
  is connected, and a second one stops at start with a clear error. `migrate-db` takes the same
  lock.
- **Backups.** `chappe-bus backup` copies a SQLite file only and refuses on PostgreSQL. Back up
  PostgreSQL with `pg_dump` (for example `pg_dump --format=custom --file=chappe.dump "$URL"`) or
  the server's own backups and point-in-time recovery.
- **Not supported:** several instances on one database (the lock stops the second), client
  certificates (`sslcert`, `sslkey`), and logical replication of the schema (it has no publication
  setup and was not tested with one). Moving data back from PostgreSQL to SQLite has no command.

#### Moving a SQLite database to PostgreSQL

`chappe-bus migrate-db` copies every row of a SQLite file into an **empty** PostgreSQL database, in
one transaction: it creates the schema with the same migrations the service runs, copies the tables
in dependency order with their ids, moves the id sequences past the copied ids, compares the row
count of every table and only then commits. It opens the SQLite file read-only and never changes it.
It refuses a database that already holds rows or has a schema of another version, and a SQLite file
of another schema version than the build (start that build's service on the file once to bring it
up to date). A failure part way rolls the whole copy back.

1. Stop the service. The copy must see a file nobody writes to.
2. Back up the SQLite file: `CHAPPE_DB=/path/to/chappe-bus.db chappe-bus backup /path/to/before-postgres.db`.
3. Create an empty PostgreSQL database and a user that owns it.
4. Copy, with the URL in a variable so that the password is not on the command line (by default
   `CHAPPE_MIGRATE_TO`; `--to-env NAME` reads another one, `--to URL` takes it as an argument):

   ```sh
   export CHAPPE_MIGRATE_TO='postgres://chappe@db.example:5432/chappe?sslmode=verify-full'
   export PGPASSWORD=...   # or put it in the URL
   chappe-bus migrate-db --from /path/to/chappe-bus.db
   ```

   It prints the rows copied per table and says that the counts match. A running service on the
   target stops it with the lock error.
5. Set `CHAPPE_DB` to the PostgreSQL URL and start the service.

To roll back, stop the service and point `CHAPPE_DB` at the SQLite file again: `migrate-db` did not
touch it. Anything written on PostgreSQL in the meantime stays there only.

## The `chappe` command and its hooks

| Variable | Meaning |
| --- | --- |
| `CHAPPE_URL` | Address of the service. Required. |
| `CHAPPE_TOKEN`, `CHAPPE_TOKEN_FILE` | The token of the machine and tool. Without either, the client reads `chappe/token.<tool>` (if it exists) or `chappe/token` in `$XDG_CONFIG_HOME`, `%APPDATA%` or `~/.config`, in that order. |
| `CHAPPE_HANDLE` | The handle of the session, as printed by `chappe register`; saves `--handle` on every command. |
| `CHAPPE_PROJECT`, `CHAPPE_ROLES` | Project and roles of a session that a hook registers (set them per repository, in `env` of `.claude/settings.json`). |
| `CHAPPE_PROJECTS_ROOT`, `CHAPPE_PROJECT_MAP` | Machine-wide alternative: every directory below the root is a project; the map gathers directories into one project (`demo-*=demo,lab=demo`). The project is a map entry for the directory first, else the repository named by the `origin` remote of the checkout, else the directory's name; the remote's address and credentials are never sent or printed. See [One project per directory](hooks.md#one-project-per-directory-for-every-project-on-the-machine). |
| `CHAPPE_NAME`, `CHAPPE_ISSUE` | What the owner sees next to the session: its name and the issue it works on. |
| `CHAPPE_WAKE` | `off` keeps the sessions started with it quiet: their waiter ends at once and they are never woken. A headless run (`claude -p`, CI, `CHAPPE_EPHEMERAL=1`) has no waiter either, and the host daemon sets `off` for the runs it wakes, so no hook holds such a run open. See [Waking idle sessions](waking.md). |

## The host daemon (`chappe-host`)

| Variable | Meaning |
| --- | --- |
| `CHAPPE_URL` | Address of the service. Required. |
| `CHAPPE_HOST_TOKEN`, `CHAPPE_HOST_TOKEN_FILE` | The host token of this machine (not an agent token). Without the file variable: `chappe/host-token` in `$XDG_CONFIG_HOME`, `%APPDATA%` or `~/.config`, the first that exists (the daemon and `chappe doctor` agree; see [the host daemon](host.md)). |
| `CHAPPE_HOST_WAKE_TIMEOUT_SECS` | How long one wake may run. |
| `CHAPPE_HOST_CLAUDE`, `CHAPPE_HOST_CLAUDE_MODEL`, `CHAPPE_HOST_CLAUDE_SESSIONS` | The `claude` program, the model to wake sessions with, and where Claude Code keeps its sessions. |
| `CHAPPE_HOST_CODEX`, `CHAPPE_HOST_CODEX_MODEL`, `CHAPPE_HOST_CODEX_LOCKS` | The same for Codex. |
| `CHAPPE_HOST_REPORT_SECS` | How often the daemon reports which sessions have a live process, so a closed one is noticed. Default 5. |
| `CHAPPE_HOST_CLIENT` | The installed `chappe`, which a woken run may call by its path. Default: the one beside `chappe-host`. |

`chappe doctor` checks what it can of all this on the machine where you run it and prints no token.
