"""The Data page (ADR-189) end to end with the real app, a copy of the fixture's home and invented data: the library as
tables and only those, spreadsheets and SQLite files opened from a path and sent from another device, queries saved,
files taken away, GitHub repositories brought in from a stand-in for GitHub (pages, what's new, a full stop, and what
people wrote found by search), and the page itself at a desktop's and a phone's size.

    PARITY_FIXTURES=~/scratch/fixtures python3 rust/tools/data_e2e.py     # KEEP=1 keeps the folder and screenshots

Needs the release binary (with the web app built); the page's own checks need Playwright. About a minute.
"""

import csv
import io
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import threading
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("DATA_E2E_WORK") or base.FIXTURES / "data-e2e")
check, until = base.check, base.until


def who(n, login):
    return {"id": n, "login": login, "type": "User", "html_url": f"https://github.com/{login}"}


class Hub(BaseHTTPRequestHandler):
    """GitHub, as far as this needs it: one repository whose issues come in two pages, and one that's private."""
    asked = []
    limited = False
    title = "Low tide: wrong?"

    def log_message(self, *a):
        pass

    def do_GET(self):
        path, _, query = self.path.partition("?")
        q = dict(urllib.parse.parse_qsl(query))
        Hub.asked.append((self.path, self.headers.get("Authorization")))
        base_url = f"http://127.0.0.1:{self.server.server_port}"
        out, code, head = None, 200, {}
        r = "/repos/harbour/tides"
        issue = lambda n, title, at, **more: {"id": 100 + n, "number": n, "title": title, "state": "open", "user": who(2, "wren"),
            "labels": [{"name": "bug"}], "assignees": [], "comments": 1, "created_at": "2026-05-01T08:00:00Z", "updated_at": at,
            "html_url": f"https://github.com/harbour/tides/issues/{n}", "body": "The marmalade lighthouse shows yesterday.", **more}
        if Hub.limited:
            code, head, out = 403, {"x-ratelimit-remaining": "0", "x-ratelimit-reset": "4102444800"}, {"message": "rate limit"}
        elif path == r:
            out = {"id": 7, "full_name": "harbour/tides", "name": "tides", "owner": who(1, "harbour"), "topics": ["sea"], "license": {"spdx_id": "MIT"},
                   "private": False, "stargazers_count": 1, "html_url": "https://github.com/harbour/tides"}
        elif path == r + "/readme":
            out = "# Tides\n\nWhen the water comes, by a periwinkle clock.\n"
        elif path == r + "/issues" and "since" not in q and "page" not in q:
            out = [issue(1, Hub.title, "2026-05-02T08:00:00Z")]
            head["Link"] = f'<{base_url}{r}/issues?page=2>; rel="next"'
        elif path == r + "/issues" and q.get("page") == "2":
            out = [issue(2, "Fix the clock", "2026-05-03T08:00:00Z", pull_request={})]
        elif path == r + "/issues/comments" and "since" not in q:
            out = [{"id": 900, "issue_url": f"{base_url}{r}/issues/1", "user": who(3, "finch"), "created_at": "2026-05-02T09:00:00Z",
                    "updated_at": "2026-05-02T09:00:00Z", "html_url": "x", "body": "Here too, since the new battery."}]
        elif path == r + "/pulls":
            out = [{"id": 500, "number": 2, "title": "Fix the clock", "state": "open", "draft": False, "user": who(2, "wren"), "base": {"ref": "main"},
                    "head": {"label": "wren:clock"}, "updated_at": "2026-05-03T08:00:00Z"}]
        elif path == r + "/commits":
            out = [{"sha": "abc", "commit": {"message": "Start", "author": {"name": "Wren", "date": "2026-05-01T07:00:00Z"},
                    "committer": {"date": "2026-05-01T07:00:00Z"}}, "author": None, "html_url": "x"}]
        elif path.startswith(r + "/"):
            out = []
        else:
            code, out = 404, {"message": "Not Found"}
        body = (out if isinstance(out, str) else json.dumps(out)).encode()
        self.send_response(code)
        for k, v in head.items():
            self.send_header(k, v)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def files(work):
    (work / "Boats.csv").write_text("name,length,harbour,phone\nKestrel,7.5,Whitby,0113 496\nMerry Dancer,12,Whitby,0114 497\nOld Tom,9,Oban,0115 498\nCurlew,10,,0117 500\n")
    db = sqlite3.connect(work / "shop.db")
    db.executescript("CREATE TABLE makers (id INTEGER PRIMARY KEY, name TEXT); CREATE TABLE things (id INTEGER PRIMARY KEY, maker INTEGER REFERENCES makers(id), name TEXT);"
                     "INSERT INTO makers VALUES (1, 'Ash'); INSERT INTO things VALUES (1, 1, 'Cup'), (2, 1, 'Bowl');")
    db.commit()
    db.close()


