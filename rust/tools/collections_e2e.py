"""Collections of anything (ADR-175) on the real binary and in a real browser, on a copy of the HTTP fixture with invented
pictures and papers (never real data):

- a collection made before holds what it held, and reading it makes no tables;
- pictures, documents, an email, a web page, a recording, a person and another collection in one; own order, columns,
  board, saved view, rules that pick files, the same through the phone's names (`GET things`, `GET holds` are on its list);
- a summary and a question about a collection reach its files, and only its own (a stand-in model, tests/fake_llm.py);
- the page, by hand: Add, list, gallery, table (a cell typed in), board (a card moved), dragging, a view, a phone's width.

    TMPDIR=$HOME/scratch/tmp python3 rust/tools/collections_e2e.py        (needs playwright and pillow)

Work folder: COLLECTIONS_WORK, else PARITY_FIXTURES/collections-e2e; removed at the end unless KEEP=1. SHOTS=<folder> keeps
pictures of the page."""
import json
import os
import re
import shutil
import signal
import sqlite3
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import a11y_check  # noqa: E402  (axe, for every way of showing a collection)
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tests"))
from fake_llm import FakeLLM, _content  # noqa: E402

base.WORK = Path(os.environ.get("COLLECTIONS_WORK") or base.FIXTURES / "collections-e2e")
check = base.check
SHOTS = Path(os.environ["SHOTS"]) if os.environ.get("SHOTS") else None
CHROME = os.environ.get("CHROME") or next(
    (str(p) for p in Path("/opt/pw-browsers").glob("chromium-*/chrome-linux*/chrome")), None)
SCENES = {"Harbour at dusk.jpg": ((252, 176, 112), (70, 62, 110), (30, 40, 70)), "Tram 28.jpg": ((190, 220, 240), (240, 200, 90), (120, 100, 80)),
          "Hill viewpoint.jpg": ((130, 190, 235), (90, 140, 90), (50, 90, 60)), "Tiles.jpg": ((235, 240, 245), (60, 110, 180), (30, 70, 130))}


def scene(path, sky, mid, near):
    from PIL import Image, ImageDraw
    im = Image.new("RGB", (960, 720), sky)
    d = ImageDraw.Draw(im)
    for y in range(420):
        k = y / 420
        d.line([(0, y), (960, y)], fill=tuple(int(a + (255 - a) * k * 0.5) for a in sky))
    d.ellipse([660, 120, 780, 240], fill=(255, 246, 214))
    d.polygon([(0, 470), (240, 300), (470, 430), (700, 280), (960, 440), (960, 720), (0, 720)], fill=mid)
    d.polygon([(0, 590), (320, 500), (620, 600), (960, 520), (960, 720), (0, 720)], fill=near)
    im.save(path, quality=88)


def files(folder):
    folder.mkdir()
    for name, colours in SCENES.items():
        scene(folder / name, *colours)
    (folder / "Packing list.md").write_text("# Packing list\n\nPassports, chargers, walking shoes, sun cream.\n")
    (folder / "Hotel booking.txt").write_text("Hotel booking\n\nThree nights from 12 May. Breakfast included. 420 euros, paid on arrival.\n")
    (folder / "Budget for the trip.txt").write_text("Budget for the trip\n\nFlights 380, hotel 420, food 300.\n")
    (folder / "Flight confirmed.eml").write_text("From: Harbour Air <bookings@harbourair.example>\nTo: nina@example.net\nSubject: Flight confirmed\n"
                                                 "Date: Mon, 6 Apr 2026 09:12:00 +0000\nMessage-ID: <f1@harbourair.example>\nContent-Type: text/plain\n\nYou leave at 07:40 on 12 May.\n")
    (folder / "Ten things to see.html").write_text("<html><head><title>Ten things to see in Lisbon</title></head><body><h1>Ten things to see in Lisbon</h1><p>Start with the tram.</p></body></html>")


