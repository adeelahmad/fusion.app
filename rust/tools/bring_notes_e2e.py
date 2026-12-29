"""Notes from other apps (ADR-176) end to end with the real app and invented exports: a Notion workspace of BIG_MB
megabytes in several zips, zips inside them, sent in pieces over a connection that drops, brought in while Fusion is
killed and started again, stopped and carried on; the same export again; what a person changed or took away staying
that way; links between parts; a Trilium export added like any other file; a stand-in for the Notes app; the command
line; and the page at a desktop's and a phone's size.

    PARITY_FIXTURES=~/scratch/fixtures python3 rust/tools/bring_notes_e2e.py   # KEEP=1 keeps the folder and screenshots
    BIG_MB=100 ...                                                       # a quick run; 2300 when nothing is said

Needs the release binary (with the web app built) and Playwright, and three times BIG_MB of room. The real Notes app
isn't asked: a script stands for osascript.
"""

import io
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("NOTES_E2E_WORK") or base.FIXTURES / "bring-notes-e2e")
check, until = base.check, base.until
BIG = int(os.environ.get("BIG_MB", "2300"))
PAGES, PER = int(os.environ.get("PAGES", "3000" if BIG >= 1000 else "600")), 2 << 20
FILES = max(4, BIG * (1 << 20) // PER)
WRAP = "Export-0a0a0a0a-0b0b-0c0c-0d0d-0e0e0e0e0e0e/"
CITIES = ["Lisbon", "Oslo", "Porto", "Bergen", "Ghent"]


def key(n):
    return f"{n:032x}"


def page_name(n):
    return f"Page {n} {key(n + 4096)}"


def notion(folder):
    """Three zips as Notion sends them: each with a zip inside. Pages in the first, their files in the others."""
    hub, table = f"Travel {key(1)}", f"Bookings {key(2)}"
    parts = [[], [], []]
    parts[0].append((f"{hub}.md", "# Travel\n\n" + "\n".join(f"- [Page {n}](Travel/{urllib.parse.quote(page_name(n))}.md)" for n in range(0, PAGES, 100))
                     + f"\n\n- [x] Pack the tent\n\n[Bookings](Travel/{urllib.parse.quote(table)}.csv)\n"))
    for n in range(PAGES):
        city = CITIES[n % 5]
        text = f"# Page {n}\n\nWe walked through {city}, day {n}. See [the next one](Page%20{(n + 1) % PAGES}%20{key((n + 1) % PAGES + 4096)}.md)."
        if n < FILES:
            text += f"\n\n[sound {n}.dat](Page%20{n}/sound%20{n}.dat)"
        # (the last pages are in the third zip, so links go from one zip to another)
        parts[0 if n < PAGES - 50 else 2].append((f"Travel/{page_name(n)}.md", text + "\n"))
    rows = "Name,Status,Cost,When,Tags\n" + "".join(
        f'Trip {n},{"Done" if n % 2 else "Open"},{n * 10},"January {n + 1}, 2024","sea, {CITIES[n % 5].lower()}"\n' for n in range(20))
    parts[0].append((f"Travel/{table}.csv", "\ufeff" + rows))
    parts[0].append((f"Travel/{table}_all.csv", "\ufeff" + rows))
    for n in range(20):
        parts[0].append((f"Travel/Bookings/Trip {n} {key(n + 512)}.md",
                         f"# Trip {n}\n\nStatus: {'Done' if n % 2 else 'Open'}\nCost: {n * 10}\nWhen: January {n + 1}, 2024\nTags: sea, {CITIES[n % 5].lower()}\n\nLeaves at nine, from pier {n}.\n"))
    for n in range(FILES):
        parts[1 + n % 2].append((f"Travel/Page {n}/sound {n}.dat", None))
    out = []
    for i, files in enumerate(parts):
        p = folder / f"Export-block-{i + 1}.zip"
        inner = folder / f"ExportBlock-Part-{i + 1}.zip"
        with zipfile.ZipFile(inner, "w", zipfile.ZIP_STORED) as z:
            for name, text in files:
                z.writestr(zipfile.ZipInfo(WRAP + name, (2024, 3, 5, 10, 20, 30)), os.urandom(PER) if text is None else text)
        # (the second is packed again, which can't be read in place)
        with zipfile.ZipFile(p, "w", zipfile.ZIP_DEFLATED if i == 1 else zipfile.ZIP_STORED, compresslevel=1) as z:
            z.write(inner, inner.name)
        inner.unlink()
        out.append(p)
    return out


def trilium(path):
    def note(i, title, kind="text", mime="text/html", file=None, dir=None, attributes=(), children=(), attachments=(), **more):
        return {"isClone": False, "noteId": i, "notePath": ["root", i], "title": title, "notePosition": 10, "prefix": None, "isExpanded": False,
                "type": kind, "mime": mime, "attributes": list(attributes), "format": "html", "attachments": list(attachments),
                **({"dataFileName": file} if file else {}), **({"dirFileName": dir} if dir else {}), **({"children": list(children)} if children else {}), **more}
    meta = {"formatVersion": 2, "appVersion": "0.63.7", "files": [
        note("garden", "Garden", dir="Garden", file="Garden.html", attributes=[{"type": "label", "name": "outdoors", "value": "", "isInheritable": False, "position": 10}], children=[
            note("beans", "Runner beans", file="Runner beans.html", attributes=[
                {"type": "label", "name": "sown", "value": "2024-05-01", "isInheritable": False, "position": 10},
                {"type": "relation", "name": "beside", "value": "roses", "isInheritable": False, "position": 20}]),
            note("roses", "Roses", file="Roses.html")])]}
    page = "<html><head><meta charset='utf-8'><title>{0}</title></head><body><div class='content'><h1>{0}</h1><div class='ck-content'>{1}</div></div></body></html>".format
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("!!!meta.json", json.dumps(meta))
        z.writestr("Garden.html", page("Garden", "<p>What grows where.</p>"))
        z.writestr("Garden/Runner beans.html", page("Runner beans", "<p>Up the south wall, next to the <a class='reference-link' href='Roses.html'>Roses</a>. Marmalade compost.</p>"))
        z.writestr("Garden/Roses.html", page("Roses", "<p>Pruned in July.</p>"))


def drive(work, home, env):
    """A remote with a paper, a "Google Doc" (rclone lists one without a size) and a picture, through the repo's fake rclone."""
    (work / "drive").mkdir()
    (work / "drive/Plans").mkdir()
    (work / "drive/Plans/Shed.md").write_text("# The shed\n\nCedar boards, a green door and a weathervane.\n")
    (work / "drive/Letter.html").write_text("<html><body><p>Dear Harper, the periwinkle teapot arrived.</p></body></html>")
    (work / "drive/roof.png").write_bytes(b"not taken")
    for p in (work / "drive").rglob("*.*"):
        os.utime(p, (1_700_000_000, 1_700_000_000))
    (home / "rclone.conf").write_text(json.dumps({"gdrive": {"type": "local"}}))
    fake = work / "rclone"
    fake.write_text(f"""#!{sys.executable} -I
import json, subprocess, sys
r = subprocess.run([{str(base.ROOT / "tests/bin/rclone")!r}, *sys.argv[1:]], capture_output=True)
out = r.stdout
if "lsjson" in sys.argv and r.returncode == 0:
    rows = json.loads(out)
    for x in rows:
        if x.get("Name") == "Letter.html":
            x["Size"] = -1
    out = json.dumps(rows).encode()
sys.stdout.buffer.write(out)
sys.stderr.buffer.write(r.stderr)
sys.exit(r.returncode)
""")
    fake.chmod(0o755)
    env["PYTTS_RCLONE"] = str(fake)


def rows(home, sql, *args):
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True, timeout=30)
    try:
        return con.execute(sql, args).fetchall()
    finally:
        con.close()


