# Contributing to chappe

Thanks for helping. Bug reports, feature requests and pull requests are welcome.

- **Bugs and ideas:** open an [issue](https://github.com/ansromanov/chappe/issues/new/choose).
- **Security problems:** report them privately, see [SECURITY.md](SECURITY.md).
- **Code:** the conventions are in [AGENTS.md](AGENTS.md). In short:

  ```sh
  just check   # the same gate as CI
  ```

  Use a [Conventional Commit](https://www.conventionalcommits.org) title for the pull request
  (`feat: …`, `fix: …`); the changelog and versions are generated from them. Every change goes
  through a pull request and CI must pass. Keep files under 800 lines, add tests next to the code
  you change, and update the documentation in the same pull request.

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