def names_for_pictures(home):
    """Other invented names for the fixture's people and recordings, so pictures of the page read like a family's."""
    con = sqlite3.connect(home / "pytts.db")
    with con:
        for old, new in (("Hina", "Nina"), ("Ali", "Tom"), ("Sara", "Grace")):
            con.execute("UPDATE voices SET name = ? WHERE name = ?", (new, old))
        for i, title in enumerate(("Planning the trip", "Call with the hotel", "Voice memo from the tram")):
            con.execute("UPDATE media SET title = ? WHERE id = (SELECT id FROM media ORDER BY id LIMIT 1 OFFSET ?)", (title, i))
    con.close()


def tables(home):
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    try:
        return {r[0] for r in con.execute("SELECT name FROM sqlite_master WHERE type = 'table'")}
    finally:
        con.close()


NEW = {"collection_things", "collection_order", "collection_views", "collection_options"}


def by_calls(app, home, papers):
    # (made with the calls that were there before; the fixture has none of its own)
    app.api("POST", "/api/collections", {"name": "Meetings about money", "text": "name contains budget"})
    st, picked = app.api("POST", "/api/collections", {"name": "Favourites"})
    app.api("POST", f"/api/collections/{picked['id']}/items", {"ids": [1, 3, 6], "action": "add"})
    st, before = app.api("GET", "/api/collections")
    check(st == 200, f"two collections of recordings ({[(c['name'], c['members']) for c in before]})")
    for c in before:
        st, t = app.api("GET", f"/api/collections/{c['id']}/things?per=500")
        held = {k: v for k, v in t["counts"].items() if k in ("recording", "video")}
        check(st == 200 and sum(held.values()) == c["members"] and t["arranged"] is False,
              f"{c['name']} holds its {c['members']} recordings as before ({t['counts']})")
        check(t["rules"]["files"] is False, f"and its rules pick recordings only")
    app.api("GET", "/api/collections/kinds")
    check(not NEW & tables(home), "reading makes no tables")

    st, _ = app.api("POST", "/api/watch", {"path": str(papers), "options": {
        "kinds": ["image", "document", "email", "webpage"], "flows": {f: False for f in ("pictures", "document-text", "documents", "email", "webpage")}}})
    check(st == 200, f"a folder of pictures and papers ({st})")
    app.api("POST", "/api/watch/scan", {})

    def came():
        con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
        try:
            return {Path(p).name: f"x{i}" for i, p in con.execute("SELECT id, path FROM resources WHERE path LIKE ?", (f"{papers}%",))}
        finally:
            con.close()
    ref = base.until("the files catalogued", came, lambda r: len(r) >= 9, 150)
    check(len(ref) == 9, f"nine files came in ({sorted(ref)})")

    st, c = app.api("POST", "/api/collections", {"name": "Lisbon trip", "description": "Everything for May"})
    cid = c["id"]
    url = f"/api/collections/{cid}"
    st, other = app.api("POST", "/api/collections", {"name": "Songs for the road"})
    rec = [r["id"] for r in app.api("GET", "/api/search?per=3&sort=oldest")[1]["results"]]
    app.api("POST", f"/api/collections/{other['id']}/items", {"ids": rec[:1], "action": "add"})
    st, who = app.api("GET", "/api/speakers")
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    person = f"v{con.execute('SELECT id FROM voices WHERE name = ?', ('Nina',)).fetchone()[0]}"
    con.close()
    refs = [ref["Harbour at dusk.jpg"], f"m{rec[0]}", ref["Hotel booking.txt"], person, ref["Tram 28.jpg"], ref["Flight confirmed.eml"],
            ref["Ten things to see.html"], f"c{other['id']}", ref["Hill viewpoint.jpg"], ref["Packing list.md"], f"m{rec[1]}"]
    st, r = app.api("POST", url + "/things", {"action": "add", "refs": refs})
    check(st == 200 and r["count"] == len(refs), f"eleven things of seven kinds in one collection ({st} {r})")
    st, t = app.api("GET", url + "/things?per=100")
    kinds = {i["type"] for i in t["items"]}
    check({"picture", "recording", "document", "person", "email", "page", "collection"} <= kinds, f"each says what it is ({sorted(kinds)})")
    st, was = app.api("GET", url)
    check(st == 200 and was["members"] == 2, f"GET /api/collections/{{id}} answers as it did ({st}, {was.get('members')} recordings)")
    app.api("PUT", url + "/order", {"refs": [person], "first": True})
    st, t = app.api("GET", url + "/things")
    check(t["items"][0]["ref"] == person and t["arranged"], "put first by hand, and it stays")
    # an order, columns and values for the page
    app.api("PUT", url + "/order", {"refs": refs[:1], "before": person})
    st, col = app.api("POST", url + "/columns", {"label": "Status", "type": "choice", "options": {"choices": ["To book", "Booked", "Done"]}})
    st, price = app.api("POST", url + "/columns", {"label": "Price", "type": "number"})
    check(st == 200, f"two columns ({st} {price})")
    for r, v in ((ref["Hotel booking.txt"], "To book"), (ref["Flight confirmed.eml"], "Booked"), (ref["Ten things to see.html"], "To book"), (ref["Packing list.md"], "Done")):
        st, _ = app.api("PUT", url + "/values", {"refs": [r], "values": {col["name"]: v}})
        check(st == 200, f"a value ({st})")
    app.api("PUT", url + "/values", {"refs": [ref["Hotel booking.txt"]], "values": {price["name"]: 420}})
    st, t = app.api("GET", url + f"/things?group=field:{col['name']}")
    check([g["count"] for g in t["groups"] if g["group"] == "To book"] == [2], f"grouped by it ({t['groups']})")
    st, f = app.api("POST", "/api/collections", {"name": "Money", "text": "title contains budget"})
    st, _ = app.api("POST", f"/api/collections/{f['id']}/things", {"action": "rules", "files": True})
    st, t = app.api("GET", f"/api/collections/{f['id']}/things")
    check(ref["Budget for the trip.txt"] in [i["ref"] for i in t["items"]], f"rules pick a document ({t['counts']})")
    st, k = app.api("GET", "/api/collections/kinds")
    check(k["collections"][str(cid)]["count"] == len(refs), "how much each holds, by kind")
    st, _ = app.api("POST", url + "/things", {"action": "add", "refs": [f"c{cid}"]})
    check(st == 400, f"a collection can't hold itself ({st})")
    return cid, ref, col["name"]


