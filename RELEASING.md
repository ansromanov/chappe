# Releasing

Releases are automatic except the decision to publish.

1. Once a day (03:00 UTC) and on demand, `.github/workflows/release-pr.yml` runs `scripts/release-pr.sh`;
   it does not run on every push. An agent dispatches it by hand (`gh workflow run release-pr.yml`,
   with `-f dry_run=true` to only print the plan) only when a release is due, and says why.
   It takes the next version from the Conventional Commits since the last tag (`feat` bumps the
   minor version, `fix` and `perf` the patch version; while the version is `0.x` a breaking change
   bumps the minor version too), writes it with `scripts/set-version.sh`, adds the new section to
   `CHANGELOG.md` with `git-cliff`, and opens or updates the pull request `chore(release): vX.Y.Z`
   whose description is the release notes. With nothing releasable since the last tag there is
   no such pull request.
2. **The owner merges that pull request to publish.** `release-tag.yml` tags the merge commit,
   and the tag starts `.github/workflows/release.yml`, which builds and publishes the release.

Nobody bumps a version, writes release notes or pushes a tag by hand. The workflows use the
repository secret `RELEASE_TOKEN` (a fine-grained token with contents and pull-request write
access): a pull request or tag pushed with the default `GITHUB_TOKEN` starts no workflows.

If `release.yml` fails, fix the cause and re-run it from the Actions tab; release the next patch
version if something was already published.

## What `release.yml` does

After the tag, the workflow

- checks that the tag is `vX.Y.Z` and that every crate is at `X.Y.Z`, and runs `fmt`, `clippy`
  and the tests once more;
- builds `chappe`, `chappe-bus` and `chappe-host` for Linux (musl, static) and macOS, on `x86_64`
  and `aarch64`, and packs them as `chappe-<os>-<arch>.tar.gz`; for Windows (`x86_64`) it packs
  `chappe-windows-x86_64.zip` with the `.exe` files;
- publishes the container image `ghcr.io/<owner>/chappe-bus` (tags `X.Y.Z`, `X.Y`, `latest`, for
  `linux/amd64` and `linux/arm64`, made from the binaries above) and the Helm chart
  `oci://ghcr.io/<owner>/charts/chappe-bus` (chart and app version `X.Y.Z`);
- creates the GitHub release with the archives, `SHA256SUMS` and notes written by `git-cliff` from
  the commits (see `cliff.toml`). `install.sh` reads these files.

The image and the GitHub release do not wait for macOS. A separate job adds the two macOS files and
their checksums to the release once they are built; it may fail without failing the run. Until then
`install.sh` on a Mac says that this version is not built yet and keeps the installed one.
