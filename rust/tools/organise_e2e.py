"""The rest of organising (ADR-099) on the real binary: the day page (by date and by the page's own bounds, with
the home a recording is filed in, Back and Next), links offered from the graph, and the AI guess buttons saying
plainly when AI isn't set up.

On a copy of the HTTP fixture (invented people Hina, Ali, Sara; never real data), with invented times added.

    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/organise_e2e.py

Work folder: ORGANISE_WORK, else PARITY_FIXTURES/organise-e2e; removed at the end unless KEEP=1."""
import os
import shutil
import sqlite3
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("ORGANISE_WORK") or base.FIXTURES / "organise-e2e")
check = base.check

NOON = 1_773_489_600  # 2026-03-14 12:00 UTC


def dated(home):
    """The fixture's first recording made on NOON, another three days before; Ali's graph edge to Party."""
    con = sqlite3.connect(home / "pytts.db")
    with con:
        ids = [r[0] for r in con.execute("SELECT id FROM media ORDER BY id")]
        con.execute("UPDATE media SET birthtime = NULL, mtime_ns = 0")
        con.execute("UPDATE media SET birthtime = ? WHERE id = ?", (NOON, ids[0]))
        con.execute("UPDATE media SET birthtime = ? WHERE id = ?", (NOON - 3 * 86400, ids[1]))
        ent = {n: con.execute("SELECT id FROM kg_entities WHERE name = ?", (n,)).fetchone()[0]
               for n in ["Ali", "Party"]}
        con.execute("INSERT OR IGNORE INTO kg_relations(src, dst, type, created, updated) VALUES (?, ?, 'attended', 0, 0)",
                    (ent["Ali"], ent["Party"]))
    con.close()
    return ids, ent


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    ids, ent = dated(home)
    app = base.App(env, home)
    app.start()
    try:
        frm, to = NOON - 43200, NOON + 43200
        st, d = app.api("GET", f"/api/day?from={frm}&to={to}")
        check(st == 200 and [r["target"] for r in d["recordings"]] == [f"m{ids[0]}"], f"the day's recording ({st} {d})")
        check(d["people"] and all(p["mentions"] > 0 for p in d["people"]), "the people heard that day")
        check(abs(d["prev"] - (NOON - 3 * 86400)) < 1 and d["next"] is None, f"Back goes 3 days back ({d['prev']})")
        st, h = app.api("POST", "/api/homes", {"kind": "area", "name": "Clients"})
        app.api("PUT", "/api/homes/file", {"targets": [f"m{ids[0]}"], "home_id": h["id"]})
        st, d = app.api("GET", f"/api/day?from={frm}&to={to}")
        check(d["recordings"][0]["home"]["name"] == "Clients", "a recording shows its home")
        st, d2 = app.api("GET", "/api/day?date=2026-03-14")
        check(st == 200 and d2["to"] - d2["from"] >= 82800, "a day by its date")
        st, bad = app.api("GET", "/api/day?date=14/03/2026")
        check(st == 400 and "YYYY-MM-DD" in str(bad), f"a bad date says how to write it ({st} {bad})")
        st, today = app.api("GET", "/api/day")
        check(st == 200 and "recordings" in today, "today by default")

        app.api("POST", "/api/kinds/seed", {})
        st, ls = app.api("GET", f"/api/kinds/links?target=e{ent['Party']}")
        sug = ls.get("suggested") or []
        check(st == 200 and len(sug) == 1 and sug[0]["relation"] == "attended" and sug[0]["thing"]["name"] == "Ali",
              f"the graph's edge offered as a link ({ls})")
        app.api("POST", "/api/kinds/links", {"src": sug[0]["src"], "relation_id": sug[0]["relation_id"],
                                             "dst": sug[0]["dst"]})
        st, ls = app.api("GET", f"/api/kinds/links?target=e{ent['Party']}")
        check(len(ls["in"]) == 1 and ls["suggested"] == [], "linked, and no longer offered")

        for what in ["homes", "kinds"]:
            st, out = app.api("POST", f"/api/{what}/ai", {})
            check((st == 400 and "AI isn't set up" in str(out)) or (st == 200 and out.get("job")),
                  f"Ask AI for {what}: a job, or says AI isn't set up ({st} {out})")
    finally:
        app.stop()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
