"""Notes of your own (docs/user/notes.md, ADR-198), on the real binary and the web app, on invented notes.

- a new note is written, kept as a Markdown file and found by its name and its words; a page is made inside it by "/";
- one left empty is gone; two windows on one note both keep what was written in them;
- what's typed is never lost: straight after New note or Today, in a window closed at once, while Fusion doesn't answer;
- a template, today's note, a star, an icon, a move by the dialog and by dragging; the tree says so;
- an older version is read and put back;
- a note whose words are only in its file (as one brought from another app) opens to be written in, with its table,
  checkboxes and links;
- a note made in a board's lane has that lane's value, changed from the note's details;
- it's downloaded, moved to the trash, put back from the message, and deleted for good;
- nothing outside this computer is asked.

    TMPDIR=$HOME/scratch/tmp ~/scratch/venv/bin/python -I rust/tools/my_notes_e2e.py

Needs Python Playwright and Chromium (/opt/pw-browsers/chromium). Screenshots in its work folder (MY_NOTES_E2E_WORK,
else PARITY_FIXTURES/my-notes-e2e), removed at the end unless KEEP=1."""
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("MY_NOTES_E2E_WORK") or base.FIXTURES / "my-notes-e2e")
check, until = base.check, base.until
IMPORTED = """What we need, and who brings it. See [the plan]({plan}).

| Thing | Who |
| --- | --- |
| Tent | Nora |
| Stove | Ben |

- [x] Book the campsite
- [ ] Buy gas

{plan_line}
"""


def saved(page):
    until("the page is kept", lambda: page.get_by_text("✓ Saved").count(), lambda n: n > 0, 20)


def ready(page):
    page.locator(".fusion-notes affine-paragraph").first.wait_for(timeout=60000)
    page.wait_for_timeout(300)


def last(page):
    page.locator(".fusion-notes affine-paragraph").last.click()
    page.wait_for_timeout(250)


def slash(page, words, name):
    page.keyboard.type("/")
    page.locator("affine-slash-menu").wait_for(timeout=10000, state="attached")
    page.keyboard.type(words, delay=60)
    page.get_by_text(name, exact=True).first.click()


def new(page, title, lines):
    """New note, its title and its lines."""
    page.get_by_role("button", name="New note").first.click()
    page.wait_for_url(re.compile(r"/notes/x\d+$"))
    ready(page)
    page.locator("doc-title rich-text").click()
    page.keyboard.type(title)
    page.keyboard.press("Enter")
    for i, line in enumerate(lines):
        if i:
            page.keyboard.press("Enter")
        page.keyboard.type(line)
    saved(page)
    page.wait_for_timeout(1000)
    return page.url.rsplit("/", 1)[1]


def tree(app, under=""):
    return [n["title"] for n in app.api("GET", "/api/my-notes" + (f"?under={under}" if under else ""))[1]["notes"]]


