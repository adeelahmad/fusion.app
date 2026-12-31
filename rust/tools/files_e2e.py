"""Files, the folders as they are on disk (ADR-194), on the real binary and in a real browser, on a copy of the HTTP fixture with
invented files (never real data):

- by calls: the folders, a new folder, rename, move, star, the trash and back, an earlier version, a folder saved as a zip,
  files added into a folder with the folders they were in; what's in the trash is in no list and no search; a file moved or
  thrown away while Fusion looks at the folder isn't taken for a new one or a lost one;
- by hand: the page, dragging a file onto a folder and Undo, several at once, the trash, a name dialog, a phone's width.

    TMPDIR=$HOME/scratch/tmp python3 rust/tools/files_e2e.py [--calls]        (needs playwright and pillow)

Work folder: FILES_WORK, else PARITY_FIXTURES/files-e2e; removed at the end unless KEEP=1. SHOTS=<folder> keeps pictures."""
import io
import json
import os
import re
import shutil
import signal
import sqlite3
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402
import collections_e2e as col  # noqa: E402  (its invented files, pictures of the page and axe)

base.WORK = Path(os.environ.get("FILES_WORK") or base.FIXTURES / "files-e2e")
check, until = base.check, base.until


class Stay(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *a):
        return None


NO_FOLLOW = urllib.request.build_opener(urllib.request.ProxyHandler({}), Stay)


def upload(app, folder, name, data, **more):
    q = urllib.parse.urlencode({"folder": str(folder), **more})
    b = "invented-boundary"
    body = (f'--{b}\r\nContent-Disposition: form-data; name="file"; filename="{name}"\r\n'
            f"Content-Type: application/octet-stream\r\n\r\n").encode() + data + f"\r\n--{b}--\r\n".encode()
    req = urllib.request.Request(f"http://127.0.0.1:{app.port}/api/added?{q}", data=body, method="POST",
                                 headers={**app.headers(), "Content-Type": f"multipart/form-data; boundary={b}"})
    with base.OPEN.open(req, timeout=60) as r:
        return json.loads(r.read())["added"][0]


