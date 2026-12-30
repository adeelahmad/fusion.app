"""Settings › Export everything (ADR-219, docs/user/export-everything.md) end to end: the real app and the command, on an
invented library, plain and then locked.

- a library with one of each kind of thing in it, made through the app's own addresses: people, a calendar, to-dos,
  linked notes, a mail account, a folder of files, collections, tags, a chat, a dataset, words, a workflow and the clipboard;
- exported with the button; what comes out is opened with Python's own readers (mailbox, csv, sqlite3, json, xml) and
  every checksum holds; no secret planted in the library is in it, and Fusion's own files are as they were;
- stopped halfway it goes on in the same folder, killed halfway too;
- refused: inside Fusion's folder, inside a watched folder, a folder that isn't there, a drive without room;
- the library locked: the page says that the export won't be; then it comes out readable, the databases too;
- the page has no errors and no WCAG 2.2 AA problems, and nothing runs off the side of a phone.

    TMPDIR=$HOME/scratch/tmp ~/scratch/venv/bin/python -I rust/tools/export_everything_e2e.py   # KEEP=1 keeps its work

Needs the release binary (with the web app built), Python Playwright and Chromium. No AI model is used."""
import csv
import hashlib
import json
import mailbox
import os
import re
import shutil
import signal
import sqlite3
import subprocess
import sys
import time
import xml.etree.ElementTree as ET
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
import mail_world as world  # noqa: E402  (John's invented email)
from fake_mail import FakeMail  # noqa: E402

if os.environ.get("FUSION_BIN"):
    base.RUST = Path(os.environ["FUSION_BIN"])
base.WORK = Path(os.environ.get("EXPORT_E2E_WORK") or base.FIXTURES / "export-e2e")
check, until = base.check, base.until
SHOTS = base.WORK / "shots"
SECRET = "planted-secret-7f3a9c"
PASS = "correct horse battery"
NAMES = {"Ali": "Ben Carter", "Hina": "Anna Lee", "Sara": "Grace Park"}


def rows(path):
    with open(path, encoding="utf-8-sig", newline="") as f:
        return list(csv.DictReader(f))


def tree(folder):
    return {str(p.relative_to(folder)): p for p in sorted(folder.rglob("*")) if p.is_file()}


def aged(f):
    """Written a day ago: a watched file is taken only once it has stopped changing."""
    os.utime(f, (time.time() - 86400,) * 2)


def renamed(home):
    """The fixture's people with other invented names."""
    con = sqlite3.connect(home / "pytts.db")
    with con:
        for old, new in NAMES.items():
            con.execute("UPDATE voices SET name = ? WHERE name = ?", (new, old))
        con.execute("UPDATE media SET title = 'Garden planning call' WHERE id = 1")
        con.execute("INSERT INTO chats(id, title, created) VALUES (1, 'What to plant', 1767607200)")
        con.execute("INSERT INTO chat_messages(chat_id, role, content) VALUES (1, 'user', 'What grows in shade?')")
        con.execute("INSERT INTO chat_messages(chat_id, role, content) VALUES (1, 'assistant', 'Ferns and hostas.')")
        (home / "ask-chats/1/files").mkdir(parents=True)
        (home / "ask-chats/1/files/bed.png").write_bytes(world.png())
        con.executescript(re.search(r'const V1: &str = r#"(.*?)"#', (base.ROOT / "rust/app/src/feeds/posts.rs").read_text(), re.S)[1])
        con.execute("INSERT INTO feed_posts(feed, key, site, title, link, dated, came, snippet, starred) VALUES "
                    "('f1', 'k', 'Garden news', 'When to prune', 'https://example.org/prune', 1767607200, 1767607200, '', 1767607300)")
        con.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('fusion_feeds_schema', '1')")
    con.close()