class Reader(FakeLLM):
    """A model that asks what's in the collection, then reads two files: one that's in it and one that isn't."""
    reads = ()

    def agent(self, msgs, json_mode=False):
        results = [m for m in msgs if m.get("role") == "tool" or str(_content(m)).startswith("Result of ")]
        if not results:
            return self.call("list_things", {}, json_mode)
        if len(results) <= len(self.reads):
            return self.call("read_document", {"file": f"x{self.reads[len(results) - 1]}"}, json_mode)
        answer = f"The hotel is 420 euros [x{self.reads[0]}]."
        return {"content": json.dumps({"answer": answer}) if json_mode else answer}


def by_model(app, home, cid, ref):
    """Summaries and Ask read what a collection holds. The files' text is put there as the documents flow keeps it."""
    inside, outside = int(ref["Hotel booking.txt"][1:]), int(ref["Budget for the trip.txt"][1:])
    con = sqlite3.connect(home / "pytts.db", timeout=30)
    with con:
        for rid, text in ((inside, "Three nights from 12 May. 420 euros, paid on arrival."), (outside, "Flights 380, hotel 420, food 300.")):
            con.execute("DELETE FROM resource_text WHERE resource_id = ?", (rid,))
            con.execute("INSERT INTO resource_text(resource_id, kind, text) VALUES (?, 'page', ?)", (rid, text))
    con.close()
    llm = Reader()
    llm.reads = (inside, outside)
    try:
        st, _ = app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": llm.url, "ai_model": "fake-1", "ai_retries": 0})
        check(st == 200, f"the AI settings saved ({st})")
        st, r = app.api("POST", "/api/ai/run", {"collection_id": cid, "workflow": "collection_summary"})
        check(st == 200, f"a summary of the collection started ({st} {r})")
        docs = base.until("the summary", lambda: app.api("GET", f"/api/docs?collection={cid}")[1], bool, 60)
        sent = json.dumps([q["body"] for q in llm.requests])
        check(bool(docs) and "420 euros, paid on arrival" in sent, "the summary read the booking")
        check("Flights 380" not in sent, "and not a file that isn't in the collection")
        del llm.requests[:]
        st, r = app.api("POST", "/api/ask", {"question": "How much is the hotel?", "collection_id": cid})
        run = base.until("the answer", lambda: app.api("GET", f"/api/ask/runs/{r['run']}")[1],
                         lambda x: x.get("status") in ("done", "failed", "stopped"), 60) if st == 200 else {}
        sent = json.dumps([q["body"] for q in llm.requests])
        check(run.get("status") == "done", f"a question about the collection is answered ({st} {run.get('status')} {run.get('error')})")
        check("Packing list" in sent and "Songs for the road" in sent, "Ask lists what's in the collection")
        check("420 euros, paid on arrival" in sent, "Ask read the booking")
        check("Flights 380" not in sent, "and was refused a file that isn't in the collection")
    finally:
        llm.close()