def by_calls(app, home, trip):
    def names(path):
        st, v = app.api("GET", "/api/files/in?" + urllib.parse.urlencode({"path": str(path)}))
        return [i["name"] for i in v["items"]] if st == 200 else v

    def rows(sql, *a):
        con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
        try:
            return con.execute(sql, a).fetchall()
        finally:
            con.close()

    def look():
        app.api("POST", "/api/watch/scan", {})

    st, _ = app.api("POST", "/api/watch", {"path": str(trip), "options": {"kinds": ["image", "document", "email", "webpage"]}})
    check(st == 200, f"a folder of a trip is watched ({st})")
    look()
    until("the files catalogued", lambda: rows("SELECT count(*) FROM resources WHERE path LIKE ?", f"{trip}%")[0][0], lambda n: n >= 9, 150)
    ref = {Path(p).name: f"x{i}" for i, p in rows("SELECT id, path FROM resources WHERE path LIKE ?", f"{trip}%")}
    st, v = app.api("GET", "/api/files/places")
    check(st == 200 and [p["name"] for p in v["places"]][0] == "My files" and any(p["name"] == "Trip" for p in v["places"]), f"the folders ({v})")
    check(len(names(trip)) == 9, f"the folder as it is on disk ({names(trip)})")

    st, v = app.api("POST", "/api/files/folder", {"in": str(trip), "name": "Bookings"})
    book = Path(v["path"])
    check(st == 200 and book.is_dir(), "a new folder")
    hotel, flight = trip / "Hotel booking.txt", trip / "Flight confirmed.eml"
    before = rows("SELECT count(*) FROM resources")[0][0]
    st, v = app.api("POST", "/api/files/move", {"refs": [ref["Hotel booking.txt"]], "paths": [str(flight)], "to": str(book)})
    check(st == 200 and len(v["done"]) == 2 and (book / hotel.name).is_file() and not hotel.exists(), f"two files moved into it ({v})")
    st, v = app.api("POST", "/api/files/rename", {"ref": ref["Hotel booking.txt"], "name": "Hotel in Lisbon"})
    check(st == 200 and v["name"] == "Hotel in Lisbon.txt", f"renamed, its ending kept ({v})")
    look()
    base.time.sleep(4)
    check(rows("SELECT count(*) FROM resources")[0][0] == before, "looking at the folder again makes no second file of what moved")
    st, r = app.api("GET", f"/api/resources/{ref['Hotel booking.txt']}")
    check(st == 200 and "Hotel in Lisbon" in json.dumps(r), f"it's the same file under its new name ({st})")

    app.api("POST", "/api/files/star", {"paths": [str(book)], "refs": [ref["Tram 28.jpg"]]})
    st, v = app.api("GET", "/api/files/starred")
    check({i["name"] for i in v["items"]} == {"Bookings", "Tram 28.jpg"}, f"a folder and a picture starred ({v})")

    # the trash
    def found():
        l = app.api("GET", "/api/search/all?every=1&per=100&quiet=1")[1]["results"]
        w = app.api("GET", "/api/search/all?q=euros+breakfast&quiet=1")[1]["results"]
        r = app.api("GET", "/api/resources?per=200")[1]
        return ("Hotel in Lisbon" in json.dumps(l), "Hotel in Lisbon" in json.dumps(w), "Hotel in Lisbon" in json.dumps(r))
    was = until("the booking's words found", found, lambda f: f[0] and f[1], 60)
    check(was[0] and was[1], f"the booking is in the library and found by its words ({was})")
    st, v = app.api("POST", "/api/files/trash", {"paths": [str(book)]})
    entry = v["entries"][0]
    check(st == 200 and not book.exists(), "the folder goes to the trash")
    check(not any(found()), f"and what's in it is in no list and no search ({found()})")
    look()
    base.time.sleep(4)
    check(rows("SELECT state FROM resources WHERE id = ?", int(ref["Hotel booking.txt"][1:]))[0][0] == "trashed", "looking again leaves it in the trash")
    st, v = app.api("GET", "/api/files/trash")
    check(v["items"][0]["name"] == "Bookings" and v["items"][0]["files"] == 2, f"the trash says what it holds ({v})")
    st, v = app.api("POST", "/api/files/restore", {"entries": [entry]})
    check(st == 200 and (book / "Hotel in Lisbon.txt").is_file() and found()[:2] == was[:2], f"put back, and found again ({v}, {found()})")

    rec = rows("SELECT id, path, name FROM media ORDER BY id LIMIT 1")[0]
    app.api("POST", "/api/watch", {"path": str(Path(rec[1]).parent)})
    heard = lambda: rec[2] in json.dumps(app.api("GET", "/api/search?per=100")[1])  # noqa: E731
    check(heard(), "a recording is in the list")
    st, v = app.api("POST", "/api/files/trash", {"refs": [f"m{rec[0]}"]})
    check(st == 200 and v["done"] and not heard(), f"in the trash it isn't ({v})")
    app.api("POST", "/api/files/restore", {"entries": v["entries"]})
    check(heard() and Path(rec[1]).is_file(), "and put back it is")

    # added into a folder, with the folders it was in; the same name replaced
    a = upload(app, trip, "plan.txt", b"Day one: the castle.\n", below="Plans/May")
    check(Path(a["path"]) == trip / "Plans/May/plan.txt", f"a dropped folder keeps its folders ({a})")
    b = upload(app, trip / "Plans/May", "plan.txt", b"Day one: the river.\n", same="replace")
    check(b.get("replaced") is True and Path(a["path"]).read_text().endswith("river.\n"), f"the same name replaced ({b})")
    c = upload(app, trip / "Plans/May", "plan.txt", b"Day one: the zoo.\n")
    check(c["name"] == "plan (2).txt", f"or kept beside it ({c})")
    st, v = app.api("GET", "/api/files/one?" + urllib.parse.urlencode({"path": a["path"]}))
    check(len(v["versions"]) == 1, f"with its earlier version ({v.get('versions')})")
    app.api("POST", f"/api/files/versions/{v['versions'][0]['id']}/restore", {})
    check(Path(a["path"]).read_text().endswith("castle.\n"), "gone back to")

    st, z = app.raw("/api/files/download?" + urllib.parse.urlencode({"path": str(trip)}))
    inside = zipfile.ZipFile(io.BytesIO(z)).namelist() if st == 200 else []
    check("Trip/Bookings/Hotel in Lisbon.txt" in inside and not any("/." in n for n in inside), f"the folder as a zip ({len(inside)} in it)")
    # a link opens the one folder, for someone with no token and from outside
    def visit(path, data=None, cookie="", host="files.example.com"):
        q = urllib.request.Request(f"http://127.0.0.1:{app.port}{path}", data=data, headers={"Host": host, "Cookie": cookie})
        try:
            with NO_FOLLOW.open(q, timeout=30) as r:
                return r.status, r.read(), r.headers
        except urllib.error.HTTPError as e:
            return e.code, e.read(), e.headers
    st, v = app.api("POST", "/api/files/share", {"path": str(book), "days": 7, "password": "tram 28"})
    link = f"/s/{v['made']['id']}"
    check(st == 200 and v["outside"] is None and v["made"]["address"] is None, f"a link made, and Fusion says there's no way in yet ({v['outside']})")
    code, page, _ = visit(link)
    check(code == 200 and b"password" in page and b"Hotel" not in page and b"Bookings" not in page, "it asks for its password and names nothing")
    check(visit(link, b"password=no")[0] == 403, "a wrong password opens nothing")
    code, _, h = visit(link, b"password=tram+28")
    cookie = (h.get("Set-Cookie") or "").split(";")[0]
    code2, page, h2 = visit(link, cookie=cookie)
    check(code == 303 and code2 == 200 and b"Hotel in Lisbon.txt" in page and str(trip).encode() not in page, "the right one opens the folder")
    code, words, h2 = visit(link + "/file?p=Hotel%20in%20Lisbon.txt", cookie=cookie)
    check(code == 200 and words == (book / "Hotel in Lisbon.txt").read_bytes() and "attachment" in h2["Content-Disposition"]
          and "no-store" in h2["Cache-Control"], f"and a file in it is saved ({code})")
    check(visit(link + "/file?p=..%2FTiles.jpg", cookie=cookie)[0] == 404, "nothing beside it opens")
    check(visit("/api/files/places", cookie=cookie)[0] in (401, 403), "and nothing else of Fusion does")
    app.api("DELETE", link.replace("/s/", "/api/files/share/"))
    check(visit(link, cookie=cookie)[0] == 404, "stopped, it opens nothing")
    for path in ("/etc", str(home), str(trip / "..")):
        st, _ = app.api("GET", "/api/files/in?" + urllib.parse.urlencode({"path": path}))
        check(st >= 400, f"{Path(path).name} isn't one of the folders ({st})")
    return ref


