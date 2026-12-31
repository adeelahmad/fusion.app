"""An archive made by an older Fusion, opened by this one, then by the older one again: nothing in it may be lost.

    python3 -I rust/tools/upgrade_e2e.py OLD NEW

OLD and NEW are fusion programs (build the older one from its own commit). On a copy of the fixture's home, OLD runs
first and makes its tables; invented voices, mail, facts and a graph are added; every row of every table is noted.
Then NEW runs for WAIT seconds (default 60) with the knowledge graph kept built, answers every list a page asks for,
and is made to write where its own columns and tables are new. Every row noted must still be there, the same, and
each database must pass SQLite's check. Last, OLD opens the result again: going back works.

ALLOW names tables whose rows may change, with why. Its work is rust/app/target/upgrade-e2e; KEEP=1 keeps it."""
import json
import os
import re
import shutil
import sqlite3
import struct
import sys
import time
import urllib.parse
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import flows_e2e as fe  # noqa: E402  (its App, setup, http and checks)

fe.WORK = fe.ROOT / "rust/app/target/upgrade-e2e"
HOME = fe.WORK / "home"
OLD, NEW = (Path(p).resolve() for p in sys.argv[1:3])
WAIT = int(os.environ.get("WAIT", "60"))
ALLOW = {
    "meta": "versions and times of the last looks",
    "kg_meta": "times of the last looks",
    "activity": "one line for each thing done",
    "vitals": "the computer's load, which is trimmed",
    "gauges": "how busy the workflows are, a row a minute: the minute going on is still counted",
}
# what a newer program works out again: (table, column, value) of rows it may replace; and columns that only say when
AGAIN = {("resource_facts", "producer", b"lang.detect@1"),
         # (how far the notices have looked, which moves on with every look)
         *(("state", "k", k) for k in (b"results_t", b"runs_t", b"members_t", b"ask_t", b"disk_t")),
         # a recording read again for names (PR 448): the same names, on lines written anew
         ("kg_evidence", "origin", b"rules"), ("kg_evidence", "origin", b"metadata")}
WHEN = {("runs", "updated"), ("runs", "cursor"), ("runs", "counts"),
        *(("kg_files", c) for c in ("built", "digest", "dirty")), ("kg_entities", "updated"), ("kg_relations", "updated")}
# a run that was going on may go on and end: what that changes in it
GOING, ENDS = (b"running", b"queued", b"waiting"), ("state", "finished", "error")
# what the test itself writes, when the older program has the column too
WROTE = {("mail_inbox", "left_out")}
READS = ["/api/info", "/api/stats", "/api/voices", "/api/people", "/api/collections", "/api/tags", "/api/resources?limit=50",
         "/api/graph?limit=50", "/api/graph/people", "/api/flows", "/api/datasets", "/api/mail/inbox?show=all", "/api/homes",
         "/api/kinds", "/api/search?q=budget", "/api/search/all?q=budget", "/api/dictionary", "/api/clips", "/api/sync"]


def dbs():
    return sorted(p for p in HOME.rglob("*") if p.is_file() and p.open("rb").read(15) == b"SQLite format 3")


def note(path):
    """{table: (columns, [rows])}, shadow tables of a search index left out (its rebuild moves them)."""
    con = sqlite3.connect(path)
    con.text_factory = bytes
    names = [(n.decode(), (s or b"").decode()) for n, s in con.execute("SELECT name, sql FROM sqlite_master WHERE type = 'table'")]
    virtual = [n for n, s in names if s.upper().startswith("CREATE VIRTUAL")]
    out = {}
    for n, s in names:
        if n in virtual or n.startswith("sqlite_") or any(n.startswith(v + "_") for v in virtual):
            continue
        cols = [c[1].decode() for c in con.execute(f'PRAGMA table_info("{n}")')]
        out[n] = (cols, con.execute("SELECT {} FROM \"{}\"".format(", ".join(f'"{c}"' for c in cols), n)).fetchall())
    con.close()
    return out