def library(app, home):
    s, all_ = app.api("GET", "/api/data")
    check(s == 200 and all_["files"] == [] and all_["queries"] == [], "nothing is opened or saved to begin with")
    s, h = app.api("POST", "/api/homes", {"kind": "project", "name": "Boat"})
    s2, r = app.api("POST", "/api/todos", {"text": "Paint the hull"})
    check(s in (200, 201) and s2 in (200, 201), f"a project and a to-do made {h if s != 200 else r}")
    s, t = app.api("POST", "/api/data/tables", {"source": "library"})
    names = [x["name"] for x in t.get("tables", [])] if s == 200 else []
    want = ["recordings", "lines", "notes", "recording_notes", "pages", "files", "people", "emails", "topics", "links", "claims", "tags", "collections", "projects", "todos", "speakers", "email_people", "file_people", "mentions", "collection_files"]
    check(names == want, f"the library has its {len(want)} tables: {names or t}")
    bad = []
    for n in names:
        s, r = app.api("POST", "/api/data/rows", {"source": "library", "table": n})
        if s != 200 or r["columns"] != [c["name"] for x in t["tables"] if x["name"] == n for c in x["columns"]]:
            bad.append((n, r))
        s, r = app.api("POST", "/api/data/query", {"source": "library", "sql": f"SELECT * FROM {n} LIMIT 3"})
        if s != 200:
            bad.append((n, r))
    check(not bad, f"every one of them can be read by the page and by a query {bad[:2]}")
    db = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    real = [r[0] for r in db.execute("SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite%'")]
    db.close()
    through = [n for n in real for q in (f'SELECT * FROM main."{n}"', f'WITH people AS (SELECT * FROM main."{n}") SELECT * FROM people')
               if app.api("POST", "/api/data/query", {"source": "library", "sql": q})[0] == 200]
    check(len(real) > 20 and not through, f"none of the catalogue's own {len(real)} tables can {through[:4]}")
    s, r = app.api("POST", "/api/data/query", {"source": "library", "sql": "SELECT p.name, count(*) AS n FROM lines l JOIN people p ON p.id = l.person_id GROUP BY p.id ORDER BY n DESC"})
    check(s == 200 and r["rows"], f"who said how many lines: {str(r)[:120]}")
    for sql in ("DELETE FROM people", "UPDATE people SET name = 'x'", "PRAGMA writable_schema = 1", "ATTACH 'x.db' AS x", ""):
        s, r = app.api("POST", "/api/data/query", {"source": "library", "sql": sql})
        check(s == 400 and r.get("error"), f"refused: {sql or '(nothing)'}: {r.get('error')}")