class Sender:
    """Sends a file as the page does, dropping the connection now and then."""

    def __init__(self, app):
        self.app, self.drops = app, 0

    def piece(self, q, body):
        req = urllib.request.Request(f"http://127.0.0.1:{self.app.port}/api/import/upload?{urllib.parse.urlencode(q)}", data=body, method="POST",
                                     headers={**self.app.headers(), "Content-Type": "application/octet-stream"})
        try:
            with base.OPEN.open(req, timeout=60) as r:
                return r.status, json.loads(r.read())
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read() or b"{}")

    def send(self, path, stop_after=None):
        size = path.stat().st_size
        q = {"name": path.name, "size": size, "changed": 1, "at": 0}
        st, got = self.piece(q, b"")
        assert st == 200, got
        n = 0
        with open(path, "rb") as f:
            while got["have"] < size:
                f.seek(got["have"])
                part = f.read(3 << 20)
                n += 1
                if n % 40 == 7:  # the answer is lost: the same piece again, which must not be kept twice
                    self.drops += 1
                    self.piece({**q, "at": got["have"]}, part)
                st, got = self.piece({**q, "at": got["have"]}, part)
                assert st == 200, got
                if stop_after and n >= stop_after:
                    break
        return got


def look(app, at, shots, given, sync_playwright):
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=os.environ.get("CHROME"), args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
        for size, (w, h) in {"desktop": (1440, 900), "phone": (390, 844)}.items():
            c = b.new_context(viewport={"width": w, "height": h}, device_scale_factor=2)
            page = c.new_page()
            bad = []
            page.on("pageerror", lambda e: bad.append(str(e)))
            page.goto(f"{at}/?token={app.token}", wait_until="networkidle")
            page.goto(f"{at}/capture/notes")
            page.get_by_role("button", name="Bring more notes").wait_for(timeout=30000)
            page.screenshot(path=shots / f"done-{size}.png", full_page=True)
            page.get_by_role("button", name="Bring more notes").click()
            page.screenshot(path=shots / f"begin-{size}.png", full_page=True)
            # sent from the page, through a connection that goes away in the middle
            cut = {"n": 0}

            def drop(route):
                cut["n"] += 1
                route.abort() if cut["n"] == 3 else route.continue_()
            page.route("**/api/import/upload?*", drop)
            with page.expect_file_chooser() as fc:
                page.get_by_role("button", name="Choose the zip files").click()
            fc.value.set_files(str(given))
            page.get_by_role("button", name="Bring them over").wait_for(timeout=60000)
            page.screenshot(path=shots / f"look-{size}.png", full_page=True)
            wide = page.evaluate("document.documentElement.scrollWidth <= window.innerWidth")
            # (the phone's is the same file chosen again: it goes on from its end)
            check(not bad and wide and cut["n"] >= (3 if size == "desktop" else 1), f"the page at a {size}'s size: a file sent over a dropped connection, looked into, nothing cut off ({bad}, {wide}, {cut['n']} parts)")
            if size == "phone":
                page.get_by_role("button", name="Bring them over").click()
                page.get_by_role("heading", name="from Notion").wait_for(timeout=60000)
                check(True, "brought in from the page")
                rid = rows(app.home, "SELECT id FROM resources WHERE path LIKE '%/Notes/Notion/Travel/Page 7.md'")[0][0]
                page.goto(f"{at}/resource/x{rid}")
                page.get_by_text("Linked from").wait_for(timeout=30000)
                link = page.locator(".fusion-notes").get_by_text("the next one", exact=True).first
                link.wait_for(timeout=60000)
                page.screenshot(path=shots / "note.png", full_page=True)
                check(link.count() > 0, "a note opens on its page, with what it links to")
            c.close()
        b.close()


