#!/usr/bin/env bash
# Writes the release version X.Y.Z into the version files; scripts/release-pr.sh calls it.
set -euo pipefail
v="${1:?usage: set-version.sh X.Y.Z}"
# The three crates share [workspace.package] version.
perl -0pi -e 's/(\[workspace\.package\][^\[]*?\nversion = ")[^"]+"/${1}'"$v"'"/' Cargo.toml
cargo update --workspace --quiet
