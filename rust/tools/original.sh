#!/bin/sh
# Starts the original (Python) pytts API on $PORT for rust-anything: app record, app replay and the
# Rust front door's fallback. The catalogue is rust-anything's fresh copy of rust/fixture/home when there
# is one; the recordings are copied afresh to where the catalogue has them (make_fixture.py, MEDIA).
#
# The recordings go to PARITY_FIXTURES/pytts-rust-fixture/media (/home/claude/scratch/fixtures when
# PARITY_FIXTURES is unset), never /tmp; shift_fixture_dates.py points the fresh copy's catalogue there.
# The recording named /tmp/pytts-rust-fixture/media: the replay's normalizers take either.
set -e
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
home="$PWD/rust/fixture/home"
[ -d "$home" ] || home="$repo/rust/fixture/home"
fixtures=${PARITY_FIXTURES:-/home/claude/scratch/fixtures}
export PARITY_FIXTURES="$fixtures"
# a fresh copy's own dates move to today (the answers that count days back from today stay the same),
# and its recordings' paths to where they're copied
if [ "$home" != "$repo/rust/fixture/home" ]; then
  "${PYTTS_PYTHON:-python3.11}" -I "$here/shift_fixture_dates.py" "$home/pytts.db"
fi
media=$fixtures/pytts-rust-fixture/media
rm -rf "$fixtures/pytts-rust-fixture"
mkdir -p "$media"
cp -p "$repo"/rust/fixture/media/* "$media"/
unset PYTTS_AI_API_KEY OPENAI_API_KEY PYTTS_CONFIG WFT_CONFIG PYTTS_SUPERVISOR
export PYTTS_HOME="$home" PYTTS_RCLONE="$repo/tests/bin/rclone" PYTHONPATH="$repo" PYTTS_FRONT_DOOR=0
export PATH="$repo/tests/bin:$PATH"
exec "${PYTTS_PYTHON:-python3.11}" -P -m pytts api --port "${PORT:?PORT is not set}"
