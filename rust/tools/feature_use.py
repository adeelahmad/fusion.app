#!/usr/bin/env python3
"""Keeps rust/app/uses.json, the list of every feature Fusion counts (docs/usage-stats.md, ADR-165), in step with the
app, and records in the catalogue what the person confirmed as working.

    python3 -I rust/tools/feature_use.py --check          # what a new page, route or catalogue row still needs
    python3 -I rust/tools/feature_use.py --tested         # rewrite rust/app/uses_tested.json from features.json
    python3 -I rust/tools/feature_use.py --apply FILE     # an export's confirmed features become `verified`

--check fails when any of these isn't named in uses.json:
- an address App.tsx routes, or a section of web/src/shell/places.ts and web/src/settings/topics.ts;
- a route that changes something (rust/actions/routes.json: anything but a GET), unless `not_counted` says why;
- a built feature of docs/features/features.json that isn't verified yet, unless `by_hand` says why counting can't
  show it;
and when uses.json names something that isn't there: a step, a route, a feature's row, or a name to send that isn't in
usage.rs' fixed list.

An entry: id, name, place, sent (the name the opt-in statistics use when the route's own word isn't one of theirs),
pages (`{}` for one part, `?tab=x`), does (`METHOD /api/x/{}`, `*` for any change, `**` for whatever follows, a last
`?q` when it only counts with something in that parameter),
steps (`doc.*`), left (where past use left a trace on this computer: `database: SELECT count, latest`), rows (how the
feature's text in features.json begins), starts (pressing it only starts long work, so an answer without an error
doesn't say it worked: it isn't ticked for the person)."""
import json
import re
import sys
from fnmatch import fnmatchcase
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
USES = ROOT / "rust/app/uses.json"
TESTED = ROOT / "rust/app/uses_tested.json"
ROWS = ROOT / "docs/features/features.json"
KEYS = {"id", "name", "place", "sent", "pages", "does", "steps", "left", "rows", "starts"}
PLACES = {"Home", "People", "Mail", "Docs", "Chats", "Calendar", "To-dos", "Photos & videos", "Collections", "Capture", "Automate & agents", "Teach", "Settings"}
BUILT = {"d", "m", "w"}


def read(path):
    return json.loads(path.read_text(encoding="utf-8"))


def fits(pattern: str, path: str) -> bool:
    """Whether an address, itself perhaps with `{x}` parts, is one of a pattern's."""
    p, s = pattern.strip("/").split("/"), path.strip("/").split("/")
    if p[-1] == "**":
        p = p[:-1]
        if len(s) < len(p):
            return False
        s = s[:len(p)]
    return len(p) == len(s) and all(a == b or a == "{}" for a, b in zip(p, s))


def does(entry: str, method: str, path: str) -> bool:
    m, p = entry.split("?")[0].split(" ", 1)
    return (m == method or (m == "*" and method != "GET")) and fits(p, path)


def pages_of_the_app():
    """Every address the web app answers: App.tsx's routes, and each section's own (with its parameters)."""
    app = (ROOT / "web/src/App.tsx").read_text(encoding="utf-8")
    routes = app[app.index("function Routes("):]
    out = {(p, "App.tsx") for p in re.findall(r"pathname === '(/[^']*)'", routes)}
    out |= {(re.sub(r":[a-z]+", "{}", p), "App.tsx") for p in re.findall(r"match\('(/[^']*)', pathname\)", routes)}
    places = (ROOT / "web/src/shell/places.ts").read_text(encoding="utf-8")
    out |= {(p, "places.ts") for p in re.findall(r"href: '(/[^']*)'", places)}
    topics = (ROOT / "web/src/settings/topics.ts").read_text(encoding="utf-8")
    out |= {(p, "topics.ts") for p in re.findall(r"\bpage\('(/[^']*)'", topics)}
    out |= {(f"/settings/{i}", "topics.ts") for i in re.findall(r"^  \{id: '([a-z-]+)'", topics, re.M)}
    return sorted(out)


