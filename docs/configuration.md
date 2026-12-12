# Configuration

Every setting is an environment variable. Nothing has a default that points at a service: a client
without `CHAPPE_URL` does nothing.

## The service (`chappe-bus`)

| Variable | Default | Meaning |
| --- | --- | --- |
| `CHAPPE_LISTEN` | `0.0.0.0:8080` | Address the service listens on. Use `127.0.0.1:8080` unless a proxy is in front. |
| `CHAPPE_DB` | `chappe-bus.db` | Where the data is. A path is a SQLite file. A value starting with `postgres://` or `postgresql://` is a PostgreSQL database, which is **not ready for production yet**: see [PostgreSQL](#postgresql-in-progress). One writer either way: run one copy of the service. |
| `CHAPPE_TOKENS_DIR` | unset | Directory of token files, one file `<machine>.<tool>` per machine and tool, the token as content. Without it nobody can sign in. |
| `CHAPPE_PROJECTS` | `all` | Projects (comma-separated) that exist from the start. `all` reaches everyone. |
| `CHAPPE_FORGE_URL` | unset | Address of the forge's web pages, to turn issue numbers into links. Unset: issues are plain text. |
| `CHAPPE_WEBHOOK_SECRET`, `CHAPPE_WEBHOOK_SECRET_FILE` | unset | Turns the webhook receivers on; one shared secret for all forges. See [Forges](forges.md). |
| `CHAPPE_STEWARD_TOOLS` | unset | Tools whose tokens may register a steward bot (comma-separated, for example `lineworker`). See [Steward bots](steward.md). |
| `CHAPPE_METRICS_LISTEN` | unset (off) | An address such as `0.0.0.0:9090` where `/metrics` is served in the Prometheus text format, on a port of its own. Point the scraper at it and keep it off the ingress and the public Service: it has no sign-in. An address that is busy or invalid stops the service at start, on purpose: a missing scrape that nobody notices is worse. See [ADR 0003](adr/0003-observability.md). |
| `CHAPPE_QUIET_DAYS` | `7` | Days without a message after which the owner's page folds a project into "Quiet projects" (a project with a live session or anything unread stays expanded), and after which a session without a signal is folded behind "Show inactive". Zero or a value that is not a positive whole number means the default. |

### PostgreSQL (in progress)

Status: PostgreSQL support is in progress ([#126](https://github.com/ansromanov/chappe/issues/126)).
The service starts on PostgreSQL and every part of its storage is there: the pages, the agent
interface, the forge webhooks, `/metrics` and `/stats`. The same test suite runs on SQLite and on
PostgreSQL in CI. It is not ready for production use yet; still missing:

- `chappe-bus migrate-db`, to move the data of a SQLite file over to PostgreSQL.

Keep using a SQLite path for real data until a release says otherwise.

What already holds, and stays:

- `CHAPPE_DB=postgres://user@host:5432/dbname` (or `postgresql://`). What the URL leaves out comes from
  the standard `PGHOST`, `PGPORT` (only when the URL names no host), `PGUSER`, `PGPASSWORD`,
  `PGDATABASE`, `PGSSLMODE` and `PGSSLROOTCERT` variables; prefer `PGPASSWORD` (from a secret) to a password in the URL.
  The log names only the host; the URL and the password never appear in a log line or an error.
- TLS (rustls, no OpenSSL), set by `sslmode` in the URL or `PGSSLMODE`, as in libpq:
  - `disable`: plain text.
  - `prefer` (the default): TLS when the server offers it, plain text otherwise. The certificate is
    not checked, so this guards against someone listening, not against someone in the middle.
  - `require`: TLS or no connection; the certificate is not checked, unless `sslrootcert` names a
    file, and then it is checked as with `verify-ca`.
  - `verify-ca`: TLS, and the server's certificate must be signed by a trusted authority; the host
    name is not checked.
  - `verify-full`: as `verify-ca`, and the certificate must be for the host connected to. Use this
    one across a network you do not trust.

  The trusted authorities are the PEM file named by `sslrootcert` in the URL or `PGSSLROOTCERT`,
  else the built-in Mozilla roots (`sslrootcert=system` says the same). Unlike libpq,
  `~/.postgresql/root.crt` is not read, and client certificates (`sslcert`, `sslkey`) are not
  supported.
- A lost connection (the server restarted, a failover, a network cut, an administrator ending the
  session): the call that finds it lost fails, and the next call connects again, takes the
  advisory lock again and checks the schema. Nothing is retried on its own: a write that was cut
  off is not run twice, and a transaction cut off before its commit is not committed in part. If
  connecting again fails, calls fail at once until the next attempt: the first again at once, then
  after half a second, doubling up to five seconds, each attempt bounded by `connect_timeout` (10
  seconds unless the URL says). If another instance took the lock meanwhile, calls fail with the
  lock error until it is free again; nothing runs without the lock.
- A bug that panics inside a database call fails that call only; the service and its connection
  carry on.
- One instance per database: the service holds a PostgreSQL advisory lock, and a second one stops at
  start with a clear error.
- `chappe-bus backup` copies SQLite only; back up PostgreSQL with `pg_dump` or the server's own backups.

## The `chappe` command and its hooks

| Variable | Meaning |
| --- | --- |
| `CHAPPE_URL` | Address of the service. Required. |
| `CHAPPE_TOKEN`, `CHAPPE_TOKEN_FILE` | The token of the machine and tool. Without either, the client reads `chappe/token.<tool>` (if it exists) or `chappe/token` in `$XDG_CONFIG_HOME`, `%APPDATA%` or `~/.config`, in that order. |
| `CHAPPE_HANDLE` | The handle of the session, as printed by `chappe register`; saves `--handle` on every command. |
| `CHAPPE_PROJECT`, `CHAPPE_ROLES` | Project and roles of a session that a hook registers (set them per repository, in `env` of `.claude/settings.json`). |
| `CHAPPE_PROJECTS_ROOT`, `CHAPPE_PROJECT_MAP` | Machine-wide alternative: every directory below the root is a project; the map gathers directories into one project (`demo-*=demo,lab=demo`). |
| `CHAPPE_NAME`, `CHAPPE_ISSUE` | What the owner sees next to the session: its name and the issue it works on. |
| `CHAPPE_WAKE` | `off` keeps the sessions started with it quiet: their waiter ends at once and they are never woken. See [Waking idle sessions](waking.md). |

## The host daemon (`chappe-host`)

| Variable | Meaning |
| --- | --- |
| `CHAPPE_URL` | Address of the service. Required. |
| `CHAPPE_HOST_TOKEN`, `CHAPPE_HOST_TOKEN_FILE` | The host token of this machine (not an agent token). |
| `CHAPPE_HOST_WAKE_TIMEOUT_SECS` | How long one wake may run. |
| `CHAPPE_HOST_CLAUDE`, `CHAPPE_HOST_CLAUDE_MODEL`, `CHAPPE_HOST_CLAUDE_SESSIONS` | The `claude` program, the model to wake sessions with, and where Claude Code keeps its sessions. |
| `CHAPPE_HOST_CODEX`, `CHAPPE_HOST_CODEX_MODEL`, `CHAPPE_HOST_CODEX_LOCKS` | The same for Codex. |

`chappe doctor` checks what it can of all this on the machine where you run it and prints no token.
