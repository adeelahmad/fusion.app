"""The marks on the bar's buttons (docs/user/getting-around.md) end to end: the real app, the web app, invented things.

- unread email, a to-do that's late and a new thing in a collection are counted, in red, on their own buttons;
- done, the number goes without a reload;
- an app connected over MCP that uses a tool shows as an agent at work in that part, on an open page, and then stops;
- what waits for an agent is a second number, in another colour (with an answer made up for the page: agents bring theirs);
- each is said in words, so nothing rests on the colour; a part taken off the bar has its marks under All;
- they can be switched off; a phone's tabs have them; WCAG 2.2 AA in light and dark.

    TMPDIR=$HOME/scratch/tmp ~/scratch/venv/bin/python -I rust/tools/marks_e2e.py   # KEEP=1 keeps the screenshots

Needs the release binary (with the web app built), Python Playwright and Chromium. No AI model is used."""
import datetime
import os
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
from fake_mail import FakeMail  # noqa: E402  (an email account in memory)

base.WORK = Path(os.environ.get("MARKS_E2E_WORK") or base.FIXTURES / "marks-e2e")
check, until = base.check, base.until
MCP = base.free_port()


def letter(n):
    return (f"From: Foo <foo@example.com>\r\nTo: john@example.com\r\nSubject: Choir on Thursday {n}\r\n"
            f"Message-ID: <m{n}@example.com>\r\nDate: {datetime.datetime.now(datetime.timezone.utc):%a, %d %b %Y %H:%M:%S +0000}\r\n"
            "Content-Type: text/plain; charset=utf-8\r\n\r\nHello John, can you bring the music?\r\n").encode()


