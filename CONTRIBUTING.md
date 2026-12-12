# Contributing to chappe

Thanks for helping. Bug reports, feature requests and pull requests are welcome.

- **Bugs and ideas:** open an [issue](https://github.com/ansromanov/chappe/issues/new/choose).
- **Security problems:** report them privately, see [SECURITY.md](SECURITY.md).
- **Code:** read on.

## Set up

You need a recent stable Rust toolchain ([rustup](https://rustup.rs)) and [just](https://github.com/casey/just)
(optional: `just` only wraps the commands below). There is nothing else to install: the service
uses an embedded SQLite and the owner's page has no front-end build.

```sh
git clone https://github.com/ansromanov/chappe && cd chappe
cargo build                 # the three binaries, in target/debug
just check                  # the same gate as CI (see below)
```

To try the service by hand, follow the [quick start](README.md#quick-start-five-minutes-one-machine)
with `cargo run -p chappe-bus` and `cargo run -p chappe-hooks --` in place of the installed commands.

## The gate

CI runs these four checks; run them before you open a pull request (`just check` does all of them):

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
python3 scripts/check-file-size.py       # production files stay at or below 800 lines
```

The whole workspace builds and tests on Linux, macOS and Windows.

Clippy also keeps `rusqlite` inside the storage backend and `ureq` inside the HTTP adapters
(`clippy.toml`, [ADR 0004](docs/adr/0004-storage-interface.md)): other code uses the storage traits
and `HttpClient`.

## Tests

Start with a failing test, then change the code until it passes. Unit tests sit in a `tests.rs` or
`tests/` next to the module they cover. A change to production code (`crates/**.rs`) needs a change
to a test; if it cannot have one (a pure move, a comment), write `[skip-tests: reason]` in the pull
request description. Tests use made-up values, never real paths, host names or tokens.

## Labels on issues

Maintainers mark issues with three labels that say who may act on them:

- `ready`: reviewed, can be taken into work.
- `needs-human-review`: needs a decision from the maintainer (see the comment) before anyone builds it.
- `blocked`: waiting for something that is not in this issue.

Open a task with the [task template](.github/ISSUE_TEMPLATE/task.md): the result, the acceptance
criteria, how to verify, the dependencies, the priority and the model tier.

## Pull requests

- Work on a branch, never on `main`; every change is a pull request with green CI.
- Title: a [Conventional Commit](https://www.conventionalcommits.org) (`feat: ...`, `fix: ...`,
  `docs: ...`, `refactor: ...`, `ci: ...`, `chore: ...`). The changelog and the version of the next
  release are generated from them.
- A larger pull request (more than 200 changed lines, or more than 10 files) links an issue with
  `Closes #N`; open the issue first if there is none.
- Update the documentation (README, `docs/`) in the same pull request as the behaviour.
- Do not bump versions or edit `CHANGELOG.md`: see below.

## Releases

Releases are made by automation; the maintainer decides when to publish. Once a day a workflow opens
or updates the pull request `chore(release): vX.Y.Z` from the commits since the last tag, and merging
it publishes the release. Details: [RELEASING.md](RELEASING.md).

## Good first issues

Look for the label [good first issue](https://github.com/ansromanov/chappe/labels/good%20first%20issue).
Say in the issue that you take it so nobody works on the same thing. Ideas beyond the roadmap are
welcome, but the closed list of occasions, the fixed message format and the budgets are the point of
the project: a change that makes it easier to say more is a change of the design, so open an issue
first. Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).

## Fuzzing

The parsers that read comments of the forge (`parse_lease`, `parse_claim`, `parse_utc` in
`crates/chappe-bus/src/forge/`) are fuzzed with [cargo-fuzz](https://rust-fuzz.github.io/book/cargo-fuzz.html)
(needs nightly Rust). Run a target for a while:

```sh
cargo install cargo-fuzz --locked
cd fuzz && cargo +nightly fuzz run parse_lease -- -max_total_time=120
```

A panic, hang or overflow is a bug: open an issue, add the minimised input (`fuzz/artifacts/...`) as a
regression test next to the parser, then fix it. `fuzz.yml` runs each target for 60 s on pull requests
that touch the parsers and for 10 min every week; it is not a required check. Seed inputs live in
`fuzz/corpus/<target>/seed-*`.

By contributing you agree that your contribution is licensed under the same terms as the project
(MIT OR Apache-2.0).
