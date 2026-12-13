"""Duplicates, the original's against the port's (rust/reads/examples/dedupscan.rs): a catalogue with copies of
recordings (the same words, a word changed in some lines, every line), looked over by both (scan at several
thresholds, all or some recordings) and pairs compared side by side; the answers must be the same, but for
`seconds`. Usage: python3.11 rust/tools/dedup_parity.py rust/app/target/release/examples/dedupscan"""

import asyncio
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)

from pytts import dedup as D  # noqa: E402
from pytts.store import Store  # noqa: E402


def copy(con, src, name, edit=None):
    m = con.execute("SELECT name, dir, duration, dated FROM media WHERE id = ?", (src,)).fetchone()
    mid = con.execute("INSERT INTO media(path, name, dir, duration, dated, first_seen) VALUES (?, ?, ?, ?, ?, ?)",
                      (f"/tmp/parity-{name}-{src}.m4a", f"{name} of {m[0]}", m[1], m[2], m[3], time.time())).lastrowid
    con.execute("INSERT INTO results(media_id, kind, status, language, updated) VALUES (?, 'ok', 'transcribed', "
                "'english', ?)", (mid, time.time()))
    for idx, t0, t1, sp, text in con.execute("SELECT idx, t0, t1, speaker, text FROM segments WHERE media_id = ? "
                                             "ORDER BY idx", (src,)).fetchall():
        con.execute("INSERT INTO segments(media_id, idx, t0, t1, speaker, text) VALUES (?, ?, ?, ?, ?, ?)",
                    (mid, idx, t0, t1, sp, edit(idx, text) if edit else text))
    return mid


def every(n):
    def edit(idx, text):
        ws = text.split()
        if idx % n == 0 and len(ws) > 3:
            ws[1] = "changed"
        return " ".join(ws)
    return edit


async def python_side(db, cmd):
    st = await Store(db).open()
    try:
        if cmd[0] == "scan":
            ids = [int(x) for x in cmd[3].split(",")] if len(cmd) > 3 else None
            out = await D.scan(st, ids, float(cmd[1]), float(cmd[2]))
        else:
            out = await D.compare(st, int(cmd[1]), int(cmd[2]))
        return json.loads(json.dumps(out, ensure_ascii=False))
    finally:
        await st.close()


def main():
    rust = sys.argv[1]
    tmp = tempfile.mkdtemp(prefix="dedup-parity-")
    db = os.path.join(tmp, "pytts.db")
    shutil.copy(os.path.join(ROOT, "rust/fixture/home/pytts.db"), db)
    con = sqlite3.connect(db)
    con.execute("UPDATE media SET content_key = 'c' || id, audio_key = 'a' || id")
    made = [copy(con, 1, "same"), copy(con, 1, "every3", every(3)), copy(con, 2, "every1", every(1)),
            copy(con, 3, "every2", every(2)), copy(con, 2, "same2")]
    con.execute("UPDATE media SET content_key = 'c1' WHERE id = ?", (made[4],))  # the same file as 1, other words
    con.commit()
    con.close()
    cmds = [["scan", "0.97", "0.8"], ["scan", "0.97", "0.5"], ["scan", "0.9", "0.3"], ["scan", "1", "0.95"],
            ["scan", "0.97", "0.5", ",".join(str(i) for i in [1, 2] + made[:3])]]
    ids = [1, 2, 3] + made
    cmds += [["compare", str(a), str(b)] for a in ids for b in ids if a < b][:20]
    cmds.append(["compare", "1", "99999"])
    fails = 0
    for cmd in cmds:
        try:
            want = asyncio.run(python_side(db, cmd))
        except LookupError as e:
            want = {"error": f"LookupError: {e}"}
        got = json.loads(subprocess.run([rust, db] + cmd, capture_output=True, text=True, check=True).stdout)
        for x in (want, got):
            if isinstance(x, dict):
                x.pop("seconds", None)
        if want != got:
            fails += 1
            print("DIFFERS", cmd)
            print("  python:", json.dumps(want)[:600])
            print("  rust:  ", json.dumps(got)[:600])
    print(f"{len(cmds) - fails}/{len(cmds)} the same")
    shutil.rmtree(tmp, ignore_errors=True)
    sys.exit(1 if fails else 0)


if __name__ == "__main__":
    main()
