"""Homes (ADR-097) on the real binary: make homes, file topics and people, Needs a home with guesses, a home's page
with the recordings about it, Review, delete with Undo, and the upgrade from marked topics and the graph's projects.

On a copy of the HTTP fixture (invented people Hina, Ali, Sara; never real data), with invented graph things added.

    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/homes_e2e.py

Work folder: HOMES_WORK, else PARITY_FIXTURES/homes-e2e; removed at the end unless KEEP=1."""
import os
import shutil
import sqlite3
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("HOMES_WORK") or base.FIXTURES / "homes-e2e")
check = base.check


def add_things(home):
    """Invented topics mentioned in the fixture's first recording; one graph project."""
    con = sqlite3.connect(home / "pytts.db")
    out = {}
    with con:
        mid = con.execute("SELECT min(id) FROM media").fetchone()[0]
        for name, typ, n in [("Whisper fine-tuning", "Concept", 4), ("LoRA adapters", "Concept", 1),
                             ("Biryani recipe", "Concept", 2), ("Fusion app", "Project", 1)]:
            eid = con.execute("INSERT INTO kg_entities(name, type, key, origin, created, updated) VALUES (?, ?, ?, "
                              "'rules', 0, 0)", (name, typ, name.lower())).lastrowid
            for k in range(n):
                con.execute("INSERT INTO kg_evidence(media_id, entity_id, idx, origin, how, created) VALUES (?, ?, ?, "
                            "'rules', 'mention', 0)", (mid, eid, k))
            out[name] = eid
        con.execute("INSERT INTO kg_relations(src, dst, type, origin, created, updated) VALUES (?, ?, 'part_of', "
                    "'rules', 0, 0)", (out["LoRA adapters"], out["Whisper fine-tuning"]))
        out["mid"] = mid
    con.close()
    return out


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    ids = add_things(home)
    app = base.App(env, home)
    app.start()
    try:
        st, o = app.api("GET", "/api/homes")
        check(st == 200 and o["homes"] == [] and o["needs"] >= 3, f"no homes yet, things waiting ({st} {o})")
        tables = {r[0] for r in sqlite3.connect(home / "pytts.db").execute("SELECT name FROM sqlite_master")}
        check("homes" not in tables, "reading makes no tables")
        check(o["seed"] == {"topics": 0, "projects": 1}, f"the graph's project can become a home ({o['seed']})")

        st, work = app.api("POST", "/api/homes", {"kind": "area", "name": "Work"})
        check(st == 200 and work["kind"] == "area", f"an area made ({st} {work})")
        st, whisper = app.api("POST", "/api/homes", {"kind": "project", "name": "Whisper", "parent_id": work["id"],
                                                     "aliases": ["speech model"]})
        check(st == 200 and whisper["status"] == "active" and whisper["review_every_days"] == 7,
              f"a project made, active, a look every 7 days ({st} {whisper})")
        st, bad = app.api("POST", "/api/homes", {"kind": "goal", "name": "x"})
        check(st == 400 and "project, an area or a resource" in bad["error"], f"a goal isn't a kind yet ({st} {bad})")
        st, _ = app.api("PATCH", f"/api/homes/{work['id']}", {"parent_id": whisper["id"]})
        check(st == 400, f"a home can't sit inside its own home ({st})")

        st, n = app.api("GET", "/api/homes/needs?kind=e&limit=50")
        by = {t["target"]: t for t in n["items"]}
        w = by.get(f"e{ids['Whisper fine-tuning']}")
        check(w and w["suggested"] and w["suggested"]["home_id"] == whisper["id"] and w["suggested"]["by"] == "alias",
              f"Whisper fine-tuning is guessed for Whisper ({w})")
        st, f = app.api("PUT", "/api/homes/file", {"targets": [f"e{ids['Whisper fine-tuning']}"],
                                                   "home_id": whisper["id"]})
        check(st == 200 and f["filed"][0]["before"] is None, f"filed, with nowhere before ({st} {f})")
        st, n = app.api("GET", "/api/homes/needs?kind=e&limit=50")
        lora = {t["target"]: t for t in n["items"]}.get(f"e{ids['LoRA adapters']}")
        check(lora and lora["suggested"] and lora["suggested"]["by"] == "graph", f"LoRA guessed from the graph ({lora})")
        st, r = app.api("POST", "/api/homes/suggestions", {})
        check(st == 200 and r["filed"] >= 1, f"every guess filed ({st} {r})")

        st, of = app.api("GET", f"/api/homes/of?target=m{ids['mid']}")
        check(st == 200 and of["how"] == "topics" and of["home"]["id"] == whisper["id"],
              f"the recording's home comes from its topics ({st} {of})")
        st, pg = app.api("GET", f"/api/homes/{work['id']}")
        check(st == 200 and len(pg["filed"]) == 2 and pg["recordings"] and pg["children"][0]["id"] == whisper["id"],
              f"the area's page shows its project's topics and the recording ({st} {pg and len(pg['filed'])})")
        check(any(p["name"] in ("Ali", "Sara", "Hina") for p in pg["people"]), f"and the people heard ({pg['people']})")

        st, gone = app.api("DELETE", f"/api/homes/{whisper['id']}")
        check(st == 200 and len(gone["filings"]) == 2, f"deleted, with what was in it ({st})")
        st, of = app.api("GET", f"/api/homes/of?target=e{ids['Whisper fine-tuning']}")
        check(of["home"] is None, "its topic needs a home again")
        st, back = app.api("POST", "/api/homes/restore", gone)
        check(st == 200 and back["id"] == whisper["id"], f"Undo brings it back with its id ({st} {back})")
        st, of = app.api("GET", f"/api/homes/of?target=e{ids['Whisper fine-tuning']}")
        check(of["home"] and of["home"]["id"] == whisper["id"], "and its topic with it")

        st, r = app.api("POST", f"/api/homes/{whisper['id']}/reviewed")
        check(st == 200 and r["last_reviewed"] and not r["due"], f"looked at ({st})")
        st, s1 = app.api("POST", "/api/homes/seed")
        st, s2 = app.api("POST", "/api/homes/seed")
        check(s1["made"] == 1 and s2["made"] == 0, f"the upgrade makes Fusion app a project, once ({s1} {s2})")
        st, o = app.api("GET", "/api/homes")
        check([h["name"] for h in o["homes"] if h["kind"] == "project"] == ["Fusion app", "Whisper"],
              f"projects listed ({[h['name'] for h in o['homes']]})")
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
