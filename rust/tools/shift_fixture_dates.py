"""Moves the catalogue's own times in a fresh copy of the fixture to just before now, so the answers that count
days back from today (analytics, the performance charts) and those that sort by time (recent activity,
versions) find the fixture's work where the recording did: the fixture was built at once (its newest
media.first_seen), and every catalogue time from a week before that on moves by whole seconds so the newest
lands a minute before now, still today. The recordings' own dates (media.dated, 2023-2024) stay as they are.
Whole seconds keep each time's digits (the same fraction), so answers keep their lengths. The catalogue's
revision counter (bumped by triggers) is put back.

    python3.11 -I rust/tools/shift_fixture_dates.py <fresh copy>/pytts.db

original.sh runs it on rust-anything's fresh copy only, never on rust/fixture itself.

With PARITY_FIXTURES set (the replay's tools set it), the recordings are copied to
PARITY_FIXTURES/pytts-rust-fixture/media instead of /tmp/pytts-rust-fixture/media (original.sh, and
rust/app's prepare_fixture for the front door alone), and the copy's catalogue is pointed there too; the
replay's normalizers name both folders alike (rust/app-cases/rust-anything.json).
"""

import datetime as dt
import os
import sqlite3
import sys
import time

WEEK = 7 * 86400
RECORDED_MEDIA = "/tmp/pytts-rust-fixture/media"


def repoint(path: str) -> None:
    """The copy's recordings where the tools put them (PARITY_FIXTURES), the revision counter kept."""
    fixtures = os.environ.get("PARITY_FIXTURES", "").rstrip("/")
    if not fixtures:
        return
    media = f"{fixtures}/pytts-rust-fixture/media"
    db = sqlite3.connect(path)
    revision = db.execute("SELECT value FROM meta WHERE key = 'revision'").fetchone()
    n = db.execute("UPDATE media SET path = ? || substr(path, ?), dir = ? WHERE dir = ?",
                   (media, len(RECORDED_MEDIA) + 1, media, RECORDED_MEDIA)).rowcount
    if revision is not None:
        db.execute("UPDATE meta SET value = ? WHERE key = 'revision'", (revision[0],))
    db.commit()
    db.close()
    print(f"shift_fixture_dates: {n} recordings at {media}", file=sys.stderr)


def main(path: str) -> None:
    db = sqlite3.connect(path)
    built = db.execute("SELECT MAX(first_seen) FROM media").fetchone()[0]
    if not built:
        return
    now = time.time()
    midnight = dt.datetime.combine(dt.date.today(), dt.time()).timestamp()
    shift = int(max(now - 60, midnight + 2) - built)
    if shift == 0:
        return
    revision = db.execute("SELECT value FROM meta WHERE key = 'revision'").fetchone()
    tables = [r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type = 'table' AND sql NOT LIKE "
                                       "'%VIRTUAL TABLE%' AND name NOT LIKE 'sqlite_%'")]
    moved = 0
    for table in tables:
        columns = [r[1] for r in db.execute(f'PRAGMA table_info("{table}")')]
        for column in columns:
            cur = db.execute(f'UPDATE "{table}" SET "{column}" = "{column}" + ? WHERE typeof("{column}") IN '
                             f"('real', 'integer') AND \"{column}\" >= ? AND \"{column}\" < 2200000000",
                             (shift, built - WEEK))
            moved += cur.rowcount
    if revision is not None:
        db.execute("UPDATE meta SET value = ? WHERE key = 'revision'", (revision[0],))
    db.commit()
    db.close()
    print(f"shift_fixture_dates: {moved} times moved {shift} s", file=sys.stderr)


if __name__ == "__main__":
    main(sys.argv[1])
    repoint(sys.argv[1])