def tool(app, name, args):
    """An outside app's call of a tool, as Claude or ChatGPT makes it."""
    token = app.api("GET", "/api/mcp/token")[1]["token"]
    return base.http("POST", f"http://127.0.0.1:{MCP}/mcp", {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": {"name": name, "arguments": args}},
                     {"Authorization": f"Bearer {token}", "Content-Type": "application/json", "Accept": "application/json, text/event-stream"})


def readable(page, where):
    page.add_script_tag(path=str(base.ROOT / "web/node_modules/axe-core/axe.min.js"))
    for theme in ("light", "dark"):
        page.emulate_media(color_scheme=theme)
        page.wait_for_timeout(400)
        bad = page.evaluate("""() => axe.run('nav[aria-label="Main"]', {runOnly: ['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']})
            .then(r => r.violations.map(v => v.id + ': ' + v.nodes.map(n => n.target).join(', ')))""")
        check(not bad, f"{where} can be read by everyone, {theme} ({bad})")
    page.emulate_media(color_scheme="light")


def browser(app, env, work):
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
    try:
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1360, "height": 960}, device_scale_factor=2)
            page.set_default_timeout(15000)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            bar = page.get_by_role("navigation", name="Main")
            button = lambda label: bar.locator("a", has=page.get_by_text(label, exact=True))
            red = lambda label: button(label).locator(".fu-railcount:not([data-for])")
            shot = lambda n: (page.wait_for_timeout(350), page.screenshot(path=str(work / f"{n}.png")))

            red("Mail").wait_for()
            check(red("Mail").get_attribute("data-n") == "2", "Mail has 2, in red")
            check("Waiting for you: 2 unread emails" in button("Mail").inner_text() or "2 unread emails" in button("Mail").text_content(), "and says it in words")
            check(red("To-dos").get_attribute("data-n") == "2", "To-dos has the late one and today's, not next week's")
            check("1 overdue, 1 due today" in button("To-dos").text_content(), f"in words ({button('To-dos').text_content()})")
            check(red("Calendar").count() == 0 and red("Teach").count() == 0, "a part with nothing waiting has no mark")
            shot("1-red")

            late = next(t for t in app.api("GET", "/api/todos")[1]["todos"] if t["text"].startswith("Late"))
            app.api("PATCH", f"/api/todos/{late['id']}", {"done": True})
            until("ticked off, the number goes down without a reload", lambda: red("To-dos").get_attribute("data-n"), lambda n: n == "1", 25)

            # an agent at work
            docs = button("Docs").locator(".fu-railwork")
            check(docs.count() == 0, "no agent is at work")
            st, said = tool(app, "list_files", {})[:2]
            check(st == 200, f"an outside app uses a tool ({st} {str(said)[:120]})")
            docs.wait_for(timeout=4000)
            check("At work here: A connected app" in button("Docs").text_content(), "its part shows an agent at work, at once, in words too")
            shot("2-at-work")
            docs.wait_for(state="detached", timeout=20000)
            check(True, "and stops showing it when it's done")

            # all three kinds, from an answer made up here
            made = {"parts": {"email": {"you": [{"n": 2, "what": "2 unread emails", "href": "/inbox"}],
                                        "agent": [{"n": 5, "what": "5 new things for your agents", "href": "/agents"}], "working": ["Morning post"]},
                              "docs": {"you": [], "agent": [{"n": 120, "what": "120 new things for your agents", "href": "/agents"}], "working": []},
                              "teach": {"you": [{"n": 4, "what": "4 examples to check", "href": "/datasets"}], "agent": [], "working": []}}}
            page.route("**/api/marks", lambda r: r.fulfill(json=made))
            page.goto(f"{site}/people", wait_until="networkidle")
            violet = lambda label: button(label).locator('.fu-railcount[data-for="agent"]')
            violet("Mail").wait_for()
            check((violet("Mail").get_attribute("data-n"), violet("Docs").get_attribute("data-n")) == ("5", "99+"), "what waits for an agent is a second number")
            colours = page.evaluate("""() => { let q = s => getComputedStyle(document.querySelector(s)).backgroundColor;
                return [q('.fu-railcount:not([data-for])'), q('.fu-railcount[data-for]'), q('.fu-railwork')]; }""")
            check(len(set(colours)) == 3, f"three colours ({colours})")
            readable(page, "The bar with every mark")
            shot("3-all-three")
            page.emulate_media(color_scheme="dark")
            shot("4-dark")
            page.emulate_media(color_scheme="light")

            # taken off, its marks are under All; and all of them can be switched off
            bar.click(button="right", position={"x": 30, "y": 30})
            page.get_by_role("button", name="Take Teach off the bar").click()
            page.locator(".fu-marklegend").scroll_into_view_if_needed()
            shot("5-change-the-bar")
            page.get_by_role("button", name="Done", exact=True).click()
            check("Waiting for you: 4 examples to check" in button("All features").or_(bar.locator('a[href="/more"]')).first.text_content(), "a part taken off has its marks under All")
            bar.click(button="right", position={"x": 30, "y": 30})
            page.get_by_text("Show what’s waiting and where agents are at work").click()
            page.get_by_role("button", name="Done", exact=True).click()
            check(bar.locator(".fu-railcount, .fu-railwork").count() == 0, "switched off, no button has a mark")
            page.reload(wait_until="networkidle")
            check(bar.locator(".fu-railcount, .fu-railwork").count() == 0, "and it stays so")

            # a phone
            c = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=2, is_mobile=True, has_touch=True)
            q = c.new_page()
            q.on("pageerror", lambda e: errors.append(str(e)))
            q.route("**/api/marks", lambda r: r.fulfill(json=made))
            q.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            tabs = q.get_by_role("navigation", name="Main")
            tabs.locator('a[href="/more"] .fu-railcount').wait_for()
            check(tabs.locator('a[href="/inbox"] .fu-railwork').count() == 1 and tabs.locator('a[href="/more"] .fu-railcount').get_attribute("data-n") == "4",
                  "a phone's tabs have them, the rest under More")
            q.wait_for_timeout(400)
            q.screenshot(path=str(work / "6-phone.png"))
            readable(q, "A phone's tabs")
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
    app = base.App(env, home)
    app.start()
    try:
        today = datetime.date.today()
        for text, due in (("Late: return the books", today - datetime.timedelta(days=2)), ("Water the plants", today), ("Book the hall", today + datetime.timedelta(days=9))):
            st, r = app.api("POST", "/api/todos", {"text": text, "due": due.isoformat()})
            check(st < 300, f"a to-do due {due} ({st} {r if st >= 300 else ''})")
        st, r = app.api("PUT", "/api/mcp/settings", {"settings": {"enabled": True, "port": MCP, "tunnel": "off"}})
        check(st == 200, f"the MCP server is on ({st} {str(r)[:120] if st != 200 else ''})")
        with FakeMail("john@example.com", "not-a-real-password") as post:
            for n in (1, 2):
                post.put("INBOX", letter(n), seen=False)
            st, r = app.api("POST", "/api/mail/accounts", {
                "user": "john@example.com", "title": "Personal", "host": "127.0.0.1", "port": post.imap, "tls": "none",
                "secret": "not-a-real-password", "smtp": f"127.0.0.1:{post.smtp}", "whole": True, "from_name": "John Doe"})
            check(st == 200, f"an email account ({st} {r if st != 200 else ''})")
            until("both letters are in", lambda: app.api("GET", "/api/mail/boxes")[1]["unread"]["primary"], lambda n: n == 2, 60)
            until("and counted", lambda: app.api("GET", "/api/marks")[1]["parts"].get("email", {}).get("you"), bool, 30)
            browser(app, env, base.WORK)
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
