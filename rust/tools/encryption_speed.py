#!/usr/bin/env python3
"""How much slower Fusion is on a locked archive, on the computer it's run on: an invented archive (DOCS documents,
4000 by default, no real data) is read through the program's own API, locked, and read again.

    python3 -I rust/tools/encryption_speed.py      (build web and rust/app first; about a minute)

Its work is rust/app/target/encryption-speed, deleted at the end."""
import os
import random
import shutil
import sqlite3
import statistics
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.argv[1:] = ["-", "-"]  # (upgrade_e2e reads two programs from the command line)
import flows_e2e as fe  # noqa: E402
import upgrade_e2e as up  # noqa: E402  (its list of reads)

fe.WORK = fe.ROOT / "rust/app/target/encryption-speed"
up.HOME = HOME = fe.WORK / "home"
DOCS = int(os.environ.get("DOCS", "4000"))
WORDS = "budget garden meeting school river letter kitchen travel music doctor winter paper window engine history market".split()


def fill():
    dice = random.Random(7)
    con = sqlite3.connect(HOME / "pytts.db")
    with con:
        for n in range(DOCS):
            text = " ".join(dice.choices(WORDS, k=400))
            rid = con.execute("INSERT INTO resources(uid, kind, path, name, ext, mime, size, title, language, first_seen, updated) "
                              "VALUES (?, 'document', ?, ?, 'txt', 'text/plain', ?, ?, 'en', 1, 1)",
                              (f"{n + 10**9:016x}", str(fe.WORK / f"d{n}.txt"), f"d{n}.txt", len(text), f"Document {n}")).lastrowid
            con.execute("INSERT INTO resource_text(resource_id, kind, page, text) VALUES (?, 'page', 1, ?)", (rid, text))
    con.close()


def times(app):
    out = {}
    for path in up.READS:
        took = []
        for _ in range(7):
            at = time.perf_counter()
            status, _ = app.api("GET", path)
            took.append((time.perf_counter() - at) * 1000)
            assert status < 500, f"{path} {status}"
        out[path] = (took[0], statistics.median(took[1:]))
    return out


def main():
    env = fe.setup()
    app, _ = up.run(fe.RUST, env, 2)
    app.stop()
    fill()
    app, _ = up.run(fe.RUST, env, 5)  # (what a start does with new documents is over)
    size = (HOME / "pytts.db").stat().st_size / 1e6
    plain = times(app)
    recovery = app.api("POST", "/api/backups/passphrase", {"passphrase": "correct horse battery"})[1]["recovery_key"]
    app.api("POST", "/api/encryption/recovery", {"recovery_key": recovery})
    (fe.WORK / "drive").mkdir()
    app.api("POST", "/api/backups/places", {"name": "Drive", "target": str(fe.WORK / "drive"), "contents": ["catalogue", "settings"]})
    pid = app.api("GET", "/api/backups")[1]["destinations"][0]["id"]
    app.api("POST", f"/api/backups/places/{pid}/now", {})
    fe.until("a backup", lambda: app.api("GET", "/api/backups")[1]["destinations"][0], lambda p: p["last"], 120)
    app.api("POST", f"/api/backups/places/{pid}/check", {})
    fe.until("its check", lambda: app.api("GET", "/api/encryption")[1]["databases"]["missing"], lambda m: not m, 120)
    status, said = app.api("POST", "/api/encryption/databases", {"lock": True})
    assert status == 200, said
    app.stop()
    at = time.time()
    app = fe.App(env)
    app.start()
    changed = time.time() - at
    assert app.api("GET", "/api/encryption")[1]["databases"]["on"], "it isn't locked"
    for path in up.READS:
        app.api("GET", path)
    time.sleep(5)
    locked = times(app)
    app.stop()
    print(f"{DOCS} documents, a {size:.0f} MB catalogue; locking and starting took {changed:.1f} s\n")
    print(f"{'':34}{'readable':>10}{'locked':>10}  ms, the middle of 6")
    for path in up.READS:
        print(f"{path:34}{plain[path][1]:10.1f}{locked[path][1]:10.1f}")
    a, b = (sum(t[p][1] for p in up.READS) for t in (plain, locked))
    print(f"{'all together':34}{a:10.1f}{b:10.1f}  {b / a:.2f}x")
    shutil.rmtree(fe.WORK, ignore_errors=True)


main()