def browser(app, site, work):
    from playwright.sync_api import sync_playwright
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path="/opt/pw-browsers/chromium" if Path("/opt/pw-browsers/chromium").exists() else None,
                              args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
        ctx = b.new_context(viewport={"width": 1440, "height": 1000}, device_scale_factor=2)
        page = ctx.new_page()
        errors, outside = [], []
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.on("request", lambda r: outside.append(r.url)
                if r.url.startswith("http") and "127.0.0.1" not in r.url and "typekit.net" not in r.url else None)  # (React Spectrum's font)
        shot = lambda name, **k: page.screenshot(path=str(work / f"{name}.png"), **k)
        api = lambda m, u, d=None: app.api(m, u, d)
        page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
        page.goto(f"{site}/notes")
        page.get_by_text("Nothing here yet. Write your first note").wait_for(timeout=30000)
        shot("1-empty")

        # written, and a page inside it
        trip = new(page, "Lake house weekend", ["Leaving Friday at four.", "Nora brings the canoe."])
        check(tree(app) == ["Lake house weekend"], f"the note is in the tree by its name ({tree(app)})")
        last(page)
        page.keyboard.press("End")
        page.keyboard.press("Enter")
        slash(page, "page", "New page inside")
        page.wait_for_url(lambda u: not u.endswith(trip), timeout=15000)
        ready(page)
        pack = page.url.rsplit("/", 1)[1]
        page.locator("doc-title rich-text").click()
        page.keyboard.type("Packing list")
        page.keyboard.press("Enter")
        page.keyboard.type("[] Rain jackets")
        page.keyboard.press("Enter")
        page.keyboard.type("Swimming things")
        saved(page)
        until("it's named", lambda: tree(app, trip), lambda t: t == ["Packing list"], 10)
        check(tree(app, trip) == ["Packing list"], "“/ New page inside” made a page under it")
        page.get_by_label("Where it is").get_by_text("Lake house weekend").click()
        page.locator(".fu-embednoteline", has_text="Packing list").wait_for(timeout=30000)
        check(True, "and shows it in the first one by its name")
        shot("2-note")
        f = until("the files are written", lambda: sorted(app.home.glob("added/Notes/**/*.md")), lambda v: len(v) == 2 and "canoe" in v[0].read_text() and "Rain" in v[1].read_text(), 40)
        words = "\n".join(x.read_text() for x in f)
        check("Nora brings the canoe." in words and "- [ ] Rain jackets" in words, f"each is a Markdown file ({[str(x.relative_to(app.home)) for x in f]})")

        # left empty
        page.get_by_role("button", name="New note").first.click()
        page.wait_for_url(re.compile(r"/notes/x\d+$"))
        ready(page)
        empty = page.url.rsplit("/", 1)[1]
        page.get_by_label("Where it is").get_by_role("link", name="Notes").click()
        until("the empty one goes", lambda: api("GET", f"/api/my-notes/{empty}")[0], lambda s: s == 404, 10)
        check(api("GET", f"/api/my-notes/{empty}")[0] == 404, "a new note left empty is gone")

        # nothing typed is lost: no click first, a window closed at once, Fusion not answering
        words_of = lambda r: api("GET", f"/api/my-notes/{r}/markdown")[1].get("markdown") or ""
        page.get_by_role("button", name="New note").first.click()
        page.wait_for_url(re.compile(r"/notes/x\d+$"))
        ready(page)
        page.keyboard.type("Shed key")
        page.keyboard.press("Enter")
        page.keyboard.type("Under the blue pot.")
        saved(page)
        shed = page.url.rsplit("/", 1)[1]
        until("it's kept", lambda: words_of(shed), lambda t: "blue pot" in t, 10)
        check("blue pot" in words_of(shed) and "Shed key" in tree(app), "a new note takes what's typed without a click")
        gone = ctx.new_page()
        gone.goto(f"{site}/notes/{shed}")
        ready(gone)
        last(gone)
        gone.keyboard.press("End")
        gone.keyboard.type(" Spare at Nora's.")
        gone.close(run_before_unload=False)
        until("the last words are kept", lambda: words_of(shed), lambda t: "Spare at Nora" in t, 10)
        check("Spare at Nora" in words_of(shed), "a window closed right after typing keeps the last words")
        page.goto(f"{site}/notes/{shed}")
        ready(page)
        page.route("**/api/pages/**", lambda r: r.abort() if r.request.method == "PUT" else r.continue_())
        last(page)
        page.keyboard.press("End")
        page.keyboard.type(" Oil the lock.")
        page.get_by_text(re.compile("Couldn.t save")).first.wait_for(timeout=15000)
        page.unroute("**/api/pages/**")
        until("it's tried again by itself", lambda: words_of(shed), lambda t: "Oil the lock" in t, 40)
        check("Oil the lock" in words_of(shed), "words written while Fusion didn't answer are kept once it does")
        api("DELETE", f"/api/my-notes/{shed}")

        # two windows
        two = ctx.new_page()
        for w in (page, two):
            w.goto(f"{site}/notes/{trip}")
            ready(w)
        page.locator(".fusion-notes affine-paragraph").nth(0).click()
        page.keyboard.press("End")
        page.keyboard.type(" Bring snacks.")
        two.locator(".fusion-notes affine-paragraph").nth(1).click()
        two.keyboard.press("End")
        two.keyboard.type(" Ben has the paddles.")
        both = lambda w: (lambda t: "Bring snacks." in t and "Ben has the paddles." in t)(w.locator(".fusion-notes").inner_text())
        check(until("both windows have both", lambda: both(page) and both(two), bool, 15), "two windows on one note keep what's written in each")
        two.close()

        # its icon, a star, a template, today's note
        page.get_by_role("button", name="Add an icon").click()
        page.get_by_role("button", name="beach").click()
        page.get_by_role("button", name="Star", exact=True).first.click()
        until("starred", lambda: api("GET", f"/api/my-notes/{trip}")[1], lambda n: n["starred"] and n["icon"], 10)
        starred = page.get_by_role("navigation", name="Your notes").get_by_role("button", name="Starred", exact=True)
        check(until("the star shows", starred.count, lambda n: n == 1, 10) == 1, "a starred note is at the top of the tree")
        page.goto(f"{site}/notes")
        page.get_by_role("button", name="Meeting").first.click()
        page.wait_for_url(re.compile(r"/notes/x\d+$"))
        page.locator(".fusion-notes").get_by_text("Decided").wait_for(timeout=30000)
        meet = page.url.rsplit("/", 1)[1]
        check(page.locator(".fusion-notes affine-list").count() >= 4, "a template starts with its headings and lists")
        shot("3-template")
        page.goto(f"{site}/notes")
        page.get_by_role("button", name="Today", exact=True).click()
        page.wait_for_url(re.compile(r"/notes/x\d+$"))
        ready(page)
        day = page.url.rsplit("/", 1)[1]
        page.wait_for_timeout(300)
        page.keyboard.type("Rang the ferry office.")
        saved(page)
        until("it's in today's note", lambda: words_of(day), lambda t: "ferry office" in t, 10)
        check("ferry office" in words_of(day), "today's note takes what's typed without a click")
        page.goto(f"{site}/notes")
        page.get_by_role("button", name="Today", exact=True).click()
        page.wait_for_url(re.compile(r"/notes/x\d+$"))
        check(page.url.endswith("/" + day), "today's note is one note")

        # moved: by the dialog, and dragged
        side = page.get_by_role("navigation", name="Your notes")
        row = side.locator(".fu-noterow", has_text="Meeting").first
        row.hover()
        row.get_by_role("button", name="More for Meeting").click()
        page.get_by_role("menuitem", name="Move to…").click()
        page.get_by_label("Find the note to put it in").fill("lake")
        page.get_by_role("dialog").get_by_role("button", name=re.compile("^\\W*Lake house")).first.click()
        until("moved", lambda: tree(app, trip), lambda t: "Meeting" in t, 10)
        check(sorted(tree(app, trip)) == ["Meeting", "Packing list"], f"“Move to…” moves a note under another ({tree(app, trip)})")
        beta = api("POST", "/api/my-notes", {"title": "Books to read", "text": "- The lighthouse keeper\n"})[1]["ref"]
        side.get_by_role("link", name="Books to read").wait_for(timeout=10000)
        side.locator(".fu-noterow", has_text="Books to read").first.drag_to(side.locator("section", has=page.get_by_role("button", name="Notes", exact=True)).locator(".fu-noterow", has_text="Lake house weekend").first, target_position={"x": 90, "y": 24})
        until("dragged", lambda: tree(app, trip), lambda t: "Books to read" in t, 10)
        check("Books to read" in tree(app, trip), "dragging one onto another puts it inside")
        page.wait_for_timeout(500)
        shot("4-tree")

        # an older version
        page.goto(f"{site}/notes/{trip}")
        ready(page)
        page.locator(".fusion-notes affine-paragraph").nth(0).click()
        page.keyboard.press("Home")
        page.keyboard.press("Shift+End")
        page.keyboard.type("Something else entirely.")
        saved(page)
        page.wait_for_timeout(1200)
        page.get_by_role("button", name="History").click()
        page.get_by_role("dialog").get_by_role("button", name=re.compile("word")).first.wait_for(timeout=10000)
        page.wait_for_timeout(600)
        shot("5-history")
        old = page.get_by_role("article", name="This version").inner_text()
        check("Leaving Friday" in old, f"the history shows how it was ({old[:80]!r})")
        page.get_by_role("button", name="Put this version back").click()
        page.locator(".fusion-notes").get_by_text("Leaving Friday").wait_for(timeout=20000)
        check(page.locator(".fusion-notes").get_by_text("Something else entirely").count() == 0, "and puts it back in the open page")

        # one whose words are only in its file
        camp = api("POST", "/api/my-notes", {"title": "Camping", "icon": "⛺", "text": IMPORTED.format(plan=f"/notes/{trip}", plan_line=f"[Packing list](/notes/{pack})")})[1]["ref"]
        page.goto(f"{site}/notes/{camp}")
        page.locator(".fusion-notes").get_by_text("Buy gas").wait_for(timeout=60000)
        page.locator(".fu-embednoteline", has_text="Packing list").wait_for(timeout=15000)
        page.wait_for_timeout(800)
        text = page.locator(".fusion-notes").inner_text()
        check("Tent" in text and "Stove" in text and page.locator(".fusion-notes affine-list").count() == 2, "a note that's only a file opens with its table and boxes")
        check(api("GET", f"/api/pages/{camp}")[1]["state"] is None, "opening it changes nothing")
        shot("6-from-a-file")
        last(page)
        page.keyboard.press("End")
        page.keyboard.type("Call the ranger.")
        saved(page)
        kept = lambda: api("GET", f"/api/my-notes/{camp}/markdown")[1]["markdown"]
        until("the words are in", kept, lambda t: "Call the ranger." in t, 20)
        t = kept()
        check(all(x in t for x in ("| Tent", "- [x] Book the campsite", "- [ ] Buy gas", f"/notes/{pack}", "Call the ranger.")), f"what's written in it goes to the file with the rest as it was ({t!r})")

        # a row of a collection that's a page
        c = api("POST", "/api/collections", {"name": "Reading list"})[1]["id"]
        col = api("POST", f"/api/collections/{c}/columns", {"label": "Status", "type": "choice", "options": {"choices": ["To read", "Reading", "Done"]}})[1]
        api("POST", f"/api/collections/{c}/things", {"action": "add", "refs": [beta]})
        api("PUT", f"/api/collections/{c}/values", {"refs": [beta], "values": {col["name"]: "Reading"}})
        page.goto(f"{site}/collections/{c}")
        page.get_by_role("button", name="Board", exact=True).click()
        lane = page.get_by_role("region", name="Reading", exact=True)
        lane.get_by_role("button", name="New note").wait_for(timeout=15000)
        shot("7-board")
        lane.get_by_role("button", name="New note").click()
        page.wait_for_url(re.compile(r"/notes/x\d+$"))
        ready(page)
        row = page.url.rsplit("/", 1)[1]
        page.locator("doc-title rich-text").click()
        page.keyboard.type("Rivers of the north")
        saved(page)
        page.get_by_role("button", name="Details").click()
        pick = page.get_by_role("region", name="Reading list").get_by_role("combobox", name="Status")
        pick.wait_for(timeout=10000)
        check(pick.input_value() == "Reading", f"a note made in a lane has its value ({pick.input_value()})")
        shot("8-details")
        pick.select_option("Done")
        got = until("the value", lambda: api("GET", f"/api/collections/of/{row}")[1]["collections"], lambda v: v and v[0]["values"].get(col["name"]) == "Done", 10)
        check(got and got[0]["values"][col["name"]] == "Done", "and it's changed from the note")

        # found, by name and by its words
        page.goto(f"{site}/notes")
        page.wait_for_timeout(800)
        shot("9-front", full_page=True)
        page.get_by_label("Find a note").fill("rivers")
        page.get_by_role("link", name="Rivers of the north").last.wait_for(timeout=10000)
        check(True, "a note is found by its name")

        # downloaded, the trash
        st, body = app.raw(f"/api/my-notes/{trip}/download?under=1")
        check(st == 200 and body[:2] == b"PK" and b"Packing list.md" in body, "a note is downloaded with the pages inside")
        page.goto(f"{site}/notes/{row}")
        ready(page)
        page.locator(".fu-noteactions").get_by_role("button", name=re.compile("^More for")).click()
        page.get_by_role("menuitem", name="Move to the trash").click()
        page.get_by_role("button", name="Undo").wait_for(timeout=10000)
        check(api("GET", f"/api/my-notes/{row}")[1]["trashed"] is not None, "a note goes to the trash")
        page.get_by_role("button", name="Undo").click()
        until("it's back", lambda: api("GET", f"/api/my-notes/{row}")[1], lambda n: n["trashed"] is None, 10)
        check(api("GET", f"/api/my-notes/{row}")[1]["trashed"] is None, "and comes back with Undo")
        api("DELETE", f"/api/my-notes/{row}")
        page.goto(f"{site}/notes/trash")
        page.get_by_role("button", name="Delete for good").first.click()
        page.get_by_role("alertdialog").get_by_role("button", name="Delete", exact=True).click()
        until("deleted", lambda: api("GET", f"/api/my-notes/{row}")[0], lambda s: s == 404, 10)
        check(api("GET", f"/api/my-notes/{row}")[0] == 404, "deleted for good from the trash")

        # a phone
        page.set_viewport_size({"width": 390, "height": 844})
        page.goto(f"{site}/notes")
        page.wait_for_timeout(1500)
        shot("10-phone-front")
        page.goto(f"{site}/notes/{trip}")
        ready(page)
        page.wait_for_timeout(500)
        shot("11-phone-note")
        wide = page.evaluate("document.documentElement.scrollWidth")
        check(wide <= 390, f"a note fits a phone ({wide})")

        # hundreds of notes: the list draws a few at a time, and the open note is among them
        for i in range(300):
            ref = api("POST", "/api/my-notes", {"title": f"Log {i}", "text": "Rope and sail."})[1]["ref"]
        page.set_viewport_size({"width": 1280, "height": 860})
        page.goto(site + f"/notes/{ref}")
        page.wait_for_selector(".fu-notetree .fu-noterow[data-current]")
        rows = page.locator(".fu-notetree .fu-noterow").count()
        check(rows < 120 and "Log 299" in page.locator(".fu-noterow[data-current]").first.inner_text(), f"300 more notes draw a few rows ({rows}), the open one too")
        page.locator(".fu-treemore").scroll_into_view_if_needed()
        until("scrolling brings more", lambda: page.locator(".fu-notetree .fu-noterow").count(), lambda n: n > rows, 10)

        check(not errors, f"no errors on the pages ({errors[:4]})")
        check(not outside, f"nothing outside was asked ({outside[:4]})")
        b.close()


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    app = base.App(env, home)
    app.start()
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(base.WORK), stdout=open(base.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    try:
        def answers():
            try:
                return base.http("GET", site + "/")[0]
            except OSError:
                return None
        until("the web app answers", answers, lambda s: s == 200, 30)
        browser(app, site, base.WORK)
    finally:
        web.terminate()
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