def invent():
    """What a used archive has and the fixture hasn't, in the older program's own tables."""
    con = sqlite3.connect(HOME / "pytts.db")
    have = lambda t: con.execute("SELECT 1 FROM sqlite_master WHERE name = ?", (t,)).fetchone()  # noqa: E731
    emb = lambda n: struct.pack("<256e", *[((i * n) % 7 - 3) / 40 for i in range(256)])  # noqa: E731
    with con:
        for file, key, version in [("rust/steps/src/voices.rs", "fusion_voices", 2), ("rust/mail/src/people.rs", "fusion_mail", 2)]:
            if not con.execute("SELECT 1 FROM meta WHERE key = ?", (key,)).fetchone():
                for sql in re.findall(r'const V[12]: &str = r#"(.*?)"#;', (fe.ROOT / file).read_text(), re.S):
                    con.executescript(sql)
                con.execute("INSERT INTO meta(key, value) VALUES (?, ?)", (key, str(version)))
        rids = []
        for n in range(1, 5):
            path = fe.WORK / f"budget {n}.txt"
            path.write_text(f"The budget for part {n} is settled.")
            con.execute("INSERT INTO resources(uid, kind, path, name, ext, mime, size, title, language, first_seen, updated) "
                        "VALUES (?, 'document', ?, ?, 'txt', 'text/plain', ?, ?, 'en', 1, 1)",
                        (f"{n:016x}", str(path), path.name, path.stat().st_size, f"Budget {n}"))
            rids.append(con.execute("SELECT last_insert_rowid()").fetchone()[0])
            con.execute("INSERT INTO resource_text(resource_id, kind, page, text) VALUES (?, 'page', 1, ?)", (rids[-1], path.read_text()))
            for source, producer, data in [("user", "user", '{"title": "Mine"}'), ("derived", "lang.detect@1", '{"language": "en"}')]:
                con.execute("INSERT INTO resource_facts VALUES (?, ?, ?, ?, 1.0, 1)", (rids[-1], source, producer, data))
            con.execute("INSERT INTO resource_people(resource_id, voice_id) SELECT ?, MIN(id) FROM voices", (rids[-1],))
        voices = [r[0] for r in con.execute("SELECT id FROM voices ORDER BY id")]
        for n, rid in enumerate(rids, 1):
            con.execute("INSERT INTO voice_prints(resource_id, speaker, model, emb, seconds, voice_id, score, created, updated) "
                        "VALUES (?, 'S1', 'campplus', ?, 12.5, ?, 0.8, 1, 1)", (rid, emb(n), voices[n % len(voices)]))
        for n in range(1, 6):
            con.execute("INSERT INTO mail_inbox(account, path, message_id, subject, from_address, from_name, dated, relevant, reasons, at) "
                        "VALUES ('a', ?, ?, ?, 'sana@example.com', 'Sana', ?, ?, '[]', 1)",
                        (str(fe.WORK / f"m{n}.eml"), f"<{n}@example.com>", f"Budget {n}", 1.7e9 + n, n % 2))
        con.execute("INSERT INTO mail_addresses(address, name, voice_id, how, messages) VALUES ('sana@example.com', 'Sana', ?, 'named', 5)",
                    (voices[0],))
        con.execute("CREATE TABLE IF NOT EXISTS kg_reviews (key TEXT PRIMARY KEY, name TEXT, keep INTEGER NOT NULL, type TEXT, "
                    "same_as INTEGER, by TEXT, why TEXT, entity_id INTEGER, created REAL)")
        # the user's own hiding of a name must stand
        eid, name = con.execute("SELECT id, name FROM kg_entities ORDER BY id LIMIT 1").fetchone()
        con.execute("UPDATE kg_entities SET hidden = 1 WHERE id = ?", (eid,))
        con.execute("INSERT INTO kg_reviews VALUES ('mine', ?, 0, NULL, NULL, 'you', 'not a name', ?, 1)", (name, eid))
        # and so must a name and a link of theirs that no recording says
        mine = [con.execute("INSERT INTO kg_entities(name, type, key, notes, kept, origin, created, updated) VALUES (?, 'Person', ?, 'Met in May', "
                            "1, 'yours', 1, 1)", (n, n.lower())).lastrowid for n in ("Zubaida Mirza", "Omar Lodhi")]
        con.execute("INSERT INTO kg_relations(src, dst, type, origin, created, updated) VALUES (?, ?, 'knows', 'yours', 1, 1)", mine)
    fe.check(len(rids) > 0 and have("voice_prints") and have("mail_inbox"), f"an invented archive is in the older tables ({len(rids)} resources)")
    con.close()


def run(program, env, wait):
    fe.RUST = program
    app = fe.App(env)
    app.start()
    bad = []
    for path in READS:
        status, _ = app.api("GET", path)
        if status >= 500 or status == 0:
            bad.append(f"{path} {status}")
    time.sleep(wait)
    return app, bad


def settled():
    """No workflow has a job left to do, on a slow or busy computer too (four minutes at most)."""
    path = HOME / "flows.db"

    def left():
        con = sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=30)
        try:
            return con.execute("SELECT COUNT(*) FROM items WHERE state IN ('ready', 'retry', 'running')").fetchone()[0]
        finally:
            con.close()
    for _ in range(120):
        if not path.is_file() or not left():
            return
        time.sleep(2)


