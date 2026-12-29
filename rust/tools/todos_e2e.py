"""Everything there is to do (ADR-180) end to end with the real app and invented people: a to-do of the list, a checkbox
typed in a notes page's own editor, a promise in a call and an ask in an email, all on Home and on To-dos; ticked from
Home and seen ticked in the open notes page, suggestions kept or put away, and Undo; at a desktop's and a phone's size,
with screenshots.

    PARITY_FIXTURES=~/scratch/fixtures python3 rust/tools/todos_e2e.py   # KEEP=1 keeps the screenshots

Needs the release binary (with the web app built) and Playwright. No AI model is used or set up.
"""

import datetime
import os
import shutil
import sqlite3
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import catch_up_e2e as calls  # noqa: E402  (made-up conversations)

base = calls.base
base.WORK = Path(os.environ.get("TODOS_E2E_WORK") or base.FIXTURES / "todos-e2e")
check, until = base.check, base.until

CALL = [
    ("Alex", "It was so good to see everyone on Sunday."),
    ("Alex", "I'll send you the photos from the picnic tomorrow."),
    ("Maya", "Lovely. And I'll bring your ladder back next week."),
]
MAIL = "Hi Alex,\n\nGreat to see you all. Could you send me the address of the hall?\n\nJohn\n"


def everything(app):
    return app.api("GET", "/api/todos/all")[1]


def texts(lines):
    return [x["text"] for x in lines]


def add_email(con, address, who, body):
    at = (datetime.datetime.now() - datetime.timedelta(days=1)).timestamp()
    con.execute("INSERT OR IGNORE INTO voices(name, auto) VALUES (?, 0)", (who,))
    rid = con.execute("INSERT INTO resources(uid, kind, path, size, name, title, dated, first_seen, updated) VALUES "
                      "('e2e0hall', 'email', '/invented/hall.eml', 1, 'hall.eml', 'The hall', ?, ?, ?)", (at, at, at)).lastrowid
    con.execute("INSERT INTO resource_text(resource_id, kind, text) VALUES (?, 'body', ?)", (rid, body))
    for role, addr, name in (("from", address, who), ("to", "alex@example.com", "Alex")):
        con.execute("INSERT OR IGNORE INTO mail_addresses(address, name, voice_id, how) VALUES (?, ?, (SELECT id FROM voices WHERE name = ?), 'named')",
                    (addr, name, name))
        con.execute("INSERT INTO mail_people(resource_id, address, role) VALUES (?, ?, ?)", (rid, addr, role))


def readable(page, where):
    """No WCAG 2.2 AA problem in the lists themselves, in light and dark (axe-core, as a11y_check.py)."""
    axe = Path(__file__).resolve().parents[2] / "web/node_modules/axe-core/axe.min.js"
    page.add_script_tag(path=str(axe))
    for theme in ("light", "dark"):
        page.emulate_media(color_scheme=theme)
        page.wait_for_timeout(400)
        bad = page.evaluate("""() => axe.run('main', {runOnly: ['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']})
            .then(r => r.violations.map(v => v.id + ': ' + v.nodes.map(n => n.target).join(', ')))""")
        check(not bad, f"{where} can be read by everyone, {theme} ({bad})")
    page.emulate_media(color_scheme="light")


