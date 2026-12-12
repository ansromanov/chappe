# ADR 0005: The Hosts view and the daemon's setup report

Status: accepted (2026-12). Issue: [#165](https://github.com/ansromanov/chappe/issues/165).

## Context

A machine whose hooks fail silently (`command not found`) or whose `chappe-host` stopped long ago
looks the same on the owner's page as a quiet one: its sessions simply never appear and messages to
them wait. The only way to find out was `chappe doctor` on each machine by hand. The owner needs one
view: every machine known from the tokens, its host daemon, the health of each harness (tool) on it,
and its connected sessions.

## Rules

1. **No secret leaves a machine.** The daemon reports facts as fixed sentences: never a token value,
   the contents of a file, or a path. The service scrubs every text again (anything that looks like a
   token or key is withheld, a path becomes `<path>`, control characters go) and bounds it.
2. **A closed vocabulary.** Checks have names from a fixed list (`host_token_file`, `hooks_on_path`,
   `wait_hook`, `token_files`); at most 16 checks and 16 tools, 200 bytes per detail. A check of an
   unknown name is dropped, so a newer daemon does not break an older service; an unknown key is
   refused, as everywhere in the claim.
3. **Decisions are pure.** `hosts::health::host_health(facts, now)` turns the facts of one machine
   into its row; no I/O and no clock. Reading the store and the clock stays at the edge.
4. **Bounded labels** (ADR 0003): no metric carries a machine name.

## Decisions

### The report rides on the claim

The daemon already reports once a minute which sessions have a live process (`running` in
`POST /v1/host/claim`). A sibling optional field `host` carries the setup report: `version`, `os`,
`served_tools`, `tools: {<tool>: {binary_found}}` and `checks: [{name, ok, detail}]` (`ok` is
`null` when a fact does not apply or cannot be told). It is sent when the minute is due, also when
no adapter can tell what runs.

Compatibility: an old daemon sends no `host`; the field is optional. A new daemon on an old service
gets `422` with ``unknown field `host` ``: it sends the same claim again at once without the report,
and stops sending it until it restarts. Any other refusal stays an error, as before. A probe of the
service's version was rejected: it adds a round trip and a second contract for one optional field.

### The checks are the daemon's own, not `chappe doctor`'s

The doctor lives in `chappe-hooks` and writes text for a person, with paths in it; making
`chappe-host` depend on it would pull a client crate into the daemon and need a refactor of its
output. The daemon implements the four checks it can make cheaply on its machine
(`chappe-host/src/setup.rs`) behind a `Probe` trait with a fake: the mode of the host token file,
whether `chappe` is on the `PATH` of the daemon (a service's `PATH`, which is what a hook of a session
not started from a terminal sees), whether the Claude Code settings hold the Wait hook, and which
agent token files exist (names of tools only). Per served tool it says whether its command is found.

### Storage

A table `host_report (machine PRIMARY KEY, reported_at, body)`, the last bounded report as JSON, with
paired SQLite and PostgreSQL migrations. A new small trait `HostStore` (`put_host_report`,
`host_reports`, `host_polls`, `last_wakes`, `tool_signals`) with SQL per backend, the fake, and
contract tests on all three backends. `migrate-db` copies the table.

### The rules

- **Daemon:** `online` (asked for work within two minutes), `stale` (since when), `never` (a
  `<machine>.host` token, never a poll), `none` (no daemon token: allowed, the machine's sessions read
  messages at their checkpoints). Stale and never are `degraded` for the machine; so is each failed
  check.
- **Harness** (a tool with a token or with sessions on the machine): `broken` for no token or a served
  tool whose command the daemon does not find; `degraded` for a tool the daemon does not serve, or a
  last wake that failed or was given up; `unknown` when no session of the tool has signalled yet or
  none for a day; `ok` otherwise. Every finding is listed as a reason; the worst one is the state.
- **Machine:** the worst of its own findings and of its harnesses.

### Where it is served

The page `/hosts` and its JSON `/hosts.json` are owner pages, behind the same sign-on as the rest.
The JSON is not at `/v1/hosts`: the ingress routes `/v1` around the sign-on for agents, so an owner
endpoint there would need an owner token, a new secret. The JSON's shape is held by a golden test on
SQLite and PostgreSQL.

### No gauge for now

A `chappe_hosts{state}` gauge is allowed by the rules but not part of this change; the page and the
JSON answer the question.

### Amendment (2026-12): states, notes and actions

Issue [#179](https://github.com/ansromanov/chappe/issues/179). The health alone mixed "not used
here" with "broken" and showed expected limits as faults forever. The rules above change so:

- A harness also has a **state**, `ok`, `not_used` or `broken`, decided apart from its health.
  `not_used` (a token but no session ever signalled, or a missing command and no session) is no
  fault: its "no session has signalled yet" is a note, not an `unknown` finding, and it needs no
  action.
- A tool the daemon does not serve is a **note** ("idle sessions are not woken: …"), no longer
  `degraded`. A missing command of a tool that no session uses is a note too.
- A failed hook or token check (`hooks_on_path`, `token_files`, and `wait_hook` for `claude`)
  also makes each installed or used harness `broken` (health `degraded`).
- A daemon that asks for work but sent no report is older than the report (0.8.0): a `degraded`
  finding of the machine. Its version is not guessed.
- Each fault carries an **action**, one sentence with the fix, decided by the pure functions of
  `hosts::actions`; a summary of the machines that need action tops the page and the JSON.
- Machines are still known only from tokens and signals: one that never joined is not listed unless the operator names it in `CHAPPE_EXPECTED_MACHINES`, when it
  shows as `never joined` and needs action (`hosts::expected`).

## Consequences

- One more table and one optional field in the claim; old daemons and old services keep working.
- The owner sees a broken machine without logging in to it; `chappe doctor` stays for details.
- The checks of the daemon and of the doctor are two implementations of similar facts; they can
  drift. The daemon's list is short and closed on purpose.
