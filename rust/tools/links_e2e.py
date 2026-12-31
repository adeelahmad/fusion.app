"""One @ for everything (ADR-197, docs/user/links.md) end to end: the real app, the web app and invented people.

- @ in a to-do links a person, whose page lists the to-do under Links; the to-do has a page of its own;
- on that page a recording is linked by typing its name, and unlinked, and Undo puts it back; the recording lists it too;
- @ finds a to-do, a birthday, a folder and an email, and makes a to-do that isn't there yet;
- @ in an email: the link is kept here, and only the name is sent;
- @ in a home's note and a collection's description; @ in the search box and in Cmd+K goes to the thing;
- people merged: what linked to one leads to the other; Unmerge puts the words back;
- the keys alone do it all, nothing runs off the side of a phone, and there are no page errors or WCAG 2.2 AA problems.

    TMPDIR=$HOME/scratch/tmp ~/scratch/venv/bin/python -I rust/tools/links_e2e.py   # KEEP=1 keeps the screenshots

Needs the release binary (with the web app built), Python Playwright and Chromium. No AI model is used."""
import email
import email.policy
import os
import re
import shutil
import sqlite3
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
from fake_mail import FakeMail  # noqa: E402  (an email account in memory)

base.WORK = Path(os.environ.get("LINKS_E2E_WORK") or base.FIXTURES / "links-e2e")
check, until = base.check, base.until
PEOPLE = ("Anna Lee", "Ben Carter", "Ann Lee")


def invented(home):
    """Only people, recordings and things made up here. Returns the people's ids."""
    con = sqlite3.connect(home / "pytts.db")
    with con:
        for t in ("speakers", "segments", "kg_evidence", "kg_relations", "kg_aliases", "kg_entities", "voices"):
            con.execute(f"DELETE FROM {t}")
        for name in PEOPLE:
            con.execute("INSERT INTO voices(name, auto) VALUES (?, 0)", (name,))
        ids = dict(con.execute("SELECT name, id FROM voices"))
        con.execute("DELETE FROM media WHERE id > 2")
        con.execute("UPDATE media SET title = 'Garden planning call' WHERE id = 1")
        con.execute("UPDATE media SET title = 'Choir practice' WHERE id = 2")
        # (what the birthdays feature keeps, as it's said it will)
        con.execute("CREATE TABLE IF NOT EXISTS person_dates(id INTEGER PRIMARY KEY, voice_id INTEGER, kind TEXT, name TEXT, "
                    "year INTEGER, month INTEGER, day INTEGER, note TEXT, remind INTEGER NOT NULL DEFAULT 7, told TEXT, "
                    "by TEXT NOT NULL, created REAL NOT NULL, updated REAL NOT NULL, UNIQUE (voice_id, kind, name))")
        con.execute("INSERT INTO person_dates(voice_id, kind, name, month, day, by, created, updated) "
                    "VALUES (?, 'birthday', '', 3, 14, 'you', 1, 1)", (ids["Anna Lee"],))
    con.close()
    (home / "added/Garden designs").mkdir(parents=True)
    return ids


def readable(page, where, but=()):
    axe = base.ROOT / "web/node_modules/axe-core/axe.min.js"
    page.add_script_tag(path=str(axe))
    for theme in ("light", "dark"):
        page.emulate_media(color_scheme=theme)
        page.wait_for_timeout(400)
        bad = page.evaluate("""() => axe.run('main', {runOnly: ['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']})
            .then(r => r.violations.map(v => v.id + ': ' + v.nodes.map(n => n.target).join(', ')))""")
        bad = [v for v in bad if v.split(":")[0] not in but]
        check(not bad, f"{where} can be read by everyone, {theme} ({bad})")
    page.emulate_media(color_scheme="light")


def linked(app, ref):
    return [(x["ref"], x["mine"]) for x in app.api("GET", f"/api/links?of={ref}")[1]["links"]]