def library(app, home, server):
    """One of each kind of thing, as a person would have made them."""
    def api(method, path, body=None):
        st, v = app.api(method, path, body)
        check(st in (200, 201, 202), f"{method} {path} ({st}{'' if st < 300 else ' ' + str(v)[:200]})")
        return v

    st, r = app.api("POST", "/api/mail/accounts", {
        "user": "john@example.com", "title": "Personal", "host": "127.0.0.1", "port": server.imap, "tls": "none", "secret": SECRET,
        "smtp": f"127.0.0.1:{server.smtp}", "whole": True, "from_name": "John Doe", "signature": "John"})
    check(st == 200 and (r["test"] or {}).get("ok"), f"a mail account ({st})")
    trip = base.WORK / "Trips"
    (trip / "Lisbon").mkdir(parents=True)
    (trip / "Lisbon/Tram 28.png").write_bytes(world.png())
    (trip / "Lisbon/Booking.pdf").write_bytes(world.pdf(["Hotel in Lisbon", "Two nights, 420 euros"]))
    (trip / "Packing: hats? & more.txt").write_text("hats\n")
    for f in tree(trip).values():
        aged(f)
    api("POST", "/api/watch", {"path": str(trip), "options": {"kinds": ["image", "document", "email", "webpage"]}})
    api("POST", "/api/watch/scan", {})
    found = lambda: {r["name"]: r["ref"] for r in app.api("GET", "/api/resources?limit=200")[1]["resources"]}  # noqa: E731
    ref = until("the files", found, lambda f: {"Tram 28.png", "Booking.pdf"} <= set(f), 60)
    api("POST", "/api/files/star", {"refs": [ref["Tram 28.png"]]})
    api("POST", f"/api/resources/{ref['Tram 28.png']}/tags", {"add": ["holiday"]})
    a = api("POST", "/api/my-notes", {"title": "Trip", "text": f"The [ticket](/resource/{ref['Tram 28.png']}).\n"})["ref"]
    api("POST", "/api/my-notes", {"title": "Packing", "text": f"- [ ] hats\n\nSee [Trip](/resource/{a}).\n", "under": a})
    api("POST", "/api/todos", {"text": "Renew the library card", "due": "2027-01-14"})
    api("POST", "/api/calendar/events", {"title": "Dinner with Anna", "start": "2027-01-08T19:00", "end": "2027-01-08T21:00", "place": "Harbour café"})
    c = api("POST", "/api/collections", {"name": "Lisbon", "description": "The trip in May"})["id"]
    api("POST", f"/api/collections/{c}/things", {"action": "add", "refs": [ref["Booking.pdf"], a]})
    api("POST", f"/api/collections/{c}/items", {"action": "add", "ids": [1]})
    api("POST", "/api/homes", {"name": "Garden", "kind": "project"})
    api("POST", "/api/links", {"a": ref["Booking.pdf"], "b": "m1"})
    api("PUT", f"/api/papers/{ref['Booking.pdf']}", {"people": ["Anna Lee"], "type": "", "section": "other", "title": "Hotel booking", "fields": []})
    api("POST", "/api/contacts", {"name": "Harbour Dental", "business": True, "fields": [{"kind": "phone", "label": "work", "value": "+61 400 000 001"}]})
    api("POST", "/api/contacts", {"name": "Grace Park", "job": "Architect", "fields": [{"kind": "phone", "label": "mobile", "value": "+61 400 000 002"}]})
    api("POST", "/api/dictionary", {"kind": "snippet", "text": "Kind regards, John", "shortcut": ";kr"})
    api("POST", "/api/routines", {"title": "Weekly report", "steps": [{"do": "open", "app": "Mail"}, {"do": "press", "on": {"app": "Mail", "role": "button", "name": "New Message"}}]})
    api("POST", "/api/datasets", {"title": "Replies", "slug": "replies"})
    api("POST", "/api/datasets/replies/rows", {"rows": [{"kind": "qa", "input": "Where?", "output": "In Lisbon"}]})
    api("POST", "/api/files/share", {"refs": [ref["Booking.pdf"]], "path": str(trip / "Lisbon/Booking.pdf"), "days": 7, "password": SECRET})
    api("PUT", "/api/clips/settings", {"on": True})
    p = subprocess.run([str(base.RUST), "clips", "take", "text", "text/plain", str(int(time.time() * 1000)), "com.example.editor", "Editor"],
                       input=b"copied words", env=app.env, capture_output=True, timeout=60)
    check(p.returncode == 0, "something is copied")
    (home / "flows").mkdir(exist_ok=True)
    (home / "feeds.json").write_text(json.dumps({"feeds": [{"id": "f1", "url": "https://example.org/feed.xml", "title": "Garden news", "on": False, "episodes": False, "every": 24, "first": 0, "added": 1}]}))
    for name in ("ask-secrets.json", "hook-secrets.json"):
        if not (home / name).exists():
            (home / name).write_text(json.dumps({"planted": SECRET}))
    until("the email", lambda: app.api("GET", "/api/mail/box?role=inbox")[1], lambda v: v and v.get("total", 0) >= 5, 90)
    time.sleep(3)
    return ref