def check() -> list[str]:
    u, wrong = read(USES), []
    features = u["features"]
    ids = [f["id"] for f in features]
    wrong += [f"{i}: two entries have this id" for i in sorted({i for i in ids if ids.count(i) > 1})]
    for f in features:
        if set(f) - KEYS or not {"id", "name", "place", "sent"} <= set(f):
            wrong.append(f"{f.get('id')}: its keys are {sorted(f)}")
        elif f["place"] not in PLACES:
            wrong.append(f"{f['id']}: {f['place']} isn't one of the app's places")
    seen = {}
    for f in features:
        for p in f.get("pages", []) + [d for d in f.get("does", [])]:
            if p in seen:
                wrong.append(f"{p}: both {seen[p]} and {f['id']} name it")
            seen[p] = f["id"]

    # pages
    named = [p for f in features for p in f.get("pages", [])]
    for page, where in pages_of_the_app():
        path = page.split("?")[0]
        # a fixed address needs its own name: `/settings/{}` would swallow every new topic
        if not any(p.split("?")[0] == path if "{}" not in path else fits(p.split("?")[0], path) for p in named):
            wrong.append(f"{page} ({where}) has no name: add it to an entry's pages")

    # routes that change something
    routes = [(r["method"], r["path"]) for r in read(ROOT / "rust/actions/routes.json")["routes"]]
    acts = [d for f in features for d in f.get("does", [])]
    for method, path in routes:
        if method != "GET" and not any(does(d, method, path) for d in acts + list(u["not_counted"])):
            wrong.append(f"{method} {path} isn't counted: add it to an entry's does, or to not_counted with why")
    # a route's own parts have names there (`{slug}`), so a pattern longer than one may still be real: the start must be
    for d in acts + list(u["not_counted"]):
        path = d.split("?")[0].split(" ", 1)[1]
        if not path.startswith("/api/") or "feature-use" in path:
            continue
        word = path.split("/")[2]
        if not any(p.split("/")[2] == word for _, p in routes):
            source = "".join(p.read_text(encoding="utf-8", errors="ignore") for p in ROOT.glob("rust/*/src/**/*.rs"))
            if f"/api/{word}" not in source:
                wrong.append(f"{d}: Fusion has no /api/{word}")

    # names that may leave the computer
    rs = (ROOT / "rust/app/src/usage.rs").read_text(encoding="utf-8")
    fixed = set(re.findall(r'^    "([a-z-]+)",', rs[rs.index("pub const FEATURES"):rs.index("];", rs.index("pub const FEATURES"))], re.M))
    wrong += [f"{f['id']}: {f['sent']} isn't in usage.rs' FEATURES" for f in features if f["sent"] not in fixed]

    # steps
    kinds = [s["kind"] for s in read(ROOT / "docs/nodes/steps.json")["steps"]]
    for f in features:
        for s in f.get("steps", []):
            if not s.startswith("plugin.") and not any(fnmatchcase(k, s) for k in kinds):
                wrong.append(f"{f['id']}: there is no step {s}")

    # the catalogue's rows
    rows = [r for a in read(ROWS)["areas"] for r in a["rows"]]
    starts = [(f["id"], s) for f in features for s in f.get("rows", [])] + [("by_hand", s) for s in u["by_hand"]]
    for who, s in starts:
        n = sum(r["feature"].startswith(s) for r in rows)
        if n != 1:
            wrong.append(f"{who}: {n} features begin with “{s}”, not one")
    for r in rows:
        if r["status"] in BUILT and not r.get("verified") and not any(r["feature"].startswith(s) for _, s in starts):
            wrong.append(f"“{r['feature'][:70]}…” has no entry: name how its use is counted, or say in by_hand why it can't be")
    if TESTED.read_text(encoding="utf-8") != tested(u, rows):
        wrong.append("rust/app/uses_tested.json is out of date: python3 -I rust/tools/feature_use.py --tested")
    return wrong


def tested(u, rows) -> str:
    """The rows (as uses.json names them) the catalogue already says were used for real."""
    done = [s for f in u["features"] for s in f.get("rows", [])
            if any(r["feature"].startswith(s) and r.get("verified") for r in rows)]
    return json.dumps(sorted(done), ensure_ascii=False, indent=1) + "\n"


def write_tested():
    rows = [r for a in read(ROWS)["areas"] for r in a["rows"]]
    TESTED.write_text(tested(read(USES), rows), encoding="utf-8")


def apply(export: Path) -> int:
    got = read(export)
    if got.get("kind") != "fusion-feature-use":
        print(f"{export} isn't an export of What you use")
        return 1
    known = {f["id"]: f.get("rows", []) for f in read(USES)["features"]}
    text = ROWS.read_text(encoding="utf-8")
    data = json.loads(text)
    changed = 0
    for one in got.get("works", []):
        starts = [s for s in one.get("rows", []) if s in known.get(one.get("id"), [])]
        for a in data["areas"]:
            for r in a["rows"]:
                if not r.get("verified") and any(r["feature"].startswith(s) for s in starts):
                    r["verified"] = True
                    changed += 1
                    print(f"tested: {r['feature'][:90]}")
    if changed:
        # as the file is written: its own indent
        indent = len(re.match(r"\{\n( *)", text).group(1)) if re.match(r"\{\n *", text) else None
        ROWS.write_text(json.dumps(data, ensure_ascii=False, indent=indent) + ("\n" if text.endswith("\n") else ""), encoding="utf-8")
        write_tested()
    print(f"{changed} feature{'' if changed == 1 else 's'} marked as tested. Then: make features")
    return 0


def main() -> int:
    args = sys.argv[1:]
    if args == ["--tested"]:
        write_tested()
        return 0
    if len(args) == 2 and args[0] == "--apply":
        return apply(Path(args[1]))
    if args not in ([], ["--check"]):
        print(__doc__)
        return 2
    wrong = check()
    for w in wrong:
        print(w)
    print(f"{len(wrong)} to fix" if wrong else "Every page, action, step and feature that is counted has its name.")
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
