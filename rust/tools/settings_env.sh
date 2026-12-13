#!/bin/sh
# Runs a command (rust-anything record / diff / bench / gate for the settings, ports and catalogue units)
# with the environment their recordings were made in: a fresh copy of rust/fixture-settings as PYTTS_HOME's
# parent, fixed PYTTS_ROOT and PYTTS_CACHE, no other PYTTS_, FUSION_ (which win over PYTTS_, ADR-026) or WFT_ variables, and the time zone they were
# recorded in (the catalogue's local times and file stamps depend on it). The fixed folder keeps paths in
# answers the same.
#
# The folder is PARITY_FIXTURES/pytts-rust-settings (/home/claude/scratch/fixtures when PARITY_FIXTURES is
# unset), never /tmp. The recordings were made in /tmp/pytts-rust-settings and name it: the bridges map
# between the two (rust/settings/src/port.rs, rust/store/src/port.rs), so they compare as they were made.
# A TMPDIR (TMP, TEMP) that is unset or in /tmp becomes the folder's tmp/, for everything run under it.
set -e
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
fixtures=${PARITY_FIXTURES:-/home/claude/scratch/fixtures}
work=$fixtures/pytts-rust-settings
rm -rf "$work"
mkdir -p "$work/root" "$work/cache" "$work/bin" "$work/tmp"
# rust-anything runs `python3`: the one pytts runs on (PYTTS_PYTHON names another)
ln -s "${PYTTS_PYTHON:-/usr/bin/python3.11}" "$work/bin/python3"
cp -rp "$repo/rust/fixture-settings/home" "$work/home"
cp -rp "$repo/rust/fixture-settings/configs" "$work/configs"
cp -rp "$repo/rust/fixture-settings/checkout" "$work/checkout"
cp -rp "$repo/rust/fixture-settings/checkout2" "$work/checkout2"
for v in $(env | sed -n 's/^\(\(PYTTS\|FUSION\|WFT\)_[A-Za-z0-9_]*\)=.*/\1/p'); do unset "$v"; done
export PYTTS_HOME="$work/home" PYTTS_ROOT="$work/root" PYTTS_CACHE="$work/cache" PATH="$work/bin:$PATH"
export PARITY_FIXTURES="$fixtures"
case "${TMPDIR:-/tmp}" in /tmp | /tmp/*) export TMPDIR="$work/tmp" ;; esac
case "${TMP:-/tmp}" in /tmp | /tmp/*) export TMP="$work/tmp" ;; esac
case "${TEMP:-/tmp}" in /tmp | /tmp/*) export TEMP="$work/tmp" ;; esac
export TZ=Australia/Melbourne
exec "$@"
