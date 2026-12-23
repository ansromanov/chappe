# AGENTS.md — chappe

> Canonical instructions for this repository, read by Claude Code, Codex and other
> agents. Keep it short: no file tree and no symbol index, they rot. Use `ls`, `grep`
> and the module docs instead.

chappe is the coordination chat for AI agents: a quiet message bus, a session registry and forge webhooks. Licence: MIT OR Apache-2.0. This repository is public: nothing private
(credentials, host names, internal paths, other people's licensed material) goes in.

## Layout

- `crates/chappe-bus` — the server: message log, registry, owner's page (plain HTML, no front-end build), webhook receiver. One static binary.
- `crates/chappe-host` — the daemon on each machine that wakes idle sessions.
- `crates/chappe-hooks` — the `chappe` client command and the Claude Code hooks.
- `adapters/`, `deploy/` — per-tool adapters, systemd/launchd units, Dockerfile, Helm chart.

## Rules worth knowing

- The service enforces the rules, not the agents' manners: messages come from a closed list of occasions with a fixed format and budgets. Do not add free text or a way to greet, thank or report progress.
- The forge stays the record; the chat is a view and a conversation.
- The owner's page needs no build step.
- Storage is SQLite or PostgreSQL (`CHAPPE_DB` as a URL); `chappe-bus migrate-db` copies a SQLite database into PostgreSQL. Everything goes through the storage traits of [ADR 0004](docs/adr/0004-storage-interface.md), with explicit SQL per backend in `storage/sqlite` and `storage/postgres`. A storage change touches both backends and the contract suite (`storage/contract`), which runs on SQLite, the fake and PostgreSQL. The PostgreSQL tests need `CHAPPE_TEST_POSTGRES_URL` (a throwaway server whose user may create databases); without it they skip locally but fail in CI on Linux.
- Database and HTTP code stays in its adapters (ADR 0004): `rusqlite` and `postgres` only in `chappe-bus` `storage` (the `sqlite` and `postgres` backends and `migrate_db`; `StoreError` wraps their errors), `ureq` only in the `http.rs` adapters. Everything else goes through the storage traits and `HttpClient`. `clippy.toml` enforces it; an `#[allow(clippy::disallowed_*)]` goes on the narrowest item and carries a reason. `scripts/clippy-guard-canary.sh` (CI) proves the guard still fires: a new `clippy.toml` entry goes into its expected list and a use of it into `scripts/clippy-guard-canary/`.

## Gate

Run this before opening a pull request. CI runs the same checks.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
scripts/clippy-guard-canary.sh
cargo test --workspace --locked
python3 scripts/check-file-size.py
```

A change to the owner's pages also runs the browser test, which needs Playwright for Python
(`pip install playwright==1.66.1 && playwright install chromium-headless-shell` in a virtual
environment): `cargo build -p chappe-bus && python3 scripts/browser_test.py`. It opens every page
of the router; add a new page to its list.

The whole workspace builds and tests on Windows too (CI has a `windows-latest` job; a pull request runs Linux only, main runs all three OSes, and the label `ci:full` runs all three on a pull request - use it for a change that touches platform code). Tests that need a
shell script or a POSIX path are `#[cfg(unix)]` and say why.

## Testing

Every feature and fix starts with a failing test: write the test, run it and see it fail, then change the
code until it passes. CI (`scripts/require-tests.py`) fails a pull request that changes production code
without changing a test; for a change that cannot have one (a pure move, a comment), write
`[skip-tests: <reason>]` in the pull request description.

Unit tests sit in a `tests.rs` or `tests/` next to the module they cover (for example `messaging/tests.rs`); keep new tests there. Tests must not contain real paths, host names or tokens: use made-up values. Add or update tests with every behaviour change; say in the pull request why
something cannot be tested.

## Workflow

- Work in a git worktree on a branch, never on `main`. Fetch and base the branch on the latest `origin/main`.
- `main` is protected: every change is a pull request with green CI. Never push to `main`.
- A large pull request (more than 200 changed lines without lockfiles, or more than 10 files) links an issue:
  `Closes #N`. Open the issue yourself when there is none, and also for a problem you find during other
  work or a request made in chat. CI checks it (`scripts/require-issue.py`); Dependabot is exempt.
- Open the pull request first, without auto-merge: `gh pr create --title "fix: what changed" --body-file body.md`.
  Run `/code-review` on it and fix the confirmed findings and push. Then mark the review done with a
  comment that names the current head:
  `gh pr comment <url> --body "<!-- code-review: done --> head $(git rev-parse HEAD): findings fixed"` (run from the branch's checkout, after the push).
  Only then turn auto-merge on: `gh pr merge --auto --squash`. If a session ends before that, the
  `rearm` job of the shared library (it runs on a push to main, on the marker comment, after CI and every six hours; `dependabot-automerge.yml`) arms a pull request whose owner's marker
  names its current head, or merges it at once when it is already mergeable; a new commit voids the marker.
  To hold a marked pull request, convert it to a draft (turning auto-merge off is not enough). Then handle the review-bot threads (`gh-pr-threads wait|list|resolve`) and follow
  `gh pr checks --watch`. Never merge by hand or with `--admin`. Small tasks of one subsystem go into one pull
  request (`Closes #A`, `Closes #B`). Dependabot's pull requests get auto-merge from
  `dependabot-automerge.yml`; the same workflow arms a marked pull request as the owner (`RELEASE_TOKEN`).
- The review is the author's own `/code-review` and the marker comment above. The required check `code-review`
  (`.github/workflows/code-review.yml`, from `ansromanov/ci-workflows`) is green only when the marker names the
  current head; a review bot may comment but does not gate the merge.
- Commit messages and pull request titles are [Conventional Commits](https://www.conventionalcommits.org)
  (`feat:`, `fix:`, `docs:`, `refactor:`, `ci:`, `chore:`); the changelog and versions come from them.
- Files stay at or below 800 production lines (`scripts/check-file-size.py`). Split the module; never raise
  the limit or add to `scripts/file-size-baseline.txt` (it can only shrink).
- Update the documentation in the same pull request as the behaviour: README.md and `docs/`.
- Releases are automatic except the decision to publish: once a day and on demand (never on every push), `release-pr.yml`
  keeps the pull request `chore(release): vX.Y.Z` up to date (the version and the notes come from the
  Conventional Commits). The owner merges it to publish. Never bump the version or write release notes by hand.
  See [RELEASING.md](RELEASING.md).
- Never commit secrets. CI scans for them; a finding is a blocker, not noise.
