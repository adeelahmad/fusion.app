#!/usr/bin/env bash
# cargo fmt over every Rust workspace (each rust/<crate>, and desktop). `--check` changes nothing and fails,
# naming the workspace, when one isn't formatted (CI's Commits workflow and `make fmt-check` run that).
#   scripts/fmt.sh            format them all
#   scripts/fmt.sh --check    check them all
set -uo pipefail
cd "$(git rev-parse --show-toplevel)"
command -v cargo >/dev/null || { echo "cargo isn't installed: https://rustup.rs" >&2; exit 1; }
bad=0
for toml in rust/*/Cargo.toml desktop/Cargo.toml; do
  ws=${toml%/Cargo.toml}
  if [ "${1:-}" = --check ]; then
    if ! out=$(cargo fmt --manifest-path "$toml" --check 2>&1); then
      echo "$ws isn't formatted. Run: scripts/fmt.sh (or cargo fmt --manifest-path $toml)" >&2
      printf '%s\n' "$out" | grep '^Diff in' | sed 's/^/  /' >&2
      bad=1
    fi
  else
    cargo fmt --manifest-path "$toml" || bad=1
  fi
done
[ "${1:-}" = --check ] && [ $bad = 0 ] && echo "Every Rust workspace is formatted."
exit $bad