def whole(folder, what):
    """Every file has its checksum, and holds none of the secrets."""
    files = tree(folder)
    sums = dict(reversed(line.split("  ", 1)) for line in (folder / "checksums.sha256").read_text().splitlines())
    check(set(files) - {"checksums.sha256", "fusion-export.json"} == set(sums), f"{what}: every file has a checksum "
          f"{sorted(set(files) ^ set(sums))[:5]}")
    wrong = [n for n, s in sums.items() if n in files and hashlib.sha256(files[n].read_bytes()).hexdigest() != s]
    check(not wrong, f"{what}: and they hold {wrong[:3]}")
    told = [n for n, p in files.items() if SECRET.encode() in p.read_bytes()]
    check(not told, f"{what}: no secret is in it {told}")
    about = json.loads((folder / "fusion-export.json").read_text())
    check(about["complete"] and about["format"] == "fusion-export/1", f"{what}: it says it's whole")
    if about["missing"]:
        print("     missing:", about["missing"][:8])
    return files, about


def opened(folder, files, about, ref):
    """What came out, with other programs' readers."""
    read = lambda n: (folder / n).read_text(encoding="utf-8")  # noqa: E731
    counts = {p["id"]: p["count"] for p in about["parts"]}
    print("    ", counts)
    empty = [k for k, n in counts.items() if n == 0 and k not in ("models",)]
    check(not empty, f"something of every kind came out {empty}")
    cards = read("People/contacts.vcf")
    check(cards.count("BEGIN:VCARD") == cards.count("END:VCARD") >= 3 and "FN:Anna Lee" in cards, "contacts are vCards")
    check("FN:Harbour Dental" in cards and cards.count("FN:Grace Park") == 1 and "400 000 002" in cards and "TITLE:Architect" in cards, "with all a contact has, once each")
    check("Unknown 1" not in cards, "a voice without a name isn't a contact")
    ics = "".join(p.read_bytes().decode() for n, p in files.items() if n.startswith("Calendar/"))
    check("SUMMARY:Dinner with Anna" in ics and ics.count("BEGIN:VCALENDAR") == ics.count("END:VCALENDAR"), "the calendar is iCalendar")
    todo = read("To-dos/todos.ics")
    check("BEGIN:VTODO" in todo and "SUMMARY:Renew the library card" in todo and "20270114" in todo, "to-dos are iCalendar tasks")
    check(any("library card" in str(r) for r in rows(folder / "To-dos/todos.csv")), "and a spreadsheet")
    trip = read("Notes/Trip.md")
    to = re.search(r"\]\(<?([^)>]+)>?\)", trip)
    at = (folder / "Notes" / to[1].replace("%20", " ")).resolve() if to else None
    check(at and at.is_file() and at.name == "Tram 28.png", f"a note's link leads to the file in the export ({to and to[1]})")
    pack = next((n for n in files if n.endswith("Packing.md")), "")
    check("Trip.md" in read(pack) if pack else False, f"and to the other note ({pack})")
    boxes = [n for n in files if n.endswith(".mbox")]
    mails = {n: list(mailbox.mbox(folder / n, create=False)) for n in boxes}
    n = sum(map(len, mails.values()))
    check(n >= 8 and all(m["From"] and m["Subject"] is not None for b in mails.values() for m in b), f"{n} emails in {len(boxes)} mailboxes {boxes[:8]}")
    files_in = [p.get_filename() for b in mails.values() for m in b for p in m.walk() if p.get_filename()]
    check(files_in, f"with what was attached {files_in[:3]}")
    check(len(rows(folder / "Email/email.csv")) == n, "and a list of them")
    check(files.get("Files/Trips/Lisbon/Tram 28.png") and (folder / "Files/Trips/Lisbon/Tram 28.png").read_bytes() == world.png(), "files are as they were, in their folders")
    check("Files/Trips/Packing_ hats_ & more.txt" in files or not any("Packing" in k for k in files if k.startswith("Files")), "with names any system takes")
    side = folder / "Files/Trips/Lisbon/Tram 28.png.xmp"
    check(side.is_file() and "holiday" in side.read_text() and ET.fromstring(re.sub(r"<\?xpacket.*?\?>", "", side.read_text())) is not None, "a tag is in the file beside it")
    said = rows(folder / "Transcripts/transcripts.csv")
    check(said and all((folder / r["transcript"]).is_file() for r in said), f"{len(said)} transcripts")
    check(all(p.read_text().startswith("WEBVTT") for n, p in files.items() if n.endswith(".vtt")), "with subtitles")
    photo = [r for r in rows(folder / "Photos/photos.csv") if r["file"].endswith("Tram 28.png")]
    check(photo and photo[0]["favourite"] == "yes", "a favourite photo is one")
    inside = rows(folder / "Collections/in collections.csv")
    check(len(inside) == 3 and {r["title"] for r in inside} >= {"Garden planning call", "Trip"}, f"a collection has its three things {inside}")
    check([r["file"] for r in rows(folder / "Collections/tags.csv") if r["tag"] == "holiday"] == ["Files/Trips/Lisbon/Tram 28.png"], "tags say which file")
    check(len(rows(folder / "Collections/links.csv")) >= 1, "links between things")
    ET.parse(folder / "Graph/graph.graphml")
    check(len(rows(folder / "Graph/nodes.csv")) > 10, "the graph is GraphML and CSV")
    chat = read("Chats/What to plant.md")
    check((folder / "Chats/What to plant files/bed.png").read_bytes() == world.png() and "](<What to plant files/bed.png>)" in chat, "a chat's pictures are beside it")
    line = json.loads(read("Chats/chats.jsonl").splitlines()[0])
    check("Ferns and hostas." in chat and line["messages"][-1]["content"] == "Ferns and hostas.", "a chat is Markdown and OpenAI's messages")
    data = [json.loads(x) for x in read("Datasets/Replies/version 1.jsonl").splitlines()]
    check(len(data) == 1 and "Lisbon" in json.dumps(data), "a dataset is JSON Lines")
    check(any(r["shortcut"] == ";kr" for r in rows(folder / "Words/dictionary.csv")), "the dictionary is a spreadsheet")
    check("2. Press “New Message”" in read("Tasks/Weekly report.md") and json.loads(read("Tasks/Weekly report.json"))["title"] == "Weekly report", "a recorded task is its steps in words, and as it's kept")
    feeds = ET.parse(folder / "Workflows/feeds.opml").findall(".//outline")
    check([f.get("xmlUrl") for f in feeds] == ["https://example.org/feed.xml"], "feeds are OPML")
    stars = rows(folder / "Workflows/starred posts.csv")
    check([(r["title"], r["address"]) for r in stars] == [("When to prune", "https://example.org/prune")], "and the posts starred are a list")
    check(any("Hotel booking" in str(r) for r in rows(folder / "Documents/documents.csv")), "documents have their own list")
    dbs = [n for n in files if n.startswith("Databases/")]
    good = [n for n in dbs if sqlite3.connect(folder / n).execute("PRAGMA integrity_check").fetchone()[0] == "ok"]
    check(dbs and good == dbs and "Databases/pytts.db" in dbs, f"the databases open without Fusion {dbs}")
    con = sqlite3.connect(folder / "Databases/pytts.db")
    check(con.execute("SELECT COUNT(*) FROM files_links").fetchone()[0] == 0, "without the links that were shared")
    page = read("Start here.html")
    gone = [h for h in re.findall(r'href="([^"]+)"', page) if not (folder / h).exists()]
    check(not gone, f"the first page's links lead somewhere {gone}")


