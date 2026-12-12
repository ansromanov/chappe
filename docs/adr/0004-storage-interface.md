# ADR 0004: Persistence behind a storage interface, then a PostgreSQL backend

Status: accepted (2026-12). Issues: [#128](https://github.com/ansromanov/chappe/issues/128) (storage
interface, first) and [#126](https://github.com/ansromanov/chappe/issues/126) (PostgreSQL, builds on it).
Both are implemented: #128 (plan steps 1 to 4, including the guard) and #126 (steps 5 to 7: the
PostgreSQL backend with TLS, reconnecting and the single-instance lock, `migrate-db`, and the docs).
See [Implementation](#implementation).

## Context

`rusqlite` is used directly in about 20 modules of `chappe-bus` (~250 call sites). Every module
writes its own SQL against a `Connection` it gets from `Store::conn()` (one `Mutex<Connection>`).
HTTP is called directly with `ureq` in `chappe-host` and `chappe-hooks`. Consequences:

- Decisions (who receives a message, when a session is woken, what an approval allows, which
  collisions are told) are mixed with queries, so they can only be tested with a real database.
- Knowledge of the schema is spread over the crate; a schema change touches many files.
- A second backend (#126) would mean rewriting every module.

The ~250 call sites *are* the persistence API of the program, scattered. The work is to gather them
into a small number of per-area operations; many queries merge when seen side by side.

Facts that shape the design:

- All of it is synchronous. Waiters are clients that poll `POST /v1/wait`; there is no database
  notification anywhere; live pages use an in-process notifier.
- Several operations are one transaction across areas (sending a message writes the message, its
  deliveries, rejections and counters; closing an ask touches messages and deliveries; a wake touches
  sessions and wakes).

## Rule

Decisions are plain functions over plain data. Anything that touches a database or the network sits
behind an interface that has an in-memory fake. This is enforced, not hoped for: a clippy
`disallowed-types` guard (below).

## Decisions

1. **A `storage` module owns the connection(s), the schema, the migrations and all SQL.** Nothing else
   imports a database crate. No SQL text outside `storage`.
2. **Per-area traits, synchronous, `Send + Sync`, `&self`:** `RegistryStore` (sessions, tokens),
   `MessageStore` (rooms, messages, deliveries, threads, inbox, rejections), `ApprovalStore`,
   `WakeStore` (wakes, hosts, waiters), `ChatStore` and `NotificationStore` (owner chat, notifications),
   `ActivityStore` (activity and collision notes), `ForgeStore` (webhook ledgers, leases, forge state),
   `StatsStore` (metrics and `/stats` reads). Methods are named for the question or the change
   (`undelivered_for(handle)`, `hand_over(ids, now)`), not for the SQL, and are as coarse as the
   caller needs; queries that several modules ran separately become one method.
3. **Decision logic becomes pure functions:** `route(msg, sessions, rooms) -> Routing`,
   `wake_decision(session, wakes, now) -> WakeAction`. The service method is read, decide, apply: read
   through a trait, call the pure function, apply the result through a trait.
4. **Sync stays sync.** One connection behind a `Mutex`, as today, so locking and ordering do not
   change. `sqlx`/async is rejected: it turns every method and every caller into `async`, a rewrite
   of the crate rather than of the storage layer, and its compile-time query checking works for one
   backend at a time.
5. **Atomicity across areas: `Store::atomic(|tx| ...)`.** The closure gets `&mut dyn Tx`, a supertrait
   of all area traits. The backend runs it in one transaction under the one mutex and commits on
   `Ok`. A trait method called on the `Store` outside `atomic` is its own transaction. The handle
   cannot outlive the closure. Read, decide, apply that must be atomic goes in one `atomic`.
6. **Two implementations; explicit SQL per backend by default:** `storage::sqlite` (today's SQL, moved)
   and later `storage::postgres`. A method carries its own SQL for each backend; a `const` is shared
   only where the text is really identical. A small translator (`?N` to `$N`, `INSERT OR IGNORE` to
   `ON CONFLICT DO NOTHING`, and similar) is allowed *inside `storage::postgres` only*, under three
   conditions: (a) it handles only a listed set of constructs, with a unit test per construct; (b) it
   returns an error for anything else, never a silent pass-through, so a mistranslation cannot reach
   run time unnoticed; (c) any method may bypass it with explicit PostgreSQL SQL when translation would be
   awkward.
7. **Migrations: one ordered list of steps, each step holding its SQLite DDL and its PostgreSQL DDL
   side by side.** A step added without both fails to compile (a struct with two fields, not two
   lists). SQLite keeps `PRAGMA user_version`; PostgreSQL uses a one-row `schema_version` table. Each
   step runs in one transaction (PostgreSQL has transactional DDL).
8. **Tests, three layers:**
   - pure decision functions: unit tests, no database;
   - service logic: unit tests against the in-memory fake (`storage::fake`), whose `atomic` works on a
     copy and swaps it in on `Ok`, so rollback behaves like the real thing;
   - one **contract test suite**, a single set of tests parametrised over backends, run against
     the fake, SQLite and (from step 5 of the plan) PostgreSQL. **It must exercise every
     storage-trait method:** a coverage check (a test that lists the trait methods and fails for one
     with no contract test) is part of the suite. From the PostgreSQL PR on it runs on both backends in
     CI on every PR. It is what keeps the fake and both
     backends in agreement; existing integration tests keep their assertions unchanged.
9. **Waiters** stay polling. The wait logic is a pure function over what `WakeStore` returns
   (live-waiter check, queue expiry, `wake_worthy`). `LISTEN/NOTIFY` is not used: with one
   instance the in-process notifier reaches every page and polling bounds a waiter's latency.
10. **Guard:** `clippy.toml` `disallowed-types` for `rusqlite::Connection`, `Transaction`,
    `Statement`, the `postgres` client types, and `ureq::Agent`/`ureq::Request`, with
    `#[allow(clippy::disallowed_types)]` only inside `storage` and the HTTP adapters (the `ureq`
    spots in `chappe-host` and `chappe-hooks` get a small `HttpClient` trait with a fake, in the same
    spirit). CI already runs clippy with `-D warnings`. It is switched on in the last refactor PR.
11. **PostgreSQL (#126), after the guard:**
    - chosen by `CHAPPE_DB`: a value starting with `postgres://` or `postgresql://` is PostgreSQL,
      anything else is a SQLite path (the default, unchanged). The URL is never logged; logs say only
      "postgres" and the host. TLS as libpq's `sslmode` says; its default, `prefer`, does not verify
      the server's certificate (see Implementation).
    - the synchronous `postgres` crate; one connection behind the same mutex.
    - types: integers are `BIGINT`, booleans stay `0/1` integers, blobs `BYTEA`, ids that are rowids
      are `BIGINT GENERATED BY DEFAULT AS IDENTITY` so the migrate command can copy explicit ids and then
      reset the sequence. Case-insensitive `LIKE` is written explicitly (`lower()`) where used.
    - **one instance only:** a session-level advisory lock is taken at start; a second bus exits with a
      clear error. (SQLite has the file lock.)
    - metrics and `/stats` go through `StatsStore`; the database size is `pg_database_size`.
    - `chappe-bus migrate-db --from <sqlite path> --to <postgres url>` copies table by table in
      dependency order in one transaction, refuses a non-empty target, resets sequences and checks row
      counts per table. It does not touch the source.
    - CI runs the contract suite on PostgreSQL from a service container; a failing or missing
      PostgreSQL fails CI, it is not skipped.

## Implementation

#128 is done; the module map as it stands:

- `crates/chappe-bus/src/storage/mod.rs`: the `Tx` supertrait and the re-exports.
- `storage/{registry,wake,message,approval,notification,activity,forge,stats}.rs`: one area trait
  each, with the plain data it reads and writes. `storage/error.rs`: `StoreError`.
- `storage/sqlite.rs` and `storage/sqlite/`: the SQLite backend and all its SQL. With `StoreError`, which wraps `rusqlite::Error`, the only production code that uses `rusqlite`.
- `storage/schema.rs`: the migrations, one list of steps each with its SQLite and its PostgreSQL DDL.
  The steps that shipped before the PostgreSQL backend have an empty PostgreSQL side; the last of them
  creates the whole PostgreSQL schema (`schema/postgres.rs`).
- `storage/postgres.rs` and `storage/postgres/` (#126): the connection (on a thread of its
  own, because the synchronous `postgres` client cannot be called from inside the service's Tokio
  runtime), the advisory lock, the `schema_version` table and the migrations. Every area trait is
  implemented, in `postgres/{registry,wake,message,approval,notification,activity,forge,stats}.rs`,
  written once over a small `OnClient` trait (the connection, or the open transaction of `atomic`)
  and implemented for both handles by a macro. Counts use `COUNT(*) FILTER` (a `SUM` of `BIGINT` is
  a `NUMERIC` in PostgreSQL, so the one remaining `SUM` is cast back to `bigint`), new ids come from
  `RETURNING id`, lists sort text with `COLLATE "C"`, SQLite's byte order, and the histogram bounds
  of `/metrics` are parameters. The database size of `/metrics` is
  `pg_database_size(current_database())`. The contract suite runs on PostgreSQL for every area, and
  so does the golden test of `/metrics` and `/stats`; a test starts the service's routers on
  PostgreSQL. TLS is rustls (`tokio-postgres-rustls`, the aws-lc-rs provider already in the
  workspace, webpki roots or `sslrootcert`), with libpq's `sslmode` meanings (`postgres/tls.rs`).
  The connection thread connects again after a lost connection, for the next call only, and takes
  the lock and checks the schema again; jobs of an open transaction are pinned to the connection
  it began on, so a cut transaction fails rather than going on, or committing, on a new one; a
  panicking job fails its call only (`postgres/session.rs`). TLS follows libpq's default
  `sslmode=prefer`, which does not verify the server's certificate and falls back to plain text;
  the configuration docs recommend `verify-full` (or at least `require`) for any database reached
  over a network.
- `storage/migrate_db.rs` (#126, step 6): `chappe-bus migrate-db --from <sqlite path>` with the URL
  from `--to`, `--to-env VAR` or `CHAPPE_MIGRATE_TO` (the command line is `src/migrate.rs`). What it
  refuses is a plain function over what it found (`refusal`): a SQLite file of another schema
  version than the build, a target with a schema of another version, a target with rows. It opens
  the SQLite file read-only in one read transaction, connects as the bus does and takes the same
  advisory lock, then, in one PostgreSQL transaction: runs the migrations (as savepoints), copies
  every table of an explicit table and column list in dependency order (rowid order within a table,
  values read as the target column's type, never converted), moves the identity sequences past the
  copied ids (`setval(pg_get_serial_sequence(...), MAX(id))`), compares the row count of every table
  and commits. The copy is explicit SQL, not the area traits: those assign ids and times and apply
  the service's rules, while a copy must keep every row as it is. A test fails when the schema gains
  a table or a column the list does not have; another copies a database with rows in every table
  and checks every row, the service's reads, `/metrics` and `/stats` on both, and that new ids go on
  after the copied ones.
  `storage/engine.rs`: the backend `Store` runs on, chosen by `CHAPPE_DB`.
- `storage/fake.rs` and `storage/fake/`: the in-memory fake.
- `storage/contract.rs` and `storage/contract/`: the contract suite, run on SQLite, the fake and PostgreSQL (tests only).
- `crates/chappe-hooks/src/http.rs`, `crates/chappe-host/src/http.rs`: the `HttpClient` trait, its
  `ureq` adapter and a fake. The only production code that uses `ureq`.

The guard is `clippy.toml` at the workspace root (`disallowed-types`, `disallowed-methods`,
`disallowed-macros`). Exemptions are `#[allow]` on the narrowest item, each with a reason: the
`sqlite` and `postgres` modules, the two `UreqClient` adapters, and test code that seeds or reads rows
directly or calls a running server (test modules, the contract suite, two end-to-end helpers). The `postgres`
client types are in the guard.

## Plan: separate pull requests

1. This ADR.
2. `storage` skeleton: connection, pragmas, migrations (the paired-step list), `Tx`/`atomic`, the fake's
   skeleton and the contract-suite harness.
3. One area per PR behind its trait, SQL moved, pure decisions extracted with fake-backed tests, no
   behaviour change, assertions of existing tests untouched: registry and tokens; wakes, hosts and the
   waiter; messaging (rooms, messages, deliveries, threads, inbox, DMs, routing, steward); approvals,
   chat, notifications, activity and collision; forge; metrics and `/stats`; the `ureq` clients.
4. The clippy guard.
5. PostgreSQL implementation, config switch, advisory lock, CI service container, contract suite on both.
6. `migrate-db`.
7. Docs: configuration, migration steps, backup advice for both backends.

A PR that cannot pass without editing an assertion changed behaviour; fix the PR, not the test.

## Consequences

- More code at the start (traits, fake, contract tests) in exchange for tests that need no database,
  one place to change for a schema or backend change, and a second backend that is an implementation,
  not a rewrite.
- Per-backend SQL is duplicated on purpose. The contract suite is the price and the safety.
- No error is swallowed inside an `atomic` closure: on PostgreSQL a failed statement aborts the
  whole transaction, so a swallowed error would lose the rest of the work. Best-effort side effects
  (a log row, a metric) run after the commit.
- The `atomic` closure holds the connection mutex for its duration, as code holding a `conn()` guard
  across statements does today; long work inside it is a review smell.
- A synchronous PostgreSQL client behind a mutex serialises queries as SQLite does; a network round
  trip per query replaces a function call. A pool is possible later because the trait hides the
  connection. Several instances at once stay out of scope (leader election, waiter and wake review).
