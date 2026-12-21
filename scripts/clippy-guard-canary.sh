#!/usr/bin/env bash
# Proves that the clippy guard of `clippy.toml` (ADR 0004, decision 10) still fires: a changed
# entry, a renamed path or a clippy upgrade could turn it off silently, and a green clippy step
# would say nothing about it.
#
#   scripts/clippy-guard-canary.sh
#
# It copies the workspace's sources into a temporary directory (the checkout is never
# modified), adds the modules of `scripts/clippy-guard-canary/` to `chappe-bus` and
# `chappe-hooks` there, runs clippy on that copy and requires it to fail with a
# `disallowed_*` error for every expected path. The expected list below is the guard: an
# entry removed from `clippy.toml` fails here, and so does an entry added there without
# being added here and used in the canary. The copy shares the checkout's `target/`, so a
# preceding clippy run's dependencies are reused.
set -euo pipefail

expected=(
    postgres::Client
    postgres::Config
    postgres::GenericClient
    postgres::NoTls
    postgres::Row
    postgres::RowIter
    postgres::Statement
    postgres::Transaction
    postgres::types::FromSql
    postgres::types::ToSql
    postgres::types::Type
    rusqlite::CachedStatement
    rusqlite::Connection
    rusqlite::OptionalExtension
    rusqlite::OptionalExtension::optional
    rusqlite::Row
    rusqlite::Rows
    rusqlite::Savepoint
    rusqlite::Statement
    rusqlite::Transaction
    rusqlite::named_params
    rusqlite::params
    rusqlite::params_from_iter
    tokio_postgres_rustls::MakeRustlsConnect
    ureq::Agent
    ureq::Body
    ureq::Error
    ureq::RequestBuilder
    ureq::delete
    ureq::get
    ureq::head
    ureq::patch
    ureq::post
    ureq::put
)

root="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
failed=0

# The list here and the paths in clippy.toml must be the same set.
configured="$(grep -o 'path = "[^"]*"' "$root/clippy.toml" | cut -d'"' -f2 | LC_ALL=C sort)"
listed="$(printf '%s\n' "${expected[@]}" | LC_ALL=C sort)"
if [ "$configured" != "$listed" ]; then
    echo "clippy-guard-canary: clippy.toml and the expected list differ (< clippy.toml, > expected):" >&2
    diff <(printf '%s\n' "$configured") <(printf '%s\n' "$listed") >&2 || true
    failed=1
fi

cp "$root/Cargo.toml" "$root/Cargo.lock" "$root/clippy.toml" "$work/"
cp -R "$root/crates" "$work/crates"
# `include_str!` in the hooks crate reads files from outside `crates/`.
cp -R "$root/adapters" "$work/adapters"
for crate in bus hooks; do
    cp "$root/scripts/clippy-guard-canary/$crate.rs" "$work/crates/chappe-$crate/src/clippy_guard_canary.rs"
    printf '\nmod clippy_guard_canary;\n' >>"$work/crates/chappe-$crate/src/lib.rs"
done

status=0
out="$(cd "$work" && CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}" cargo clippy \
    --locked --keep-going --message-format=short -p chappe-bus -p chappe-hooks --lib \
    -- -D warnings 2>&1)" || status=$?

if [ "$status" -eq 0 ]; then
    echo "clippy-guard-canary: clippy passed on the canary; the guard does not fire" >&2
    failed=1
fi
for path in "${expected[@]}"; do
    if ! grep -Eq "use of a disallowed (type|method|macro) \`$path\`" <<<"$out"; then
        echo "clippy-guard-canary: not reported: $path" >&2
        failed=1
    fi
done

if [ "$failed" -ne 0 ]; then
    echo "--- clippy output ---" >&2
    printf '%s\n' "$out" >&2
    exit 1
fi
echo "clippy-guard-canary: all ${#expected[@]} disallowed paths reported"
