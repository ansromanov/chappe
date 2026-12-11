# ADR 0004: Persistence behind a storage interface

Status: proposed (2026-12). Issue: [#128](https://github.com/ansromanov/chappe/issues/128). Blocks [#126](https://github.com/ansromanov/chappe/issues/126) ([ADR 0005](0005-postgres-storage.md)).

## Context

`rusqlite` is used directly in about 20 modules of `chappe-bus` (~250 call sites). Every module
writes its own SQL against a `Connection` it gets from `Store::conn()` (one `Mutex<Connection>`).
Consequences:

- Decisions (who receives a message, when a session is woken, what an approval allows, which
  collisions are told) are mixed with queries, so they can only be tested with a real database.
- Knowledge of the schema is everywhere; a schema change touches many files.
- A second backend (#126) would mean rewriting every module.

Facts about the code that shape the decision:

- All of it is synchronous; handlers call `Store` methods directly. Waiters are clients that poll
  `POST /v1/wait`; there is no database notification anywhere.
- Several operations are one transaction over more than one area (sending a message writes the
  message, its deliveries, rejections and counters; closing an ask touches messages and
  deliveries; a wake touches sessions and wakes).

## Decision

1. **A `storage` module owns the connection, schema, migrations and all SQL.** Nothing else imports
   `rusqlite`. A clippy `disallowed-types` rule on `rusqlite::Connection`, `Transaction` and
   `Statement`, with `#[allow(clippy::disallowed_types)]` only inside `storage`, enforces it in CI (it
   already runs clippy with `-D warnings`). The rule lands in the last refactor PR, when it can pass.
2. **Traits by area, not one trait.** `RegistryStore` (sessions, tokens), `MessageStore` (rooms,
   messages, deliveries, threads, inbox, rejections), `ApprovalStore`, `WakeStore` (wakes, hosts,
   waiters), `ChatStore` (owner chat, notifications), `ForgeStore` (webhook ledgers, leases, forge
   state), `StatsStore` (the metrics and `/stats` reads). A trait has the methods its area's code
   needs, named for the question or change (`undelivered_for(handle)`, `hand_over(ids, now)`), not
   for the SQL.
3. **Decision logic becomes plain functions** over plain data: `fn route(msg, sessions, rooms) ->
   Routing`, `fn wake_decision(session, wakes, now) -> WakeAction`. The shape of an operation is
   *read, decide, apply*: the service method reads what it needs through a trait, calls the pure
   function, and applies the result through a trait. The pure functions have unit tests with no
   database at all.
4. **Sync stays sync.** The traits are synchronous and take `&self` (`Send + Sync`). The store keeps
   one connection behind a mutex, as today; there is no behaviour change in locking or ordering.
5. **Atomicity across areas: `Store::atomic(|tx| ...)`.** The closure gets `&mut dyn Tx`, where
   `Tx` is a supertrait of all area traits. The SQLite implementation runs the closure inside one
   transaction under the one mutex and commits when it returns `Ok`. Calling a trait method on the
   `Store` itself (outside `atomic`) is its own transaction. The caller never holds a handle that
   outlives the closure, so a transaction cannot leak across an `.await` or a lock. Read-decide-apply
   that must be atomic goes inside one `atomic`.
6. **An in-memory fake** (`storage::fake`) implements the same traits over plain collections. Its
   `atomic` works on a copy and swaps it in on `Ok`, so rollback behaves like the real one. Unit tests
   of routing, wakes and approvals use it. The SQLite implementation keeps its own integration
   tests, and a shared contract-test suite (one body, run against both) checks that the fake does
   what SQLite does for every trait method, so the fake cannot drift.
7. **Waiters** stay polling. The wait logic is a pure function over what `WakeStore` returns
   (`wake_worthy`, the live-waiter check, the queue expiry); the poll handler is a thin read, decide,
   apply. Nothing about waiting enters the traits beyond reads and writes of wake state.
8. **Migrations and schema** move into `storage` unchanged (`MIGRATIONS`, the `user_version`
   counter). ADR 0005 changes how they are expressed for a second backend; this ADR does not.
9. **Metrics and `/stats`** read through `StatsStore`; the 10 s scrape cache stays in `metrics`.

## Plan: one area per pull request, no behaviour change

Order is leaves first so each step compiles and passes the unchanged suite:

1. `storage` skeleton: move connection opening, pragmas, migrations, `Tx`/`atomic`, the fake's
   skeleton and the contract-test harness. `Store` delegates.
2. Registry and tokens.
3. Wakes, hosts and the waiter.
4. Messaging: rooms, messages, deliveries, threads, inbox, DMs, routing, steward.
5. Approvals, owner chat, notifications, activity and collision.
6. Forge: ledgers, leases, webhooks.
7. Metrics and `/stats`.
8. The clippy guard. After this, `rusqlite` is a dependency of `storage` alone.

Each PR: move the SQL, add the trait methods, extract the pure decision where there is one and give it
a unit test against the fake, and leave existing test assertions untouched. A PR that cannot pass
without editing an assertion is a sign the move changed behaviour and is fixed, not the test.

## Acceptance (from the issue)

- No `rusqlite` outside `storage`, enforced in CI.
- Routing, wakes and approvals decisions have unit tests against the fake.
- Existing integration tests pass with no edits to their assertions.

## Consequences

- More code at the start (traits, fake, contract tests) in exchange for tests that do not need a
  database and one place to change for a schema or backend change.
- Coarse trait methods mean a few more lines per operation than a raw query, and the contract
  suite is a real maintenance cost; it is what keeps the fake honest.
- The `atomic` closure holds the connection mutex for its duration, exactly as the code does today
  when it holds a `conn()` guard across statements; long work inside it is a review smell.