def shot(page, name):
    if SHOTS:
        SHOTS.mkdir(parents=True, exist_ok=True)
        page.screenshot(path=str(SHOTS / f"{name}.png"))


def readable(page, what):
    """No accessibility problem (axe) on the page as it stands, light and dark."""
    found = []
    for scheme in ("light", "dark"):
        page.emulate_media(color_scheme=scheme)
        page.wait_for_timeout(300)
        # (a colour still changing isn't the one people read)
        page.wait_for_function("document.getAnimations().every(a => a.playState !== 'running' || a.effect.getComputedTiming().iterations === Infinity)")
        found += [f"[{scheme}] {v['id']}: " + "; ".join(f"{n['target']} {n['html']} {n['why']}" for n in v["nodes"]) for v in a11y_check.axe_run(page)]
    page.emulate_media(color_scheme="light")
    check(not found, f"accessible: {what}" + "".join("\n    " + f for f in found))


def by_hand(app, address, cid, ref, status):
    from playwright.sync_api import sync_playwright
    url = f"/api/collections/{cid}"

    def order():
        return [i["ref"] for i in app.api("GET", url + "/things")[1]["items"]]
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
        page = b.new_page(viewport={"width": 1500, "height": 1140}, device_scale_factor=2 if SHOTS else 1)
        wrong = []
        page.on("pageerror", lambda e: wrong.append(str(e)))
        page.on("console", lambda m: m.type == "error" and wrong.append(m.text[:300]))
        page.goto(f"{address}/?token={app.token}", wait_until="networkidle")
        page.goto(f"{address}/collections", wait_until="networkidle")
        page.wait_for_timeout(600)
        check(page.locator(".fu-holds").count() >= 2, "the list says what each holds, with icons")
        shot(page, "1-all")
        # a name and Enter is a collection; a note in it is named by what's typed next
        page.get_by_role("button", name="New collection").first.click()
        page.wait_for_timeout(600)
        check("match" not in page.get_by_role("dialog").inner_text(), "nothing is counted before there's a rule")
        page.keyboard.type("Winter jobs")
        page.keyboard.press("Enter")
        page.wait_for_url("**/collections/*")
        made = int(page.url.rsplit("/", 1)[1])
        check(made != cid, "Enter makes the collection and opens it")
        page.get_by_role("button", name="New note").first.click()
        page.wait_for_function("document.activeElement?.closest('.fu-notetwo')")
        page.keyboard.type("Scrape the hull")
        base.until("the note's name", lambda: [i["title"] for i in app.api("GET", f"/api/collections/{made}/things")[1]["items"]], lambda t: t == ["Scrape the hull"], 15)
        check(True, "a new note in it takes its name from what's typed next")
        note = app.api("GET", f"/api/collections/{made}/things")[1]["items"][0]["ref"]
        app.api("DELETE", f"/api/my-notes/{note}")
        app.api("DELETE", f"/api/collections/{made}")
        page.goto(f"{address}/collections/{cid}", wait_until="networkidle")
        rows = page.locator(".fu-things > li")
        rows.first.wait_for()
        check(rows.count() == 11, f"the list shows everything ({rows.count()})")
        shot(page, "2-list")
        readable(page, "the list")
        # dragged: the third above the first
        third = order()[2]
        rows.nth(2).drag_to(rows.nth(0), target_position={"x": 300, "y": 6})
        base.until("the drag kept", order, lambda o: o[0] == third, 10)
        check(order()[0] == third, "dragged to the top, and kept")
        page.wait_for_timeout(400)
        page.get_by_role("button", name=re.compile("^Pictures")).click()
        page.wait_for_timeout(600)
        check(rows.count() == 3, f"only the pictures ({rows.count()})")
        page.get_by_role("button", name=re.compile("^Pictures")).click()
        page.get_by_role("button", name="Gallery").or_(page.get_by_role("radio", name="Gallery")).first.click()
        page.locator(".fu-gallery > li").first.wait_for()
        page.wait_for_timeout(900)
        shot(page, "3-gallery")
        readable(page, "the gallery")
        page.get_by_role("button", name="Table").or_(page.get_by_role("radio", name="Table")).first.click()
        cell = page.get_by_role("button", name=re.compile("^Price of Flight confirmed"))
        cell.click()
        page.locator(".fu-celledit input").fill("380")
        page.keyboard.press("Enter")

        def price():
            return next((i["values"] for i in app.api("GET", url + "/things")[1]["items"] if i["ref"] == ref["Flight confirmed.eml"]), {})
        base.until("the price kept", price, lambda v: 380 in v.values(), 10)
        check(380 in price().values(), f"a cell typed in, and kept ({price()})")
        page.wait_for_timeout(600)
        shot(page, "4-table")
        readable(page, "the table")
        page.get_by_role("button", name="Board").or_(page.get_by_role("radio", name="Board")).first.click()
        lane = page.locator(".fu-board > section").filter(has=page.get_by_role("heading", name=re.compile("^Booked")))
        lane.wait_for()
        card = page.locator(".fu-board li").filter(has_text="Hotel booking")
        card.drag_to(lane, target_position={"x": 140, "y": 120})

        def hotel():
            return next((i["values"].get(status) for i in app.api("GET", url + "/things")[1]["items"] if i["ref"] == ref["Hotel booking.txt"]), None)
        base.until("the card's lane kept", hotel, lambda v: v == "Booked", 10)
        check(hotel() == "Booked", f"a card dragged to another lane sets its status ({hotel()})")
        page.wait_for_timeout(600)
        shot(page, "5-board")
        readable(page, "the board")
        page.get_by_role("button", name="Save view").click()
        page.get_by_label("The view’s name").fill("By status")
        page.get_by_role("button", name="Save this view").click()
        page.get_by_role("group", name="Views").get_by_role("button", name="By status").wait_for()
        check(app.api("GET", url + "/views")[1]["views"][0]["kind"] == "board", "a view saved, with its tab")
        page.keyboard.press("Escape")
        page.get_by_role("group", name="Views").get_by_role("button", name="All", exact=True).click()
        page.get_by_role("button", name="List", exact=True).or_(page.get_by_role("radio", name="List", exact=True)).first.click()
        rows.first.wait_for()
        rows.filter(has_text="Hill viewpoint").locator("p").click()
        page.get_by_role("heading", name="In Lisbon trip").wait_for()
        page.wait_for_timeout(900)
        shot(page, "6-details")
        readable(page, "a thing's details")
        # Add, by hand: the tiles
        page.locator(".fu-kindrow").get_by_role("button", name="Add", exact=True).click()
        page.get_by_role("dialog").get_by_role("searchbox").or_(page.get_by_role("dialog").get_by_role("textbox")).first.fill("tiles")
        hit = page.locator(".fu-addlist button").filter(has_text="Tiles")
        hit.first.wait_for()
        shot(page, "7-add")
        readable(page, "adding")
        hit.first.click()
        base.until("the tiles in", order, lambda o: ref["Tiles.jpg"] in o, 10)
        check(ref["Tiles.jpg"] in order(), "found and added from the page")
        page.keyboard.press("Escape")
        page.wait_for_timeout(500)
        # taken out, and Undo
        row = rows.filter(has_text="Tiles")
        row.get_by_role("button", name=re.compile("^More for")).click()
        page.get_by_role("menuitem", name="Take out").click()
        base.until("out", order, lambda o: ref["Tiles.jpg"] not in o, 10)
        page.get_by_role("button", name="Undo").click()
        base.until("back", order, lambda o: ref["Tiles.jpg"] in o, 10)
        check(ref["Tiles.jpg"] in order(), "taken out, and Undo puts it back")
        page.close()

        phone = b.new_page(viewport={"width": 390, "height": 844}, device_scale_factor=2, is_mobile=True, has_touch=True)
        phone.on("pageerror", lambda e: wrong.append(str(e)))
        phone.goto(f"{address}/?token={app.token}", wait_until="networkidle")
        phone.goto(f"{address}/collections/{cid}", wait_until="networkidle")
        phone.locator(".fu-things > li").first.wait_for()
        phone.wait_for_timeout(700)
        wide = phone.evaluate("document.documentElement.scrollWidth")
        check(wide <= 391, f"nothing wider than a phone ({wide})")
        shot(phone, "8-phone-list")
        phone.locator(".fu-things > li").first.scroll_into_view_if_needed()
        shot(phone, "8b-phone-list")
        phone.get_by_role("button", name="Gallery").or_(phone.get_by_role("radio", name="Gallery")).first.click()
        phone.locator(".fu-gallery > li").first.wait_for()
        phone.wait_for_timeout(700)
        shot(phone, "9-phone-gallery")
        readable(phone, "the gallery on a phone")
        before = order()
        phone.locator(".fu-gallery > li").nth(1).get_by_role("button", name=re.compile("^More for")).click()
        phone.get_by_role("menuitem", name="Move to the top").click()
        base.until("moved by the menu", order, lambda o: o[0] == before[1], 10)
        check(order()[0] == before[1], "on a phone, moved with the menu")
        b.close()
        check(not wrong, f"no errors on the page ({wrong[:4]})")


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    names_for_pictures(home)
    papers = base.WORK / "Trip"
    files(papers)
    app = base.App(env, home)
    app.start()
    web = None
    try:
        cid, ref, status = by_calls(app, home, papers)
        by_model(app, home, cid, ref)
        if CHROME and "--calls" not in sys.argv:
            port = base.free_port()
            address = f"http://127.0.0.1:{port}"
            web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                                   cwd=str(base.WORK), stdout=open(base.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
            base.until("the web app answers", lambda: up(address), lambda s: s == 200, 30)
            by_hand(app, address, cid, ref, status)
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


def up(address):
    try:
        return base.http("GET", address + "/")[0]
    except OSError:
        return 0


if __name__ == "__main__":
    main()
