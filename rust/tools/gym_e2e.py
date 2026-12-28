#!/usr/bin/env python3
"""A dataset packaged to license over a running Fusion (ADR-173), on a copy of the invented archive: what stands in the
way (an unfinished version, a password, details, people who haven't said yes, what others wrote), the package opened and
its hashes checked, its tasks graded, and the record of who said yes kept at home and out of the package.

    FUSION_BIN=<fusion> python3 -I rust/tools/gym_e2e.py

Its work is $PARITY_FIXTURES/gym-e2e (or GYM_E2E_WORK); KEEP=1 keeps it."""
import hashlib
import io
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import zipfile
from pathlib import Path
from urllib.parse import quote

sys.path.insert(0, str(Path(__file__).resolve().parent))
import documents_in_e2e as d  # noqa: E402

d.WORK = Path(os.environ.get("GYM_E2E_WORK") or d.FIXTURES / "gym-e2e")
check = d.check


def main():
    shutil.rmtree(d.WORK, ignore_errors=True)
    d.WORK.mkdir(parents=True)
    home, env = d.make_home()
    app = d.App(env, home)
    app.start()

    def dataset(slug, rows):
        st, v = app.api("POST", "/api/datasets", {"slug": slug, "title": "Garden " + slug, "description": "What to do in a garden, and when."})
        check(st in (200, 201), f"the dataset {slug} ({st} {str(v)[:200]})")
        st, v = app.api("POST", f"/api/datasets/{slug}/rows", {"rows": rows, "made": "hand", "state": "kept"})
        check(st in (200, 201), f"its examples ({st} {str(v)[:200]})")

    def gym(slug, **w):
        return app.api("POST", f"/api/datasets/{slug}/versions/1/gym", w)

    def look(slug, **w):
        st, v = app.api("POST", f"/api/datasets/{slug}/versions/1/gym/look", w)
        check(st == 200, f"a look at {slug} ({st} {str(v)[:200]})")
        return v, {s["what"] for s in v.get("stops", [])}

    def freeze(slug):
        st, v = app.api("POST", f"/api/datasets/{slug}/versions/1/freeze", {})
        check(st == 200, f"{slug} finished ({st} {str(v)[:200]})")
    try:
        con = sqlite3.connect(home / "pytts.db")
        # a recording of someone named and someone who isn't, and a person who is only named in the words
        mid = con.execute("SELECT s.media_id FROM speakers s JOIN voices v ON v.id = s.voice_id WHERE v.name LIKE 'Unknown %' LIMIT 1").fetchone()[0]
        heard = {n if not n.startswith("Unknown ") else f"Someone not named yet ({n})"
                 for (n,) in con.execute("SELECT v.name FROM speakers s JOIN voices v ON v.id = s.voice_id WHERE s.media_id = ?", (mid,))}
        named = con.execute("SELECT name FROM voices WHERE name NOT LIKE 'Unknown %' AND id NOT IN (SELECT voice_id FROM speakers WHERE media_id = ?) LIMIT 1", (mid,)).fetchone()[0]
        rows = [{"kind": "pair", "input": f"When do I plant bed {n}?", "output": f"In week {n}, after the frost."} for n in range(20)]
        rows += [{"kind": "pair", "input": "Who knows about roses?", "output": f"Ask {named}, who has grown them for years and years."},
                 {"kind": "pair", "input": "Where do I ring?", "output": "Ring the nursery on +61 412 345 678."}]
        dataset("beds", rows)
        st, v = gym("beds")
        check(st == 400 and "Finish" in str(v), f"only of a finished version ({str(v)[:200]})")
        freeze("beds")
        with con:
            rid = con.execute("SELECT id FROM dataset_rows WHERE input = 'When do I plant bed 3?'").fetchone()[0]
            con.execute("INSERT INTO dataset_provenance(row_id, media_id, created) VALUES (?, ?, 0)", (rid, mid))
        v, stops = look("beds")
        who = {p["name"] for p in v["people"]}
        check(who == {named} | heard and len(heard) == 2, f"who is in it: named, heard, and heard but not named ({who} for {named}, {heard})")
        check(stops == {"people", "details"} and v["rows"] == 22, f"what stands in the way ({v['stops']})")
        st, v = gym("beds")
        check(st == 400 and "yes" in str(v), f"and it's not made until then ({str(v)[:300]})")
        v, stops = look("beds", consent={n: {"yes": True, "how": " "} for n in who}, details_ok=True)
        check(stops == {"people"}, "a yes needs how it was said")
        yes = {n: {"yes": True, "how": "by email, 3 March"} for n in who}
        check(look("beds", consent=yes, details_ok=True)[1] == set(), "nothing in the way")

        st, v = gym("beds", consent=yes, details_ok=True, terms={"to": "Example Lab", "use_for": "test", "until": "1 May 2028", "more": "Ask for a price."})
        check(st == 200 and v["tasks"] >= 1 and v["rows"] + v["tasks"] == 22, f"the package ({st} {str(v)[:300]})")
        n = v["tasks"]
        st, b = app.send("GET", "/api/share/packages/" + quote(v["name"]))
        z = zipfile.ZipFile(io.BytesIO(b))
        m = json.loads(z.read("manifest.json"))
        check(st == 200 and all(hashlib.sha256(z.read(f["name"])).hexdigest() == f["sha256"] for f in m["files"])
              and {f["name"] for f in m["files"]} | {"manifest.json"} == set(z.namelist()), f"every file as the list says ({z.namelist()})")
        learn = [json.loads(x) for n in z.namelist() if n.startswith("data/") for x in z.read(n).decode().splitlines()]
        tasks = [json.loads(x) for x in z.read("tasks/tasks.jsonl").decode().splitlines()]
        check(len(learn) == 22 - n and len(tasks) == n and not {t["input"] for t in tasks} & {r["input"] for r in learn} and "output" not in tasks[0], "tasks held out, without their answers")
        check(all("source" not in r for r in learn), "nothing on where an example came from")
        words = z.read("TERMS.txt").decode()
        check("Example Lab" in words and "not to train" in words and "1 May 2028" in words and "Ask for a price." in words, "the terms")
        about = z.read("README.md").decode()
        check(not any(n in about for n in who) and "3 March" not in about and "said yes" in about, "no names in what's told of who agreed")
        kept = json.loads(next(home.glob("datasets/beds/v1/gym-consent.json")).read_text())
        check({p["name"] for p in kept[0]["people"]} == who and all(p["examples"] and p["how"] for p in kept[0]["people"]), "who agreed, how and to what, is kept at home")
        z.extractall(d.WORK / "got")
        right = [json.loads(x) for x in z.read("tasks/answers.jsonl").decode().splitlines()]
        (d.WORK / "mine.jsonl").write_text("".join(json.dumps({"id": r["id"], "output": r["output"].upper() if k == 0 else "no idea"}) + "\n" for k, r in enumerate(right)))
        g = subprocess.run([sys.executable, "-I", str(d.WORK / "got/tasks/grade.py"), str(d.WORK / "mine.jsonl")], capture_output=True, text=True)
        check(g.returncode == 0 and json.loads(g.stdout) == {"tasks": n, "answered": n, "score": round(1 / n, 4)}, f"the grader marks the one that is right ({g.stdout} {g.stderr[-300:]})")

        v, stops = look("beds", leave_out=True, details_ok=True)
        check(stops == set() and v["rows"] == 20 and v["left_out"] == 2, f"or leave out the examples of who hasn't said yes ({v})")
        st, v = gym("beds", leave_out=True, details_ok=True)
        z = zipfile.ZipFile(io.BytesIO(app.send("GET", "/api/share/packages/" + quote(v["name"]))[1]))
        everything = "".join(z.read(n).decode() for n in z.namelist())
        check(named not in everything and "bed 3?" not in everything, "and they aren't in it")

        dataset("keys", [{"kind": "pair", "input": "The key?", "output": "It is sk-proj-" + "a1B2c3D4" * 5}, {"kind": "pair", "input": "Hello?", "output": "Hello."}])
        freeze("keys")
        v, stops = look("keys", details_ok=True, rights=True)
        check("secrets" in stops, f"a key always stops it ({v['stops']})")
        dataset("pages", [{"kind": "pair", "input": "What does the page say?", "output": "To water in the morning."}, {"kind": "pair", "input": "Hello?", "output": "Good day."}])
        freeze("pages")
        with con:
            con.execute("INSERT INTO resources(uid, kind, name, first_seen, updated) VALUES ('0123456789abcdef', 'webpage', 'Page', 0, 0)")
            web = con.execute("SELECT id FROM resources WHERE uid = '0123456789abcdef'").fetchone()[0]
            rid = con.execute("SELECT id FROM dataset_rows WHERE input LIKE 'What does the page%'").fetchone()[0]
            con.execute("INSERT INTO dataset_provenance(row_id, resource_id, created) VALUES (?, ?, 0)", (rid, web))
        check(look("pages")[1] == {"rights"} and look("pages", rights=True)[1] == set(), "what others wrote needs the owner's word")
        con.close()
    finally:
        app.stop()
    if not os.environ.get("KEEP"):
        shutil.rmtree(d.WORK, ignore_errors=True)
    print(json.dumps({"ok": len(d.PASSED), "failed": len(d.FAILS)}))
    sys.exit(1 if d.FAILS else 0)


if __name__ == "__main__":
    main()