def graph(app, home):
    ask = lambda q, **more: app.api("POST", "/api/data/query", {"source": "graph", "sql": q, **more})
    s, t = app.api("POST", "/api/data/tables", {"source": "graph"})
    kinds = {x["name"]: x for x in t.get("tables", [])} if s == 200 else {}
    check({"Person", "Recording", "SPOKE_IN"} <= set(kinds), f"the library is a graph of {len(kinds)} kinds: {list(kinds) or t}")
    people = app.api("POST", "/api/data/query", {"source": "library", "sql": "SELECT (SELECT count(*) FROM people) + (SELECT count(*) FROM topics WHERE lower(type) = 'person' AND person_id IS NULL)"})[1]["rows"][0][0]
    s, r = ask("MATCH (p:Person) RETURN count(*)")
    check(s == 200 and r["rows"] == [[people]], f"with the {people} people SQL has, by voice and by name: {r}")
    s, r = ask("MATCH (a:Person)-[s:SPOKE_IN]->(m:Recording) RETURN a, s, m LIMIT 5", draw=True)
    check(s == 200 and r["rows"] and r["nodes"] and r["links"], "who speaks where, with what there is to draw")
    name = r["rows"][0][0]["name"]
    s, r = ask("MATCH (a:Person)-[s:SPOKE_IN]->(m:Recording) RETURN a LIMIT 1")
    check(s == 200 and not r["nodes"], "and without it for those who only read")
    s, r = ask("MATCH (a:Person {name: $who}) RETURN a", ask=True)
    check(r == {"blanks": ["who"]}, "a query asks for what's to be filled in")
    s, r = ask("MATCH (a:Person {name: $who}) RETURN a.name", params={"who": name})
    check(s == 200 and r["rows"][0] == [name], "and runs with it")
    for c, col in (("pagerank", "score"), ("betweenness", "score"), ("communities", "community"), ("components", "component"), ("degree", "links")):
        s, r = ask(f"CALL {c}() YIELD node, {col} RETURN node, {col} ORDER BY {col} DESC LIMIT 2")
        check(s == 200 and len(r["rows"]) == 2, f"{c}: {r['rows'] if s == 200 else r}")
    for q in ("CREATE (a)", "MATCH (a) DETACH DELETE a", "MATCH (a:Person) SET a.name = 'x'", "MATCH (a RETURN a"):
        s, r = ask(q)
        check(s == 400 and r.get("error"), f"refused: {q}: {r.get('error')}")
    s, r = app.api("POST", "/api/data/export", {"source": "graph", "sql": "MATCH (a:Person)-[s:SPOKE_IN]->(m) RETURN a, s.lines AS lines, m LIMIT 3", "format": "csv", "title": "Who"})
    check(s == 200, f"an answer is saved as a file {r if s != 200 else ''}")
    got = app.raw(f"/api/data/exports/{urllib.parse.quote(r['name'])}")[1].decode().splitlines()
    check(got[0] == "a,lines,m" and len(got) == 4 and "node" not in got[1], f"with names in it: {got[1]}")
    s, r = app.api("POST", "/api/data/queries", {"source": "graph", "name": "People", "sql": "MATCH (p:Person) RETURN p"})
    check(s == 200, "and the query is saved")
    q = next(q for q in app.api("GET", "/api/data")[1]["queries"] if q["name"] == "People")
    app.api("DELETE", f"/api/data/queries/{q['id']}")