def pages(app, env, shots, given):
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        print("SKIP the pages: no Playwright for this Python")
        return
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(base.WORK), stdout=open(base.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    at = f"http://127.0.0.1:{port}"

    def answers():
        try:
            return base.http("GET", at + "/", raw=True)[0]
        except OSError:
            return 0
    try:
        until("the web app answers", answers, lambda s: s == 200, 30)
        look(app, at, shots, given, sync_playwright)
    finally:
        web.terminate()
        web.wait()


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    work = base.WORK
    shutil.rmtree(work, ignore_errors=True)
    given = work / "Downloads"
    given.mkdir(parents=True)
    t0 = time.time()
    zips = notion(given)
    total = sum(p.stat().st_size for p in zips)
    print(f"an invented Notion export of {total / 1e9:.2f} GB, {PAGES + 21} pages and {FILES} files, made in {time.time() - t0:.0f} s")
    if BIG >= 2300:
        check(total > 2 * (1 << 30), "it's over 2 GB")
    home, env = base.make_home()
    drive(work, home, env)
    app = base.App(env, home)
    app.start()
    notes = home / "added/Notes/Notion"

    def state():
        return app.api("GET", "/api/import")[1]
    slow = []
    done = threading.Event()

    def ask():
        while not done.wait(1):
            t = time.time()
            try:
                app.api("GET", "/api/info")
                slow.append(time.time() - t)
            except OSError:
                pass
    try:
        v = state()
        check(v["work"] is None and v["last"] is None and not v["mac"], "nothing brought yet")
        t = time.time()
        s = Sender(app)
        got = s.send(zips[1], stop_after=5)
        check(0 < got["have"] < got["size"], "a file half sent")
        app.proc.kill()
        app.proc.wait()
        app.start()
        st, again = s.piece({"name": zips[1].name, "size": zips[1].stat().st_size, "changed": 1, "at": 0}, b"")
        check(again["have"] == got["have"], "Fusion killed while it's sent: what came is still there")
        st, v = app.api("POST", "/api/import/look", {"uploads": [again["id"]]})
        check(st == 400 and "hasn't come whole" in str(v), "a file half sent isn't looked into")
        ups = [s.send(p)["id"] for p in zips]
        print(f"sent in {time.time() - t:.0f} s, {s.drops} pieces twice")
        big = str(1 << 50)
        st, v = s.piece({"name": "huge.zip", "size": big, "changed": 1, "at": 0}, b"x")
        check(st == 400 and "isn't room" in str(v), "a file larger than the disk isn't begun")
        t = time.time()
        st, v = app.api("POST", "/api/import/look", {"uploads": ups})
        x = v["exports"][0] if st == 200 else {}
        check(st == 200 and len(v["exports"]) == 1 and x["name"] == "Notion" and x["notes"] == PAGES + 22 and x["files"] == FILES and x["tables"] == 1,
              f"looked into, all three as one ({time.time() - t:.0f} s) {({k: x.get(k) for k in ('notes', 'files', 'tables', 'left')})}")

        threading.Thread(target=ask, daemon=True).start()
        t = time.time()
        st, v = app.api("POST", "/api/import/start", {"uploads": ups})
        check(st == 200 and v["work"], "started, and answered at once")
        until("some came", state, lambda s: (s["work"] or {}).get("done", 0) >= 60 or not s["work"], 120, 0.02)
        jobs = app.api("GET", "/api/jobs")[1]
        check("Bringing your notes in" in json.dumps(jobs), "in the Jobs list")
        app.proc.kill()
        app.proc.wait()
        half = sum(1 for _ in notes.rglob("*.md"))
        check(0 < half < PAGES, f"killed in the middle ({half} notes)")
        app.start()
        v = until("it goes on by itself", state, lambda s: s["work"] and s["work"]["done"] > half or s["last"], 60, 0.02)
        check(bool(v["work"]), "it goes on by itself")
        st, v = app.api("POST", "/api/import/stop")
        v = until("stopped", state, lambda s: not s["work"], 30, 0.1)
        check(v["stopped"] and len(v["waiting"]) == 1 and v["last"] is None, "stopped")
        app.api("POST", "/api/import/start")
        v = until("all of it", state, lambda s: s["last"] and not s["work"], 1200, 1)
        r = v["last"]["report"] or {}
        print(f"brought in in {time.time() - t:.0f} s")
        check(not v["last"]["error"] and r["notes"] == PAGES + 22 and r["files"] == FILES and r["failed"] == [] and r["loose"] == 0, f"all of it came {v['last']['error']} {({k: r.get(k) for k in ('notes', 'files', 'new', 'loose', 'links')})}")
        check(not any((home / "imports/in").iterdir()) and not (home / "imports/work").exists(), "what was sent is deleted, and nothing half done is left")
        import hashlib
        with zipfile.ZipFile(zips[2]) as z, zipfile.ZipFile(io.BytesIO(z.read(z.namelist()[0])) if BIG < 1000 else z.open(z.namelist()[0])) as i:
            name = f"{WRAP}Travel/Page 1/sound 1.dat"
            check(hashlib.sha256(i.read(name)).digest() == hashlib.sha256(next(notes.rglob("sound 1.dat")).read_bytes()).digest(), "a file with a note is as it was, byte for byte")
        text = (notes / f"Travel/Page {PAGES - 51}.md").read_text()
        check(f"[the next one](Page%20{PAGES - 50}.md)" in text, f"a link from one zip to another works {text[-120:]!r}")

        # the same again: nothing new
        def bring(**ask):
            app.api("POST", "/api/import/start", ask)
            return until("again", state, lambda s: not s["work"], 600, 0.5)["last"]
        mine = notes / "Travel/Page 3.md"
        mine.write_text(mine.read_text() + "\nMy own line.\n")
        before = {p: p.stat().st_mtime_ns for p in notes.rglob("*") if p.is_file()}
        t = time.time()
        last = bring(paths=[str(p) for p in zips])
        r = last["report"]
        check(r["new"] == 0 and r["changed"] == 0 and {p: p.stat().st_mtime_ns for p in notes.rglob("*") if p.is_file()} == before,
              f"the same export again changes nothing, and a changed note stays ({time.time() - t:.0f} s) {({k: r[k] for k in ('new', 'changed', 'same', 'kept')})}")
        check(all(p.exists() for p in zips), "files given by their path are left alone")

        # in the library
        like = f"{notes.resolve()}/%"
        n = until("in the library", lambda: rows(home, "SELECT COUNT(*) FROM resources WHERE path LIKE ? AND path LIKE '%.md'", like)[0][0], lambda x: x >= PAGES + 22, 900, 5)
        check(n == PAGES + 22, f"every note is in the library ({n}, {time.time() - t:.0f} s)")
        done.set()
        slow.sort()
        check(slow and slow[int(len(slow) * .95)] < 2, f"the app answered all along (half within {slow[len(slow) // 2] * 1000:.0f} ms, 95% within {slow[int(len(slow) * .95)] * 1000:.0f} ms, slowest {slow[-1]:.1f} s)")

        def group(name):
            return rows(home, "SELECT r.id, r.path FROM collections c JOIN collection_resources m ON m.collection_id = c.id "
                        "JOIN resources r ON r.id = m.resource_id WHERE c.name = ? AND m.how = 'added'", name)
        a = until("the database", lambda: group("Bookings"), lambda x: len(x) >= 20, 120, 2)
        check(len(a) == 20, f"the database is a collection of its rows ({len(a)})")
        a = until("the workspace", lambda: group("Travel"), lambda x: len(x) >= PAGES, 240, 2)
        check(len(a) >= PAGES, f"what was at the top is a collection ({len(a)})")
        trip = rows(home, "SELECT id FROM resources WHERE path LIKE '%/Bookings/Trip 3.md'")[0][0]
        _, info = app.api("GET", f"/api/resources/x{trip}")
        f = [x["data"] for x in info["facts"] if x["producer"] == "notes.import@1"]
        check(f and f[0].get("fields", {}).get("Cost") == 30 and f[0]["note"]["types"]["Cost"] == "number" and f[0]["note"]["from"] == "notion", f"its columns are its facts {f[:1]}")
        _, tags = app.api("GET", "/api/tags")
        check("bergen" in json.dumps(tags), f"its tags are tags {json.dumps(tags)[:120]}")
        st, _ = app.api("POST", "/api/resources/collect", {"collection": "Bookings", "action": "remove", "resources": [f"x{trip}"]})
        check(st == 200 and len(group("Bookings")) == 19, "one taken out of the collection")
        _, v = app.api("GET", f"/api/import/note?resource=x{trip}")
        check([x["title"] for x in v["note"]["above"]] == ["Travel", "Bookings"], f"where a note is {v['note']['above']}")
        t0 = time.time()
        found = until("found by its words", lambda: app.api("GET", "/api/search/all?q=pier")[1], lambda x: "Trip" in json.dumps(x), 1500, 3)
        check("Trip" in json.dumps(found), f"the last notes are found by their words ({time.time() - t0:.0f} s)")

        # Trilium's zip put in like any other file: known for what it is, and brought in as notes
        (home / "added").mkdir(exist_ok=True)
        trilium(work / "garden.trilium")
        shutil.copy(work / "garden.trilium", home / "added/garden.trilium")
        beans = home / "added/Notes/Trilium/Garden/Runner beans.md"
        until("Trilium's notes", beans.exists, bool, 240, 1)
        t = beans.read_text() if beans.exists() else ""
        check("[Roses](Roses.md)" in t and "Marmalade" in t and "sown" in t, f"a Trilium export added like any file comes in as notes {t[:80]!r}")
        check(not rows(home, "SELECT path FROM resources WHERE name LIKE '%meta.json'"), "and isn't unpacked as a plain zip")
        got = until("the relation", lambda: rows(home, "SELECT id FROM resources WHERE path LIKE '%/Trilium/Garden/Roses.md'"), bool, 240, 2)
        _, v = app.api("GET", f"/api/import/note?resource=x{got[0][0]}") if got else (0, {"note": {"back": []}})
        check([x["title"] for x in v["note"]["back"]] == ["Runner beans"], f"what links to a note {v['note']['back']}")
        until("nothing at work", state, lambda s: not s["work"], 60)

        time.sleep(25)
        check(len(group("Bookings")) == 19, "the one taken out stays out")

        # documents of a watched folder on a remote
        st, v = app.api("POST", "/api/watch", {"path": f"gdrive:{work / 'drive'}", "options": {"kinds": ["document", "webpage"]}})
        check(st == 200, f"a remote folder watched for documents ({st} {str(v)[:120]})")
        app.api("POST", "/api/watch/scan")
        there = home / "added/gdrive"
        n = until("the papers", lambda: sorted(p.name for p in there.rglob("*.*")), lambda x: len(x) == 2, 200, 2)
        check(n == ["Letter.html", "Shed.md"], f"its documents are copied here, one without a size too, and no picture {n}")
        got = until("read", lambda: json.dumps(app.api("GET", "/api/search/all?q=periwinkle")[1]), lambda x: "Letter" in x, 240, 3)
        check("Letter" in got, "and found by their words")

        # one small zip for the page
        small = given / "Export-small.zip"
        with zipfile.ZipFile(small, "w") as z:
            z.writestr(f"{WRAP}Reading list {key(9)}.md", "# Reading list\n\nA book about maps.\n")
            z.writestr(f"{WRAP}Reading list/cover.dat", os.urandom(20 << 20))
        shots = work / "shots"
        shots.mkdir()
        pages(app, env, shots, small)
    finally:
        done.set()
        app.stop()

    # the command line, somewhere else; and a stand-in for the Notes app
    env2 = {**env, "PYTTS_HOME": str(work / "home2")}
    (work / "home2").mkdir()
    r = subprocess.run([str(base.RUST), "import", "--look", str(work / "garden.trilium")], env=env2, capture_output=True, text=True)
    check(r.returncode == 0 and "Trilium: 3 notes" in r.stdout, f"fusion import --look {r.stdout[:100]} {r.stderr[-200:]}")
    r = subprocess.run([str(base.RUST), "import", str(work / "garden.trilium")], env=env2, capture_output=True, text=True)
    check(r.returncode == 0 and "3 new" in r.stdout, f"fusion import {r.stdout[:100]} {r.stderr[-200:]}")
    r = subprocess.run([str(base.RUST), "import", str(base.WORK / "media")], env=env2, capture_output=True, text=True)
    check(r.returncode == 1 and r.stderr, f"a folder without notes is told: {r.stderr.strip()[:120]}")
    if sys.platform != "darwin":  # on a Mac it would ask for the notes of whoever runs this
        r = subprocess.run([str(base.RUST), "import", "--apple-notes"], env=env2, capture_output=True, text=True)
        check(r.returncode == 1 and "only on a Mac" in r.stderr, "the Notes app is only on a Mac")

    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