def browser(app, env, work, ids, post):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(work), stdout=open(work / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = next((c for c in ("/opt/pw-browsers/chromium", "/usr/bin/google-chrome",
                               "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)

    def answers():
        try:
            return base.http("GET", site + "/")[0]
        except OSError:
            return None
    anna, ben, ann = (f"v{ids[n]}" for n in PEOPLE)
    try:
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1360, "height": 900}, device_scale_factor=2)
            page.set_default_timeout(15000)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            keys, menu = page.keyboard, page.get_by_role("listbox", name="Things to link")
            shot = lambda n: (page.wait_for_timeout(350), page.screenshot(path=str(work / f"{n}.png")))

            # a to-do
            page.goto(f"{site}/todos", wait_until="networkidle")
            box = page.get_by_label("New to-do")
            box.click()
            keys.type("Order seeds with @ann", delay=50)
            menu.get_by_role("option", name=re.compile("^Anna Lee")).first.wait_for()
            shot("1-at-in-a-to-do")
            menu.get_by_role("option", name=re.compile("^Anna Lee")).first.click()
            check(box.input_value().strip() == "Order seeds with @Anna Lee", f"the box shows the name ({box.input_value()!r})")
            page.get_by_role("button", name="Add", exact=True).click()
            todos = until("it's kept", lambda: app.api("GET", "/api/todos")[1]["todos"], len, 10)
            todo = f"todo:{todos[0]['id']}"
            check(todos[0]["text"] == "Order seeds with @Anna Lee" and f"(/graph/node/{anna})" in todos[0].get("written", ""), f"plain words, and the link beside them ({todos[0]})")
            check(linked(app, anna) == [(todo, False)], f"Anna is linked with the to-do ({linked(app, anna)})")
            page.locator(".fu-todolinks a", has_text="Anna Lee").first.click()
            links = page.get_by_role("region", name="Links").first
            links.get_by_role("link", name="Order seeds with @Anna Lee").wait_for()
            check(True, "a click opens Anna's page, which lists the to-do")
            links.scroll_into_view_if_needed()
            shot("2-a-person")
            readable(page, "A person's page")

            # its page, and a link by hand
            links.get_by_role("link", name="Order seeds with @Anna Lee").click()
            page.wait_for_url(re.compile(r"/todos/\d+"))
            to = page.get_by_label("Link to")
            to.click()
            keys.type("garden", delay=50)
            menu.get_by_role("option", name=re.compile("Garden planning call")).first.wait_for()
            check(menu.get_by_role("option", name=re.compile("Garden designs")).count() == 1, "a folder is found by its name")
            shot("3-link-by-hand")
            menu.get_by_role("option", name=re.compile("Garden planning call")).first.click()
            links = page.get_by_role("region", name="Links").first
            links.get_by_role("link", name="Garden planning call").wait_for()
            check(("m1", True) in linked(app, todo) and (todo, True) in linked(app, "m1"), "linked by hand, and both say so")
            shot("4-a-to-do")
            readable(page, "A to-do's page")
            links.get_by_role("button", name="Unlink Garden planning call").click()
            until("unlinked", lambda: linked(app, "m1"), lambda v: not v, 10)
            page.get_by_role("button", name="Undo").first.click()
            check(bool(until("Undo", lambda: linked(app, "m1"), len, 10)), "Unlink takes it off, and Undo puts it back")

            # the keys alone; a birthday; an email; one that isn't there yet
            to.click()
            keys.type("@anna's birth", delay=50)
            menu.get_by_role("option", name=re.compile("birthday")).first.wait_for()
            keys.press("Enter")
            until("a birthday", lambda: linked(app, todo), lambda v: ("date:1", True) in v, 10)
            check(("date:1", True) in linked(app, todo), f"a birthday, with the keys alone ({linked(app, todo)})")
            # a folder nothing pointed to before
            to.click()
            keys.type("garden des", delay=50)
            menu.get_by_role("option", name=re.compile("^Garden designs")).first.click()
            until("a folder", lambda: linked(app, todo), lambda v: any(r.startswith("folder:") for r, _ in v), 10)
            folder = next((r for r, _ in linked(app, todo) if r.startswith("folder:")), "")
            check((todo, True) in linked(app, folder), f"a folder, both ways ({folder})")
            to.click()
            keys.type("Buy twine for the beans", delay=20)
            menu.get_by_role("option", name=re.compile("New to-do")).first.click()
            new = until("a new to-do", lambda: app.api("GET", "/api/todos")[1]["todos"], lambda t: len(t) == 2, 10)
            until("linked", lambda: linked(app, todo), lambda v: len(v) == 5, 10)
            check(len(new) == 2 and len(linked(app, todo)) == 5, f"what isn't there is made, and linked ({linked(app, todo)})")
            to.click()
            keys.type("Bean trellis plan", delay=20)
            menu.get_by_role("option", name=re.compile("New note")).first.click()
            until("a new note", lambda: linked(app, todo), lambda v: len(v) == 6, 10)
            note = next((n for n in app.api("GET", "/api/my-notes")[1]["notes"] if n["title"] == "Bean trellis plan"), {})
            check((todo, True) in linked(app, note.get("ref", "x0")), f"a new note, linked both ways ({note.get('ref')})")

            # in a note too
            page.goto(site + (note.get("href") or f"/notes/{note.get('ref')}"), wait_until="networkidle")
            page.locator(".fu-notetwo [contenteditable=true]").last.click()
            keys.type("First @Sow the beans", delay=50)
            page.get_by_text("New to-do “Sow the beans”").click()
            sown = until("a to-do made in a note", lambda: [t for t in app.api("GET", "/api/todos")[1]["todos"] if t["text"] == "Sow the beans"], len, 10)
            until("the note's link", lambda: linked(app, note["ref"]), lambda v: (f"todo:{sown[0]['id']}", False) in v, 15)
            check(True, "@ in a note makes a to-do that isn't there yet, and links it")
            app.api("DELETE", f"/api/todos/{sown[0]['id']}")

            # an email: what's written here has the link, what's sent has the name
            page.goto(site + "/inbox?compose=1&to=foo@example.org&subject=Beans", wait_until="networkidle")
            message = page.get_by_role("textbox", name="Message", exact=True)
            message.click()
            keys.press("Control+Home")
            keys.type("Ask @anna", delay=50)
            menu.get_by_role("option", name=re.compile("^Anna Lee")).first.wait_for()
            check(message.get_attribute("aria-activedescendant"), "the email's box says which line is picked")
            shot("9-email")
            # (the list scrolls with the arrow keys while the box keeps the focus, which axe only knows of a combobox)
            readable(page, "Writing an email", but=("scrollable-region-focusable",))
            keys.press("Escape")
            check(menu.count() == 0 and message.is_visible(), "Esc shuts the list, not the email")
            for _ in "@anna":
                keys.press("Backspace")
            keys.type("@anna", delay=50)
            menu.get_by_role("option", name=re.compile("^Anna Lee")).first.wait_for()
            keys.press("Enter")
            keys.type("about the beans.", delay=20)
            check("Ask @Anna Lee\u00a0about the beans." in message.inner_text(), f"@ in an email ({message.inner_text()!r})")
            keys.press("Control+Enter")
            until("it to go", lambda: post.sent, len, 45)
            raw = post.sent[0]["raw"] if post.sent else b""
            words = email.message_from_bytes(raw, policy=email.policy.default)
            parts = [x.get_content() for x in words.walk() if x.get_content_maintype() == "text"]
            check(parts and all("Anna Lee" in x and "/graph/" not in x for x in parts), f"only the name is sent ({parts})")
            seen = until("the email under Links", lambda: [x for x in app.api("GET", f"/api/links?of={anna}")[1]["links"]
                                                              if x["what"] == "email" and x["name"] == "Beans"], len, 45)
            check(bool(seen), f"her page has the email ({linked(app, anna)})")

            # a home, and a collection
            for where, at, label, ref in (("project", f"/homes/{app.made[0]}", "Note", f"h{app.made[0]}"),
                                          ("collection", f"/collections/{app.made[1]}", "What it's for", f"c{app.made[1]}")):
                page.goto(site + at, wait_until="networkidle")
                if where == "collection":
                    page.set_viewport_size({"width": 1800, "height": 900})  # (all its tabs, not a menu of them)
                    page.get_by_role("tab", name="Rules and details").click()
                page.get_by_label(label, exact=True).first.click()
                keys.type("With @ben", delay=50)
                menu.get_by_role("option", name=re.compile("^Ben Carter")).first.wait_for()
                shot(f"5-{where}")
                keys.press("Enter")
                if where == "collection":
                    page.get_by_role("button", name="Save", exact=True).first.click()
                else:
                    keys.press("Tab")
                app_words = lambda: app.api("GET", f"/api{at}")[1]
                got = until(where, lambda: linked(app, ben), lambda v: (ref, False) in v, 10)
                check((ref, False) in got, f"@ in what a {where} is for links it ({got})")
                said = app_words()
                said = said.get("home", said).get("description" if where == "collection" else "note") or ""
                check(said.startswith("With [@Ben Carter]"), f"and all that was typed is kept ({said!r})")

            page.set_viewport_size({"width": 1360, "height": 900})
            # the search box, and Cmd+K
            page.goto(f"{site}/todos", wait_until="networkidle")
            search = page.get_by_role("combobox", name="Search your files")
            search.click()
            keys.type("@ben", delay=50)
            page.get_by_role("listbox", name="Suggestions").get_by_role("option", name=re.compile("Ben Carter")).first.wait_for()
            shot("6-search")
            keys.press("Enter")
            page.get_by_role("heading", name="Ben Carter").first.wait_for()
            check(True, "@ben in the search box opens Ben's page")
            keys.press("Control+k")
            page.get_by_role("dialog").get_by_role("combobox").first.wait_for()
            keys.type("@twine", delay=50)
            shot("7-cmd-k")
            page.get_by_role("dialog").get_by_role("option", name=re.compile("Buy twine")).first.wait_for()
            keys.press("Enter")
            page.wait_for_url(re.compile(r"/todos/\d+"))
            check(True, "and @ in Cmd+K opens a to-do")

            # two people who are one
            st, m = app.api("POST", "/api/people/merge", {"into": "Ann Lee", "names": ["Anna Lee"]})
            got = linked(app, ann)
            words = app.api("GET", f"/api/todos/{todo[5:]}")[1].get("written", "")
            check(st == 200 and todo in [r for r, _ in got] and f"/{ann})" in words, f"merged: what linked to Anna Lee is Ann Lee's ({st} {got} {words!r})")
            st, v = app.api("POST", f"/api/merges/{m['merges'][0]['id']}/undo", {})
            words = app.api("GET", f"/api/todos/{todo[5:]}")[1].get("written", "")
            names = [x["name"] for x in app.api("GET", f"/api/links?of={todo}")[1]["links"]]
            check(st == 200 and "Anna Lee" in names and not linked(app, ann), f"and Unmerge gives it back to Anna Lee ({st} {v if st != 200 else ''} {names} {words!r})")

            phone = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=3, is_mobile=True, has_touch=True)
            q = phone.new_page()
            q.on("pageerror", lambda e: errors.append(str(e)))
            q.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            q.goto(f"{site}/todos/{todo[5:]}", wait_until="networkidle")
            q.get_by_label("Link to").tap()
            q.keyboard.type("ben", delay=50)
            q.get_by_role("listbox", name="Things to link").wait_for()
            q.wait_for_timeout(400)
            q.screenshot(path=str(work / "8-phone.png"))
            wide = q.evaluate("document.documentElement.scrollWidth - document.documentElement.clientWidth")
            check(wide <= 0, f"nothing runs off the side of a phone ({wide})")
            check(not errors, f"no page errors ({errors[:4]})")
            b.close()
    finally:
        web.terminate()
        web.wait(timeout=30)


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    ids = invented(home)
    app = base.App(env, home)
    app.start()
    try:
        st, h = app.api("POST", "/api/homes", {"name": "Garden", "kind": "project"})
        st2, c = app.api("POST", "/api/collections", {"name": "Allotment"})
        check(st < 300 and st2 < 300, f"a project and a collection ({h}, {c})")
        app.made = (h["id"], c["id"])
        with FakeMail("john@example.com", "not-a-real-password") as post:
            st, r = app.api("POST", "/api/mail/accounts", {
                "user": "john@example.com", "title": "Personal", "host": "127.0.0.1", "port": post.imap, "tls": "none",
                "secret": "not-a-real-password", "smtp": f"127.0.0.1:{post.smtp}", "whole": True, "from_name": "John Doe"})
            check(st == 200, f"an email account ({st} {r if st != 200 else ''})")
            browser(app, env, base.WORK, ids, post)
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