def opened(app, work, home):
    s, r = app.api("POST", "/api/data/open", {"path": str(work / "Boats.csv")})
    check(s == 200, f"a CSV is opened from its path {r if s != 200 else ''}")
    boats = r["file"]["id"]
    s, r = app.api("POST", "/api/data/rows", {"source": boats, "table": "Boats", "filters": [{"column": "length", "test": "at_least", "value": "9"}],
                                              "sort": "length", "desc": True, "facets": ["harbour"]})
    check(s == 200 and [x[0] for x in r["rows"]] == ["Merry Dancer", "Curlew", "Old Tom"] and r["total"] == 3, "filtered and sorted, as numbers")
    check(s == 200 and len(r["facets"][0]["values"]) == 3, "and counted by harbour")
    (work / "Boats.csv").write_text((work / "Boats.csv").read_text() + "Sandpiper,14,Oban,0118 501\n")
    s, r = app.api("POST", "/api/data/rows", {"source": boats, "table": "Boats"})
    check(r["total"] == 5, "a change to the file shows")
    req = urllib.request.Request(f"http://127.0.0.1:{app.port}/api/data/upload?name=shop.db", data=(work / "shop.db").read_bytes(), headers=app.headers(), method="POST")
    shop = json.loads(base.OPEN.open(req).read())["file"]
    check((home / "data/shop.db").is_file() and shop["sent"], "a SQLite file sent from another device is kept")
    s, t = app.api("POST", "/api/data/tables", {"source": shop["id"]})
    check([c.get("links") for c in t["tables"][1]["columns"]][1] == ["makers", "id"], "its links between tables are known")
    for p, why in ((home / "pytts.db", "Fusion's own database"), (work / "nothing.csv", "a file that isn't there"), (work / "app.log", "a file with no tables")):
        s, r = app.api("POST", "/api/data/open", {"path": str(p)})
        check(s == 400, f"{why} isn't opened: {r.get('error') if isinstance(r, dict) else r}")
    s, r = app.api("POST", "/api/data/query", {"source": shop["id"], "sql": "SELECT name FROM things WHERE name = :what", "ask": True})
    check(r == {"blanks": ["what"]}, "a query asks for what's to be filled in")
    s, r = app.api("POST", "/api/data/query", {"source": shop["id"], "sql": "SELECT name FROM things WHERE name = :what", "params": {"what": "Cup"}})
    check(s == 200 and r["rows"] == [["Cup"]], "and runs with it")
    s, r = app.api("POST", "/api/data/queries", {"source": shop["id"], "name": "One thing", "sql": "SELECT name FROM things WHERE name = :what"})
    check(s == 200 and app.api("GET", "/api/data")[1]["queries"][0]["name"] == "One thing", "a query is saved")
    ask = {"source": boats, "table": "Boats", "sort": "name"}
    got = {}
    for f in ("csv", "json", "ndjson", "sqlite", "page"):
        s, r = app.api("POST", "/api/data/export", {**ask, "format": f, "title": "Boats & harbours", "credit": "The harbour master", "licence": "CC BY 4.0"})
        check(s == 200 and r["rows"] == 5, f"saved as {f} {r if s != 200 else ''}")
        s, got[f] = app.raw(f"/api/data/exports/{urllib.parse.quote(r['name'])}")
        check(s == 200 and len(got[f]) == r["size"], f"and downloaded: {r['name']}")
    check([x["name"] for x in csv.DictReader(io.StringIO(got["csv"].decode()))][0] == "Curlew", "the CSV reads back")
    check(app.raw("/api/data/exports/..%2F..%2Fweb.token")[0] == 404, "nothing else is downloaded that way")
    (work / "Boats.html").write_bytes(got["page"])
    s, r = app.api("DELETE", f"/api/data/files/{boats}")
    check(s == 200 and (work / "Boats.csv").is_file(), "taking a file off the list leaves it where it is")
    return shop["id"]