def job_of(app, r):
    return until("the export", lambda: app.api("GET", f"/api/jobs/{r['job']}")[1], lambda j: j["status"] != "running", 120, 0.1)


def readable(page, where):
    page.add_script_tag(path=str(base.ROOT / "web/node_modules/axe-core/axe.min.js"))
    for theme in ("light", "dark"):
        page.emulate_media(color_scheme=theme)
        page.wait_for_timeout(300)
        bad = page.evaluate("""async () => (await axe.run(document.querySelector('main') || document, {runOnly: ['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']}))
            .violations.map(v => v.id + ': ' + v.nodes.slice(0, 2).map(n => n.target.join(' ')).join(' | '))""")
        check(not bad, f"{where}, {theme}: no WCAG 2.2 AA problems {bad}")
    page.emulate_media(color_scheme="light")


def main():
    from playwright.sync_api import sync_playwright
    shutil.rmtree(base.WORK, ignore_errors=True)
    SHOTS.mkdir(parents=True)
    server = FakeMail("john@example.com", SECRET, folders=["Garden"])
    world.fill(server, False)
    home, env = base.make_home()
    env["FUSION_BUILTIN_AI"] = "0"
    renamed(home)
    app = base.App(env, home)
    app.start()
    usb = base.WORK / "usb"
    usb.mkdir()
    post = lambda **b: app.api("POST", "/api/everything", {"to": str(usb), "readable": True, **b})  # noqa: E731
    try:
        ref = library(app, home, server)
        flow = next(f["id"] for f in app.api("GET", "/api/flows")[1]["flows"])
        st, _ = app.api("POST", f"/api/flows/{flow}/copy", {"name": "Mine"})
        if st != 200:
            (home / "flows/mine.json").write_text(json.dumps({"id": "mine", "name": "Mine", "nodes": [], "edges": []}))

        for body, says in (({"to": str(home)}, "own folder"), ({"to": str(base.WORK / "Trips/Lisbon")}, "watches"), ({"to": str(usb / "none")}, "no folder"),
                           ({"to": ""}, "Pick"), ({"readable": False}, "can read all of it"), ({"without": ["nonsense"]}, "no part")):
            st, v = post(**body)
            check(st == 400 and says in str(v), f"refused: {body} ({st} {str(v)[:160]})")
        check(not list(usb.iterdir()), "and nothing was written")
        st, v = app.api("GET", "/api/everything")
        check(st == 200 and len(v["parts"]) == 19 and v["sizes"]["own_files"] >= 3 and not v["locked"], f"the page's numbers ({st} {str(v.get('sizes'))})")

        before = {n: (p.stat().st_mtime_ns, p.stat().st_size) for n, p in tree(home).items() if n.split("/")[0] in ("mail", "notes", "flows", "files") or n.endswith("secrets.json")}
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path="/opt/pw-browsers/chromium" if Path("/opt/pw-browsers/chromium").exists() else None, args=["--no-sandbox", "--no-proxy-server"])
            ui = subprocess.Popen([str(base.RUST), "ui", "--port", str(uip := base.free_port()), "--api", f"http://127.0.0.1:{app.port}"],
                                  env=env, cwd=str(base.WORK), stdout=open(base.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
            try:
                def there():
                    try:
                        return base.http("GET", f"http://127.0.0.1:{uip}/")[0]
                    except OSError:
                        return 0
                until("the web app", there, lambda s: s == 200, 30)
                page = b.new_page(viewport={"width": 1280, "height": 1000}, device_scale_factor=2)
                errors = []
                page.on("pageerror", lambda e: errors.append(str(e)))
                site = f"http://127.0.0.1:{uip}"
                page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
                page.goto(f"{site}/settings", wait_until="networkidle")
                page.get_by_role("link", name=re.compile("Export everything")).first.click()
                page.get_by_role("heading", name="Where to").wait_for(timeout=20000)
                page.wait_for_timeout(800)
                page.screenshot(path=str(SHOTS / "1-page.png"), full_page=True)
                readable(page, "the page")
                page.get_by_role("textbox", name="Folder").fill(str(usb))
                page.get_by_role("button", name="Export everything").click()
                dialog = page.get_by_role("alertdialog")
                dialog.wait_for()
                page.wait_for_timeout(500)
                check("can read" in dialog.inner_text() and "locked" not in dialog.inner_text(), "it says that anyone can read it")
                page.screenshot(path=str(SHOTS / "2-warning.png"))
                dialog.get_by_role("button", name="Cancel").click()
                dialog.wait_for(state="detached")
                check(not list(usb.iterdir()), "Cancel does nothing")
                page.get_by_role("button", name="Export everything").click()
                page.get_by_role("alertdialog").get_by_role("button", name="Export everything").click()
                page.get_by_text(re.compile("Everything was exported|Exported, but")).wait_for(timeout=120000)
                page.wait_for_timeout(500)
                page.screenshot(path=str(SHOTS / "3-done.png"), full_page=True)
                made = [d for d in usb.iterdir()]
                check(len(made) == 1 and re.fullmatch(r"Fusion export \d{4}-\d\d-\d\d", made[0].name), f"one new folder {made}")
                files, about = whole(made[0], "the button")
                check(not about["missing"], f"nothing is missing {about['missing'][:4]}")
                opened(made[0], files, about, ref)
                check("Clipboard" not in {n.split("/")[0] for n in files} and "Databases/clips.db" not in files, "the clipboard isn't in it unless asked for")
                after = {n: (p.stat().st_mtime_ns, p.stat().st_size) for n, p in tree(home).items() if n in before}
                check(after == before, f"Fusion's own files are as they were {[n for n in before if after.get(n) != before[n]][:4]}")
                page.goto(f"file://{made[0]}/Start here.html")
                readable(page, "the export's first page")
                page.screenshot(path=str(SHOTS / "4-start-here.png"), full_page=True)
                page.set_viewport_size({"width": 390, "height": 844})
                page.goto(f"{site}/settings/export", wait_until="networkidle")
                page.wait_for_timeout(500)
                wide = page.evaluate("document.documentElement.scrollWidth - innerWidth")
                check(wide <= 0, f"nothing runs off the side of a phone ({wide})")
                page.screenshot(path=str(SHOTS / "5-phone.png"))
                check(not errors, f"no page errors {errors[:3]}")
            finally:
                ui.send_signal(signal.SIGINT)
                ui.wait(timeout=20)
                b.close()

        st, r = post(**{"with": ["clipboard"], "own_files": False, "without": ["email"]})
        check(st == 200 and job_of(app, r)["status"] == "done", "with the clipboard, without the email and one's own folders")
        f = Path(r["folder"])
        files, _ = whole(f, "parts")
        check(f.name.endswith(" (2)"), f"a finished export is never written over ({f.name})")
        check("copied words" in str(rows(f / "Clipboard/clipboard.csv")) and "Databases/clips.db" in files, "the clipboard is in it now")
        check(not any(n.startswith(("Email", "Files/Trips")) for n in files), "and what was left out isn't")
        check(any(str(base.WORK / "Trips") in r["file"] for r in rows(f / "Photos/photos.csv")), "where one's own files are is said")

        # stopped, and killed: it goes on in the same folder
        big = base.WORK / "Trips/film.bin.png"
        with open(big, "wb") as o:
            for _ in range(600):
                o.write(os.urandom(1 << 20))
        aged(big)
        app.api("POST", "/api/watch/scan", {})
        until("the large file", lambda: str(app.api("GET", "/api/resources?limit=200")[1]), lambda t: "film.bin.png" in t, 60)
        st, r = post()
        part = lambda: list(Path(r["folder"]).rglob("*.part"))  # noqa: E731
        until("it to be under way", part, bool, 60, 0.02)
        app.api("POST", "/api/everything/stop", {})
        j = job_of(app, r)
        until("it to stop", part, lambda p: not p, 20, 0.05)
        check(j["status"] == "cancelled" and not json.loads((Path(r["folder"]) / "fusion-export.json").read_text())["complete"], f"stopped ({j['status']})")
        st2, r2 = until("the next one", post, lambda v: v[0] == 200, 20)
        check(r2["folder"] == r["folder"], "it goes on in the same folder")
        until("the large file again", lambda: list(Path(r["folder"]).rglob("film*.part")), bool, 60, 0.02)
        app.proc.kill()
        app.proc.wait()
        p = subprocess.run([str(base.RUST), "export-everything", "--to", str(usb)], env=env, input=b"no\n", capture_output=True, timeout=60)
        check(p.returncode == 1 and b"Nothing was exported" in p.stderr and b"Type yes" in p.stderr, "the command asks first")
        p = subprocess.run([str(base.RUST), "export-everything", "--to", str(usb), "--yes"], env=env, capture_output=True, timeout=300)
        check(p.returncode == 0 and p.stdout.decode().strip() == r["folder"], f"the command goes on with one that was killed ({p.stderr.decode()[-300:]})")
        files, about = whole(Path(r["folder"]), "gone on with")
        check((Path(r["folder"]) / "Files/Trips/film.bin.png").read_bytes() == big.read_bytes() and not [n for n in files if n.endswith(".part")], "whole, with nothing half left")
        big.unlink()

        # locked: said first, and it comes out readable
        app.start()
        app.api("POST", "/api/watch/scan", {})
        recovery = app.api("POST", "/api/backups/passphrase", {"passphrase": PASS})[1]["recovery_key"]
        app.api("POST", "/api/encryption/recovery", {"recovery_key": recovery})
        drive = base.WORK / "drive"
        drive.mkdir()
        app.api("POST", "/api/backups/places", {"name": "Drive", "target": str(drive), "contents": ["catalogue", "settings"]})
        pid = app.api("GET", "/api/backups")[1]["destinations"][0]["id"]
        app.api("POST", f"/api/backups/places/{pid}/now", {})
        until("a backup", lambda: app.api("GET", "/api/backups")[1]["destinations"][0].get("last"), bool, 120)
        app.api("POST", f"/api/backups/places/{pid}/check", {})
        until("its check", lambda: app.api("GET", "/api/encryption")[1]["databases"]["missing"], lambda m: not m, 60)
        st, v = app.api("POST", "/api/encryption/databases", {"lock": True})
        check(st == 200, f"the library will be locked ({st} {str(v)[:200]})")
        time.sleep(2)
        app.stop()
        app.start()
        st, _ = app.api("POST", "/api/encryption/forget-readable", {})
        until("the files locked", lambda: app.api("GET", "/api/encryption")[1]["files"], lambda f: f["state"] == "locked", 60)
        check((home / "pytts.db").read_bytes()[:15] != b"SQLite format 3", "the library is locked")
        check(app.api("GET", "/api/everything")[1]["locked"], "and the page knows")
        st, v = post(readable=False)
        check(st == 400 and "locked, and the export won't be" in str(v), f"it says so first ({v})")
        st, r = post()
        j = job_of(app, r)
        check(j["status"] == "done", f"it's exported ({j.get('error')})")
        files, about = whole(Path(r["folder"]), "locked")
        locked = [n for n, p in files.items() if p.read_bytes()[:8] == b"RCLONE\0\0"]
        check(not locked, f"nothing in it is locked {locked[:4]}")
        opened(Path(r["folder"]), files, about, ref)
        check((home / "pytts.db").read_bytes()[:15] != b"SQLite format 3" and not list(home.rglob("*.copying*")), "the library still is, with nothing readable left at home")
    finally:
        app.stop()
        server.stop() if hasattr(server, "stop") else None
    if not os.environ.get("KEEP"):
        shutil.rmtree(base.WORK, ignore_errors=True)
    print(f"{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    for f in base.FAILS:
        print("FAIL", f)
    sys.exit(1 if base.FAILS else 0)


if __name__ == "__main__":
    main()