def by_hand(app, address, trip):
    from playwright.sync_api import sync_playwright
    url = f"{address}/files?" + urllib.parse.urlencode({"path": str(trip)})
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=col.CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
        page = b.new_page(viewport={"width": 1500, "height": 1000}, device_scale_factor=2 if col.SHOTS else 1)
        wrong = []
        page.on("pageerror", lambda e: wrong.append(str(e)))
        page.on("console", lambda m: m.type == "error" and wrong.append(m.text[:300]))
        page.goto(f"{address}/?token={app.token}", wait_until="networkidle")
        page.goto(url, wait_until="networkidle")
        rows = page.locator(".fu-filerow")
        rows.first.wait_for()
        row = lambda name: rows.filter(has=page.get_by_role("link", name=name, exact=True))  # noqa: E731
        check(row("Bookings").count() == 1 and row("Tiles.jpg").count() == 1, f"the page shows the folder ({rows.count()})")
        page.wait_for_timeout(600)
        col.shot(page, "1-list")
        col.readable(page, "the list")
        row("Tiles.jpg").drag_to(row("Bookings"))
        until("dragged", lambda: (trip / "Bookings/Tiles.jpg").is_file(), bool, 10)
        check((trip / "Bookings/Tiles.jpg").is_file(), "a file dragged onto a folder moves there")
        page.get_by_role("button", name="Undo").click()
        until("undone", lambda: (trip / "Tiles.jpg").is_file(), bool, 10)
        check((trip / "Tiles.jpg").is_file(), "and Undo brings it back")
        row("Tiles.jpg").wait_for()
        for n in ("Tiles.jpg", "Tram 28.jpg"):
            page.get_by_role("checkbox", name=f"Select {n}").check()
        col.shot(page, "2-chosen")
        page.get_by_role("group", name="What to do with these").get_by_role("button", name="Move", exact=True).click()
        page.get_by_role("dialog").get_by_role("button", name="Plans").click()
        page.get_by_role("button", name="Move to Plans").wait_for()
        col.shot(page, "3-move")
        col.readable(page, "moving")
        page.get_by_role("button", name="Move to Plans").click()
        until("moved", lambda: (trip / "Plans/Tram 28.jpg").is_file(), bool, 10)
        check((trip / "Plans/Tiles.jpg").is_file() and (trip / "Plans/Tram 28.jpg").is_file(), "two moved with the dialog")
        row("Tiles.jpg").wait_for(state="detached")
        row("Packing list.md").get_by_role("button", name=re.compile("^More for")).click()
        page.get_by_role("menuitem", name="Rename…").click()
        page.get_by_role("dialog").get_by_role("textbox").fill("What to pack")
        page.keyboard.press("Enter")
        row("What to pack.md").wait_for()
        check((trip / "What to pack.md").is_file(), "renamed with the dialog")
        row("What to pack.md").locator(".fu-filelook").click()
        page.get_by_role("button", name="Rename", exact=True).wait_for()
        page.wait_for_timeout(1200)
        col.shot(page, "4-details")
        # (what a busy button said aloud stays in Spectrum's hidden live region a few seconds, its picture's name gone)
        page.locator("[role=log] [role=img]").first.wait_for(state="detached", timeout=15000)
        col.readable(page, "a file's details")
        page.get_by_role("button", name="Grid").or_(page.get_by_role("radio", name="Grid")).first.click()
        page.wait_for_timeout(700)
        col.shot(page, "5-grid")
        col.readable(page, "the grid")
        page.get_by_role("button", name="List", exact=True).or_(page.get_by_role("radio", name="List")).first.click()
        page.locator("input[type=file]")
        # dropped from the desktop, with a name that's there
        drop = """async ([name, text]) => { let d = new DataTransfer(); d.items.add(new File([text], name, {type: 'text/plain'}));
            let at = document.querySelector('.fu-droppage'); for (let t of ['dragenter', 'dragover', 'drop']) at.dispatchEvent(new DragEvent(t, {dataTransfer: d, bubbles: true, cancelable: true})); }"""
        page.evaluate(drop, ["What to pack.md", "Passports and hats.\n"])
        page.get_by_role("button", name="Replace").click()
        until("replaced", lambda: (trip / "What to pack.md").read_text(), lambda t: "hats" in t, 15)
        check("hats" in (trip / "What to pack.md").read_text(), "a file dropped on the page replaces the one there")
        page.get_by_role("button", name="Go back to it").wait_for()
        col.shot(page, "6-versions")
        wide = page.locator(".fu-fileversions li b").first.bounding_box()
        check(wide["width"] > 90 and wide["height"] < 60, f"each earlier version's day is on one line ({wide})")
        page.get_by_role("button", name="Go back to it").click()
        until("gone back", lambda: (trip / "What to pack.md").read_text(), lambda t: "hats" not in t, 10)
        check("hats" not in (trip / "What to pack.md").read_text(), "and the earlier version comes back")
        row("What to pack.md").get_by_role("button", name=re.compile("^More for")).click()
        page.get_by_role("menuitem", name="Move to the trash").click()
        row("What to pack.md").wait_for(state="detached")
        page.goto(f"{address}/files?view=trash", wait_until="networkidle")
        page.get_by_role("button", name="Put back").wait_for()
        col.shot(page, "7-trash")
        col.readable(page, "the trash")
        page.get_by_role("button", name="Put back").click()
        until("put back", lambda: (trip / "What to pack.md").is_file(), bool, 10)
        check((trip / "What to pack.md").is_file(), "put back from the trash")
        # shared by a link
        page.goto(url, wait_until="networkidle")
        row("Tiles.jpg" if (trip / "Tiles.jpg").exists() else "Bookings").get_by_role("button", name=re.compile("^More for")).click()
        page.get_by_role("menuitem", name="Share with a link").click()
        page.get_by_role("button", name="Make a link").click()
        page.get_by_role("button", name="Make another link").wait_for()
        page.wait_for_timeout(500)
        col.shot(page, "8-share")
        col.readable(page, "sharing")
        page.goto(f"{address}/files?view=shared", wait_until="networkidle")
        page.get_by_role("list", name="Shared by a link").wait_for()
        col.shot(page, "8-shared")
        col.readable(page, "what's shared")
        guest = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=2, is_mobile=True, bypass_csp=True).new_page()  # (axe is a script, which the page itself refuses)
        st, v = app.api("GET", "/api/files/shared")
        guest.goto(f"http://127.0.0.1:{app.port}/s/{v['links'][0]['id']}", wait_until="networkidle")
        check("Bookings" in guest.title(), f"a visitor sees what's shared ({guest.title()})")
        col.shot(guest, "8-visitor")
        col.readable(guest, "the visitor's page")
        page.get_by_role("button", name=re.compile("^Stop the link")).click()
        page.get_by_text("Nothing is shared.").wait_for()
        check(guest.reload().status == 404, "stopped on the page, it opens nothing")
        page.goto(f"{address}/files?view=starred", wait_until="networkidle")
        row("Bookings").wait_for()
        col.shot(page, "8-starred")
        page.close()

        phone = b.new_page(viewport={"width": 390, "height": 844}, device_scale_factor=2, is_mobile=True, has_touch=True)
        phone.on("pageerror", lambda e: wrong.append(str(e)))
        phone.goto(f"{address}/?token={app.token}", wait_until="networkidle")
        phone.goto(url, wait_until="networkidle")
        phone.locator(".fu-filerow").first.wait_for()
        phone.wait_for_timeout(700)
        wide = phone.evaluate("document.documentElement.scrollWidth")
        check(wide <= 391, f"nothing wider than a phone ({wide})")
        col.shot(phone, "9-phone")
        col.readable(phone, "the page on a phone")
        b.close()
        check(not wrong, f"no errors on the page ({wrong[:4]})")


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    trip = base.WORK / "Trip"
    col.files(trip)
    app = base.App(env, home)
    app.start()
    web = None
    try:
        by_calls(app, home, trip)
        if col.CHROME and "--calls" not in sys.argv:
            port = base.free_port()
            address = f"http://127.0.0.1:{port}"
            web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                                   cwd=str(base.WORK), stdout=open(base.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
            until("the web app answers", lambda: col.up(address), lambda s: s == 200, 30)
            by_hand(app, address, trip)
    finally:
        if web:
            web.send_signal(signal.SIGINT)
            web.wait(timeout=30)
        app.stop()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