def compare(before, written=()):
    """What of `before` is changed or gone; `written`: the (table, column) this test wrote to itself."""
    lost = []
    for path, tables in before.items():
        now = note(path)
        for t, (cols, rows) in tables.items():
            if t in ALLOW:
                continue
            if t not in now or not set(cols) <= set(now[t][0]):
                lost.append(f"{path.name} {t}: the table or a column is gone")
                continue
            keep = [i for i, c in enumerate(cols) if (t, c) not in WHEN and (t, c) not in written]
            going = t == "runs" and "state" in cols
            if going:  # the runs that had not ended are held to everything but how they ended
                on = [r for r in rows if r[cols.index("state")] in GOING]
                rows = [r for r in rows if r not in on]
                part = [i for i in keep if cols[i] not in ENDS]
                here = {tuple(r[now[t][0].index(cols[i])] for i in part) for r in now[t][1]}
                bad = [r for r in on if tuple(r[i] for i in part) not in here]
                if bad:
                    lost.append(f"{path.name} {t}: {len(bad)} of {len(on)} runs going on changed or gone, e.g. {str(bad[0])[:160]}")
            rows = [tuple(r[i] for i in keep) for r in rows if not any((t, c, r[i]) in AGAIN for i, c in enumerate(cols))]
            at = [now[t][0].index(cols[i]) for i in keep]
            left = {}
            for r in now[t][1]:
                k = tuple(r[i] for i in at)
                left[k] = left.get(k, 0) + 1
            gone = 0
            for r in rows:
                if left.get(r, 0):
                    left[r] -= 1
                else:
                    gone += 1
                    if gone == 1:
                        first = r
            if gone:
                lost.append(f"{path.name} {t}: {gone} of {len(rows)} rows changed or gone, e.g. {str(first)[:160]}")
    return lost


def main():
    env = fe.setup()
    env["TZ"] = "Asia/Karachi"  # where the fixture's graph was made: read again elsewhere, "today" is another day
    (HOME / "config.yml").write_text((HOME / "config.yml").read_text().replace("graph_auto: false", "graph_auto: true"))
    app, bad = run(OLD, env, 5)
    app.stop()
    invent()
    app, _ = run(OLD, env, WAIT // 2)  # what the older program does by itself
    settled()
    app.stop()
    before = {p: note(p) for p in dbs()}
    fe.check(sum(len(r) for t in before.values() for _, r in t.values()) > 500,
             f"the archive before: {len(before)} databases, {sum(len(r) for t in before.values() for _, r in t.values())} rows")

    app, bad = run(NEW, env, WAIT)
    fe.check(not bad, f"the newer program answers every list {bad}")
    lost = compare(before)
    fe.check(not lost, "nothing in the archive changed by itself" + "".join("\n    " + x for x in lost))
    mid = sqlite3.connect(HOME / "pytts.db").execute("SELECT id FROM mail_inbox WHERE relevant = 0").fetchone()[0]
    status, said = app.api("POST", f"/api/mail/inbox/{mid}/leave", {})
    fe.check(status == 200, f"it writes to a column that's new ({status} {json.dumps(said)[:120]})")
    con = sqlite3.connect(HOME / "pytts.db")
    pid, name = con.execute("SELECT p.id, v.name FROM voice_prints p JOIN voices v ON v.id != p.voice_id LIMIT 1").fetchone()
    con.close()
    status, said = app.api("POST", f"/api/voices/{urllib.parse.quote(name)}/reject", {"prints": [pid]})
    fe.check(status == 200, f"and to a table that's new ({status} {json.dumps(said)[:120]})")
    lost = compare(before, WROTE)
    fe.check(not lost, "and what was there stays" + "".join("\n    " + x for x in lost))
    app.stop()
    for p in dbs():
        ok = sqlite3.connect(p).execute("PRAGMA integrity_check").fetchone()[0]
        fe.check(ok == "ok", f"{p.relative_to(HOME)} passes SQLite's check ({ok})")

    app, bad = run(OLD, env, 5)
    fe.check(not bad, f"the older program opens it again and answers {bad}")
    lost = compare(before, WROTE)
    fe.check(not lost, "with everything still there" + "".join("\n    " + x for x in lost))
    app.stop()
    if not os.environ.get("KEEP"):
        shutil.rmtree(fe.WORK, ignore_errors=True)
    print(f"\n{len(fe.PASSED)} passed, {len(fe.FAILS)} failed")
    sys.exit(1 if fe.FAILS else 0)


if __name__ == "__main__":
    main()
