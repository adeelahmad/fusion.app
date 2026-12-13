"""Kinds of things (ADR-098) on the real binary: nothing made by reading, the common kinds added once, Needs a kind with
DBpedia and name guesses, a kind picked (with the graph type) and undone, a nested kind deleted and brought back, typed
links checked against their kinds, a relation deleted with its links and brought back.

On a copy of the HTTP fixture (invented people Hina, Ali, Sara; never real data), with invented graph things added.

    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/kinds_e2e.py

Work folder: KINDS_WORK, else PARITY_FIXTURES/kinds-e2e; removed at the end unless KEEP=1."""
import os
import shutil
import sqlite3
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("KINDS_WORK") or base.FIXTURES / "kinds-e2e")
check = base.check


def add_things(home):
    """Invented graph things of type Other, mentioned in the fixture's first recording."""
    con = sqlite3.connect(home / "pytts.db")
    out = {}
    with con:
        mid = con.execute("SELECT min(id) FROM media").fetchone()[0]
        for name, uri_types, n in [("Acme Pty Ltd", None, 3), ("Bondi", "Beach,Place", 2),
                                   ("Weekly standup meeting", None, 1), ("Zorblat", None, 1)]:
            eid = con.execute("INSERT INTO kg_entities(name, type, key, uri_types, origin, created, updated) VALUES "
                              "(?, 'Other', ?, ?, 'rules', 0, 0)", (name, name.lower(), uri_types)).lastrowid
            for k in range(n):
                con.execute("INSERT INTO kg_evidence(media_id, entity_id, idx, origin, how, created) VALUES (?, ?, ?, "
                            "'rules', 'mention', 0)", (mid, eid, k))
            out[name] = eid
        for name in ["Ali", "Party", "Lahore"]:
            out[name] = con.execute("SELECT id FROM kg_entities WHERE name = ?", (name,)).fetchone()[0]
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
    e = {k: f"e{v}" for k, v in ids.items()}
    try:
        st, o = app.api("GET", "/api/kinds")
        check(st == 200 and o["classes"] == [] and o["seedable"] and o["needs"] >= 10,
              f"no kinds yet, everything waiting ({st} {o and o.get('needs')})")
        tables = {r[0] for r in sqlite3.connect(home / "pytts.db").execute("SELECT name FROM sqlite_master")}
        check("onto_classing" not in tables and "onto_classes" not in tables, "reading makes no tables")

        st, s1 = app.api("POST", "/api/kinds/seed")
        st, s2 = app.api("POST", "/api/kinds/seed")
        check(len(s1["classes"]) == 7 and len(s1["relations"]) == 6 and s2["classes"] == [] == s2["relations"],
              f"the common kinds, once ({s1} {s2})")
        st, o = app.api("GET", "/api/kinds")
        kind = {k["name"]: k for k in o["classes"]}
        check(o["needs"] == 4 and not o["seedable"], f"only the Other things need a kind ({o['needs']})")
        check(kind["Person"]["things"] >= 5 and kind["Place"]["things"] == 1, "counts by graph type")

        st, n = app.api("GET", "/api/kinds/needs")
        by = {t["target"]: t for t in n["items"]}
        check(by[e["Bondi"]]["guess"]["name"] == "Place" and by[e["Bondi"]]["guess"]["how"] == "dbpedia",
              f"Bondi is guessed a Place from DBpedia ({by[e['Bondi']]})")
        check(by[e["Acme Pty Ltd"]]["guess"]["name"] == "Organisation", "Acme is guessed from its name")
        check(n["items"][0]["target"] == e["Acme Pty Ltd"], "the most mentioned first")
        check(by[e["Zorblat"]]["guess"] is None, "no guess for Zorblat")

        st, c = app.api("PUT", "/api/kinds/classify", {"target": e["Party"], "class_id": kind["Place"]["id"]})
        check(st == 200 and c["classed"][0]["type_before"] == "Event", f"Party made a Place ({st} {c})")
        st, of = app.api("GET", f"/api/kinds/of?target={e['Party']}")
        check(of["kind"]["name"] == "Place" and of["thing"]["detail"] == "Location", f"and its type follows ({of})")
        app.api("PUT", "/api/kinds/classify", {"target": e["Party"], "class_id": None, "type": "Event"})
        st, of = app.api("GET", f"/api/kinds/of?target={e['Party']}")
        check(of["kind"]["name"] == "Event" and of["how"] == "type", f"Undo puts both back ({of})")

        st, g = app.api("POST", "/api/kinds/guesses", {})
        check(len(g["classed"]) == 3, f"every guess taken ({g})")
        st, o = app.api("GET", "/api/kinds")
        check(o["needs"] == 1, "Zorblat is left")

        st, co = app.api("POST", "/api/kinds/classes", {"name": "Company", "parent_id": kind["Organisation"]["id"]})
        check(st == 200 and co["path"]["path"] == ["Organisation", "Company"], f"a kind inside a kind ({st} {co})")
        app.api("PUT", "/api/kinds/classify", {"target": e["Acme Pty Ltd"], "class_id": co["id"]})
        st, gone = app.api("DELETE", f"/api/kinds/classes/{co['id']}")
        check(st == 200 and len(gone["classings"]) == 1, f"deleted, with its thing ({st})")
        st, back = app.api("POST", "/api/kinds/restore", gone)
        st, of = app.api("GET", f"/api/kinds/of?target={e['Acme Pty Ltd']}")
        check(back["id"] == co["id"] and of["kind"]["name"] == "Company", f"Undo brings it back ({of})")

        st, ln = app.api("POST", "/api/kinds/links", {"src": e["Ali"], "relation": "attended", "dst": e["Party"]})
        check(st == 200 and ln["relation"] == "attended", f"Ali attended Party ({st} {ln})")
        st, bad = app.api("POST", "/api/kinds/links", {"src": e["Lahore"], "relation": "attended", "dst": e["Party"]})
        check(st == 400 and "Lahore is a Place" in str(bad), f"a place attends nothing, and says why ({st} {bad})")
        st, ls = app.api("GET", f"/api/kinds/links?target={e['Party']}")
        check(ls["in"][0]["thing"]["name"] == "Ali", f"Party's links ({ls})")
        rel = {r["name"]: r for r in app.api("GET", "/api/kinds")[1]["relations"]}["attended"]
        check(rel["links"] == 1 and rel["domain"] == "Person", "the relation counts its link")
        st, gone = app.api("DELETE", f"/api/kinds/relations/{rel['id']}")
        st, ls = app.api("GET", f"/api/kinds/links?target={e['Party']}")
        check(ls["in"] == [], "its links go with it")
        app.api("POST", "/api/kinds/restore", gone)
        st, ls = app.api("GET", f"/api/kinds/links?target={e['Party']}")
        check(len(ls["in"]) == 1, "and come back with Undo")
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