def github(app, home):
    s, r = app.api("POST", "/api/data/github", {"what": "https://github.com/harbour/tides"})
    check(s == 200, f"a repository is followed {r if s != 200 else ''}")
    idle = lambda: until("GitHub", lambda: app.api("GET", "/api/data")[1]["github"], lambda g: g["job"] is None and all(f["checked"] for f in g["follow"]), 40)
    g = idle()
    check(g["follow"][0]["came"]["issues"] == 1 and g["counts"].get("issues") == 2 and g["counts"].get("issue_comments") == 1, f"its issues and comments came: {g['counts']}")
    s, r = app.api("POST", "/api/data/query", {"source": "github", "sql": "SELECT i.title, u.login FROM issues i JOIN users u ON u.id = i.user JOIN repos r ON r.id = i.repo WHERE r.full_name = 'harbour/tides' ORDER BY i.number"})
    check(s == 200 and r["rows"] == [["Low tide: wrong?", "wren"], ["Fix the clock", "wren"]], "and can be asked in SQL")
    note = home / "added/GitHub/harbour/tides/issues/1 Low tide wrong.md"
    check(note.is_file() and "Here too, since the new battery." in note.read_text(), "an issue with its comments is a Markdown file")
    hit = until("the issue in search", lambda: app.api("GET", "/api/search/all?q=marmalade%20lighthouse")[1], lambda r: "Low tide" in json.dumps(r), 60, 1)
    check("Low tide" in json.dumps(hit), "search finds what it says")
    Hub.asked.clear()
    app.api("POST", "/api/data/github", {})
    until("the second look", lambda: [a for a, _ in Hub.asked if "since=" in a], lambda x: len(x) >= 2, 30)
    idle()
    check(not any("page=2" in a for a, _ in Hub.asked), "the next look asks only for what's new")
    check(not any(t for _, t in Hub.asked), "without a token, none is sent")
    Hub.limited = True
    app.api("POST", "/api/data/github", {})
    g = until("the limit", lambda: app.api("GET", "/api/data")[1]["github"], lambda g: g["follow"][0]["error"], 30)
    check(g["follow"][0]["next"] == 4102444800, f"when GitHub has had enough it waits, and says so: {g['follow'][0]['error']}")
    Hub.limited = False
    s, r = app.api("POST", "/api/data/github", {"what": "not a name"})
    check(s == 400, f"refused: {r.get('error')}")


def look(app, env, work, shop):
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        print("     (no Playwright: the page isn't looked at)")
        return
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env, cwd=str(work),
                           stdout=open(work / "ui.log", "a"), stderr=subprocess.STDOUT)
    url = f"http://127.0.0.1:{port}"

    def answers():
        try:
            return base.http("GET", url + "/")[0]
        except OSError:
            return None
    try:
        until("the web app", answers, lambda s: s == 200, 30)
        pages(app, work, shop, url, sync_playwright)
    finally:
        web.terminate()
        web.wait()