def the_pages(app, env, work):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(work), stdout=open(work / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium",
                               "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)

    def answers():
        try:
            return base.http("GET", site + "/")[0]
        except OSError:
            return None
    try:
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1440, "height": 1000}, device_scale_factor=2)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")

            # two boxes, typed as anyone types them
            page.goto(f"{site}/notes/m101", wait_until="networkidle")
            page.locator(".fusion-notes affine-paragraph").last.click(timeout=30000)
            page.keyboard.type("[] ")
            page.keyboard.type("Order the chairs")
            page.keyboard.press("Enter")
            page.keyboard.type("Ask about parking")
            until("the boxes in the notes are found", lambda: texts(everything(app)["todos"]), lambda t: "Ask about parking" in t, 15)
            v = everything(app)
            check({"Order the chairs", "Ask about parking", "Renew the library card"} <= set(texts(v["todos"])), f"the list and the notes' boxes together ({texts(v['todos'])})")

            home = b.new_page(viewport={"width": 1440, "height": 1000}, device_scale_factor=2)
            home.context.add_cookies(page.context.cookies())
            home.on("pageerror", lambda e: errors.append(str(e)))
            home.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            part = home.get_by_role("region", name="To do")
            part.get_by_text("Should these be on your list?").wait_for(timeout=30000)
            words = part.inner_text()
            check("Order the chairs" in words and "Notes on Picnic with Maya" in words, "Home shows a notes page's box and where it is")
            check("Send Maya the photos from the picnic" in words, "and suggests a promise from a call")
            check("Send John the address of the hall" in words, f"and what an email asks ({words!r})")
            home.wait_for_timeout(500)
            home.screenshot(path=str(work / "1-home.png"))
            readable(home, "Home")

            # ticked on Home: ticked in the page that's open
            part.get_by_role("button", name="Done: Order the chairs").click()
            home.get_by_text("Done.", exact=True).wait_for(timeout=10000)
            box = "() => [...document.querySelectorAll('.fusion-notes affine-list')].map(l => !!l.model.checked)"
            until("the open page ticks it", lambda: page.evaluate(box), lambda s: s[:1] == [True], 10)
            check(page.evaluate(box) == [True, False], f"the open notes page shows it ticked ({page.evaluate(box)})")
            # typing on in the page keeps both
            page.keyboard.type(" by the gate")
            until("what's typed since is kept", lambda: texts(everything(app)["todos"]), lambda t: "Ask about parking by the gate" in t, 15)
            v = everything(app)
            check("Ask about parking by the gate" in texts(v["todos"]) and "Order the chairs" not in texts(v["todos"]), "typing on keeps the words and the tick")
            page.screenshot(path=str(work / "2-notes.png"))
            home.get_by_role("button", name="Undo").first.click()
            until("Undo opens it again", lambda: texts(everything(app)["todos"]), lambda t: "Order the chairs" in t, 10)
            check("Order the chairs" in texts(everything(app)["todos"]), "Undo opens it again")
            until("and in the page", lambda: page.evaluate(box), lambda s: s[:1] == [False], 10)
            check(page.evaluate(box)[:1] == [False], "and in the open page")
            # ticked in the page: gone from the list
            page.locator(".fusion-notes affine-list .affine-list-block__todo-prefix").first.click()
            until("a box ticked in the page", lambda: texts(everything(app)["todos"]), lambda t: "Order the chairs" not in t, 15)
            check("Order the chairs" not in texts(everything(app)["todos"]), "a box ticked in the page is off the list")

            # To-dos: everything, with suggestions answered
            home.goto(f"{site}/todos", wait_until="networkidle")
            home.get_by_role("heading", name="In your notes").wait_for(timeout=30000)
            home.wait_for_timeout(500)
            home.screenshot(path=str(work / "3-todos.png"))
            readable(home, "To-dos")
            home.get_by_role("button", name="Add to your to-dos: Send Maya the photos from the picnic").click()
            home.get_by_role("heading", name="You said you would").wait_for(timeout=10000)
            check("Send Maya the photos from the picnic" in texts(everything(app)["todos"]), "Add puts a promise on the list")
            home.get_by_role("button", name="Not a to-do: Send John the address of the hall").click()
            until("put away", lambda: texts(everything(app)["suggested"]), lambda t: not t, 10)
            home.wait_for_timeout(500)
            home.get_by_role("button", name="Undo").first.click()
            until("suggested again", lambda: texts(everything(app)["suggested"]), lambda t: len(t) == 1, 10)
            check(texts(everything(app)["suggested"]) == ["Send John the address of the hall"], "Not a to-do puts it away, and Undo brings it back")
            home.get_by_role("button", name="Done: Send Maya the photos from the picnic").click()
            until("done", lambda: texts(everything(app)["todos"]), lambda t: "Send Maya the photos from the picnic" not in t, 10)
            mine = texts(calls.person(app, "Maya")["mine"])
            check("Send Maya the photos from the picnic" not in mine, f"ticked here, ticked in Catch up ({mine})")
            home.get_by_text("Show the ones that are done").click()
            home.get_by_role("button", name="Put back: Order the chairs").wait_for(timeout=10000)

            phone = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=3, is_mobile=True, has_touch=True)
            q = phone.new_page()
            q.on("pageerror", lambda e: errors.append(str(e)))
            q.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            q.get_by_role("region", name="To do").wait_for(timeout=30000)
            q.wait_for_timeout(800)
            q.screenshot(path=str(work / "4-phone-home.png"))
            for at in ("/", "/todos"):
                q.goto(site + at, wait_until="networkidle")
                wide = q.evaluate("document.documentElement.scrollWidth - document.documentElement.clientWidth")
                check(wide <= 0, f"nothing runs off the side of a phone at {at} ({wide})")
            q.screenshot(path=str(work / "5-phone-todos.png"))

            # with another namespace, Home says whose list it shows (the first is Main)
            app.api("POST", "/api/namespaces", {"name": "Work"})
            home.goto(site + "/", wait_until="networkidle")
            home.get_by_role("heading", name="To do in Main").wait_for(timeout=30000)
            check(True, "with two namespaces, Home names the open one")
            check(not errors, f"no page errors ({errors})")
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
    with open(home / "config.yml", "a", encoding="utf-8") as f:
        f.write("\ngraph_owner_names: [Alex]\n")
    con = sqlite3.connect(home / "pytts.db")
    with con:
        # only the invented people here: the fixture's own are for other tests
        for t in ("media", "speakers", "segments", "kg_evidence", "kg_relations", "kg_aliases", "kg_entities", "voices"):
            con.execute(f"DELETE FROM {t}")
        calls.add_talk(con, base.WORK / "media", 101, 1, "Picnic with Maya", CALL)
    con.close()
    app = base.App(env, home)
    app.start()
    try:
        app.api("POST", "/api/catch-up/read", {"wait": True})
        soon = (datetime.date.today() + datetime.timedelta(days=3)).isoformat()
        st, _ = app.api("POST", "/api/todos", {"text": "Renew the library card", "due": soon})
        check(st == 200, f"a to-do is added ({st})")
        app.api("GET", "/api/mail/people")
        con = sqlite3.connect(home / "pytts.db", timeout=20)
        with con:
            add_email(con, "john@example.com", "John", MAIL)
        con.close()
        the_pages(app, env, base.WORK)
        # (switching stops the app for its window to start it again: here that's done by hand)
        app.api("POST", "/api/namespaces/work/use")
        app.stop()
        app.home = home / "spaces/work"
        app.start()
        v = everything(app)
        check(v["todos"] == [] and v["suggested"] == [], f"another namespace's list is its own ({texts(v['todos'])})")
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