def pages(app, work, shop, url, sync_playwright):
    chrome = next((p for p in ("/opt/pw-browsers/chromium", "/usr/bin/google-chrome") if Path(p).exists()), None)
    with sync_playwright() as pw:
        b = pw.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--no-proxy-server"])
        ctx = b.new_context(viewport={"width": 1440, "height": 900})
        page = ctx.new_page()
        errors = []
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.goto(f"{url}/?token={app.token}", wait_until="load")
        page.wait_for_url(lambda u: "token=" not in u)
        page.get_by_role("link", name=re.compile("Library")).first.wait_for()
        page.goto(f"{url}/data")
        page.get_by_role("link", name=re.compile("^recordings")).wait_for(timeout=30000)
        page.get_by_text("harbour/tides").wait_for()
        page.screenshot(path=work / "overview.png", full_page=True)
        page.get_by_role("link", name=re.compile("^lines")).click()
        page.locator(".fu-datawide tbody tr").first.wait_for()
        page.locator(".fu-datawide th button", has_text="seconds").click()
        page.locator('.fu-datawide th[aria-sort="ascending"]').wait_for()
        before = page.locator('.fu-datarows [role="status"]').inner_text()
        page.get_by_role("group", name="Count by").get_by_role("button", name="speaker").click()
        page.locator(".fu-datafacets li button").first.click()
        page.get_by_role("list", name="Filters").wait_for()
        page.wait_for_function("t => document.querySelector('.fu-datarows [role=status]').innerText !== t", arg=before)
        check(True, "sorted, counted and filtered with a press each")
        page.locator(".fu-dataopen").first.click()
        page.locator(".fu-details dl").wait_for()
        page.screenshot(path=work / "table.png")
        page.go_back()
        check("where=" not in page.url, "Back takes the filter off")
        page.goto(f"{url}/data?source={shop}&sql=" + urllib.parse.quote("SELECT name FROM things WHERE maker = :maker"))
        page.get_by_role("button", name="Run", exact=True).click()
        page.get_by_label("maker", exact=True).fill("1")
        page.get_by_role("button", name="Run", exact=True).click()
        page.locator(".fu-datawide", has_text="Bowl").wait_for()
        page.get_by_role("button", name="Save as a file").click()
        with page.expect_download() as d:
            page.get_by_role("button", name="Save", exact=True).click()
        check(Path(d.value.path()).read_text().splitlines() == ["name", "Cup", "Bowl"], "a query is run, filled in and saved as a file")
        page.screenshot(path=work / "query.png", full_page=True)
        page.goto(f"{url}/data?source=graph&sql=+")
        page.get_by_role("button", name="Who is heard with whom").click()
        page.get_by_role("button", name="Run", exact=True).click()
        page.locator('.fu-datarows [role="status"]').wait_for()
        page.get_by_label("Query", exact=True).fill("MATCH (a:Person)-[s:SPOKE_IN]->(m) RETURN a, s, m LIMIT 12")
        page.get_by_role("button", name="Run", exact=True).click()
        page.locator('section[aria-label="The answer, drawn"] canvas').first.wait_for(timeout=20000)
        page.wait_for_timeout(2500)
        page.screenshot(path=work / "graph.png", full_page=True)
        check(page.locator(".fu-datawide a").count() > 5, "the graph is asked, its answer drawn and its names are links")
        page.set_viewport_size({"width": 390, "height": 844})
        for p in ("/data", "/data?source=library&table=recordings", "/data?source=library&sql=SELECT+1", "/data?source=graph&sql=+"):
            page.goto(url + p)
            page.locator("h1").wait_for()
            page.wait_for_timeout(700)
            wide = page.evaluate("document.documentElement.scrollWidth - innerWidth")
            check(wide <= 0, f"{p} fits a phone ({wide})")
        page.screenshot(path=work / "phone.png")
        check(not errors, f"no errors on the page {errors[:2]}")
        # the page that's given away: from a file, with nothing else
        page = b.new_context(viewport={"width": 1000, "height": 700}).new_page()
        asked = []
        page.on("request", lambda r: asked.append(r.url))
        page.goto((work / "Boats.html").as_uri())
        page.get_by_label("Search").fill("oban")
        check(page.locator("tbody tr").count() == 2 and len(asked) == 1, "a page to give away searches by itself, and asks nobody for anything")
        page.locator("th button", has_text="length").click()
        page.locator("th button", has_text="length").click()
        check(page.locator("tbody tr").first.inner_text().startswith("Sandpiper"), "and sorts")
        page.screenshot(path=work / "given.png")
        b.close()


def main():
    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()[:2]
    files(base.WORK)
    hub = ThreadingHTTPServer(("127.0.0.1", 0), Hub)
    threading.Thread(target=hub.serve_forever, daemon=True).start()
    env.update(FUSION_GITHUB_API=f"http://127.0.0.1:{hub.server_port}", GITHUB_TOKEN="", GH_TOKEN="", PATH="/usr/bin:/bin")
    app = base.App(env, home)
    app.start()
    try:
        library(app, home)
        graph(app, home)
        shop = opened(app, base.WORK, home)
        github(app, home)
        look(app, env, base.WORK, shop)
    finally:
        app.stop()
        hub.shutdown()
    print(f"{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if not os.environ.get("KEEP") and not base.FAILS:
        shutil.rmtree(base.WORK, ignore_errors=True)
    raise SystemExit(1 if base.FAILS else 0)


if __name__ == "__main__":
    main()
