"""The calendar page (ADR-202), end to end: the real app, a real Radicale as the owner's iCloud, and a browser.

- signing in to an account in the page; its calendars and events come in, an event made on the "phone" (straight on the
  server) shows without a reload, and what's made, moved, changed and deleted here is on the server;
- a line typed ("Lunch with Grace tomorrow 1pm at Hill Street"), an event drawn on the hours, dragged to another time,
  one time of a weekly one moved by itself, Undo, an answer to an invitation;
- the server away: a change waits, says so, and goes when it's back;
- @ links an event from a to-do, search and the search box find it, birthdays and to-dos are beside the events, a
  reminder is told; every view reads with a keyboard, a phone and axe, light and dark.

    PATH=<venv with radicale>/bin:$PATH TMPDIR=$HOME/scratch/tmp python3 rust/tools/calendar_e2e.py

FUSION_BIN is another binary, FUSION_WEB_DIST another build of the page. SHOTS=<folder> keeps pictures. Its work is
PARITY_FIXTURES/calendar-e2e; KEEP=1 keeps it."""
import datetime
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import briefing_e2e as b  # noqa: E402
import dav_servers as dav  # noqa: E402
import flows_e2e as base  # noqa: E402

d = b.d
dav.USER = "ada@example.com"   # (who the invitation is to)
d.WORK = d.FIXTURES / "calendar-e2e"
check = d.check


def until(what, get, ok, seconds):
    """As theirs, and what doesn't come is a failure."""
    v = d.until(what, get, ok, seconds)
    check(ok(v), what)
    return v


SHOTS = os.environ.get("SHOTS")
NOW = datetime.datetime.now()
TODAY = NOW.date()
MONDAY = TODAY - datetime.timedelta(days=TODAY.weekday())


def day(n):
    return TODAY + datetime.timedelta(days=n)


def ics(uid, title, start, minutes=60, more=()):
    s = start.strftime("%Y%m%dT%H%M%SZ")
    e = (start + datetime.timedelta(minutes=minutes)).strftime("%Y%m%dT%H%M%SZ")
    return "\r\n".join(["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//Phone//EN", "BEGIN:VEVENT", f"UID:{uid}", "DTSTAMP:20270101T000000Z", f"DTSTART:{s}", f"DTEND:{e}", f"SUMMARY:{title}", *more, "END:VEVENT", "END:VCALENDAR", ""])


def utc(date, hour, minute=0):
    return datetime.datetime.combine(date, datetime.time(hour, minute)).astimezone(datetime.timezone.utc)


def on_server(url, home="home"):
    """What's in the calendar on the server, as text."""
    st, _, text = dav.ask("REPORT", f"{url}/{dav.USER}/{home}/", '<?xml version="1.0"?><C:calendar-query xmlns="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav"><prop><C:calendar-data/></prop><C:filter><C:comp-filter name="VCALENDAR"/></C:filter></C:calendar-query>', Depth="1", Content_Type="application/xml")
    return text if st == 207 else f"{st}"


def events(app, first=-7, last=40):
    return app.api("GET", f"/api/calendar?from={day(first)}&to={day(last)}")[1]["events"]


def readable(page, where):
    axe = Path(__file__).resolve().parents[2] / "web/node_modules/axe-core/axe.min.js"
    page.add_script_tag(path=str(axe))
    for theme in ("light", "dark"):
        page.emulate_media(color_scheme=theme)
        page.wait_for_timeout(250)
        bad = page.evaluate("""() => axe.run('main, .fu-calcard, [role=dialog]', {runOnly: ['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']})
            .then(r => r.violations.map(v => v.id + ': ' + v.nodes.slice(0, 5).map(n => n.target).join(', ')))""")
        check(not bad, f"{where} can be read by everyone, {theme} ({bad})")
    page.emulate_media(color_scheme="light")


def drag(page, box, to, grab=None):
    x, y = grab or (box["x"] + box["width"] / 2, box["y"] + 12)
    page.mouse.move(x, y)
    page.mouse.down()
    page.mouse.move((x + to[0]) / 2, (y + to[1]) / 2, steps=4)
    page.mouse.move(to[0], to[1], steps=4)
    page.mouse.up()


def main():
    shutil.rmtree(d.WORK, ignore_errors=True)
    d.WORK.mkdir(parents=True)
    home, env = d.make_home()
    if os.environ.get("FUSION_WEB_DIST"):
        env["FUSION_WEB_DIST"] = os.environ["FUSION_WEB_DIST"]
    with sqlite3.connect(home / "pytts.db") as con:
        con.execute("INSERT OR IGNORE INTO voices(name, auto) VALUES ('Grace Park', 0)")
    con.close()
    where = d.WORK / "radicale"
    port = dav.port()
    away = threading.Event()   # set: the server stops
    state = {"up": False}

    def serve():
        while not state.get("end"):
            if away.is_set():
                time.sleep(.1)
                continue
            with dav.radicale(where, port):
                state["up"] = True
                while not away.is_set() and not state.get("end"):
                    time.sleep(.1)
            state["up"] = False
    server = threading.Thread(target=serve, daemon=True)
    server.start()
    url = f"http://127.0.0.1:{port}"
    until("the calendar server is up", lambda: state["up"], bool, 20)
    dav.make(url, "work", "Work", "#ff9500ff")
    dav.ask("PUT", f"{url}/{dav.USER}/home/choir.ics", ics("choir", "Choir", utc(MONDAY, 18), 90, ["RRULE:FREQ=WEEKLY"]), Content_Type="text/calendar")
    dav.ask("PUT", f"{url}/{dav.USER}/work/ask.ics", ics("ask", "Budget review", utc(day(1), 15), 60, ["ORGANIZER:mailto:grace@example.com", "ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.com", "ATTENDEE;CN=Grace Park;PARTSTAT=ACCEPTED:mailto:grace@example.com"]), Content_Type="text/calendar")
    app = d.App(env, home)
    app.start()
    try:
        for path, body in (("/api/todos", {"text": "Return the ladder", "due": TODAY.isoformat()}), ("/api/dates", {"person": "Grace Park", "date": day(2).strftime("--%m-%d")})):
            st, v = app.api("POST", path, body)
            check(st == 200, f"{path} ({st} {str(v)[:200]})")
        pages(app, env, url, away, state)
        log = (d.WORK / "app.log").read_text(errors="replace")
        check(dav.PASSWORD not in log, "the password isn't in the log")
        check(dav.PASSWORD not in str(app.api("GET", "/api/dav")[1]), "nor in an answer")
    finally:
        app.stop()
        state["end"] = True
        server.join(10)
    print(f"\n{len(d.PASSED)} passed, {len(d.FAILS)} failed")
    if d.FAILS:
        print(f"see {d.WORK / 'app.log'}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(d.WORK, ignore_errors=True)


def pages(app, env, url, away, state):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(d.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(d.WORK), stdout=open(d.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = os.environ.get("CHROME") or next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium",
             "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)

    def answers():
        try:
            return base.http("GET", site + "/")[0]
        except OSError:
            return None

    def shot(page, name):
        if SHOTS:
            Path(SHOTS).mkdir(parents=True, exist_ok=True)
            page.screenshot(path=str(Path(SHOTS) / f"{name}.png"))
    try:
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            br = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = br.new_page(viewport={"width": 1440, "height": 960}, device_scale_factor=2 if SHOTS else 1)
            page.set_default_timeout(12000)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")

            def go(at):
                page.goto(site + at, wait_until="domcontentloaded")
                page.locator(".fu-calmain :is(.fu-calgrid, .fu-calmonth, .fu-calschedule, .fu-calyear)").first.wait_for()

            def ev(title, n=0):
                return page.locator(".fu-calmain [data-event]").filter(has_text=title).nth(n)
            card = page.locator(".fu-calcard")

            # ---- signing in, in the page
            go("/calendar?view=week")
            page.get_by_role("button", name="Add your calendar").click()
            page.get_by_role("button", name="Another server").click()
            page.get_by_label("Email address or user name").fill(dav.USER)
            page.get_by_label("Password").fill("wrong")
            page.get_by_label("Its address").fill(url)
            page.get_by_role("button", name="Sign in", exact=True).last.click()
            page.locator(".fu-davbad").wait_for()
            check("password" in page.locator(".fu-davbad").inner_text().lower(), f"a wrong password is said ({page.locator('.fu-davbad').inner_text()!r})")
            shot(page, "1-sign-in")
            readable(page, "Signing in")
            page.get_by_label("Password").fill(dav.PASSWORD)
            page.get_by_role("button", name="Sign in", exact=True).last.click()
            ev("Choir").wait_for()
            check(True, "the account's events are on the page")
            check(page.get_by_role("checkbox", name="Work").count() == 1, "with its calendars down the side")

            # ---- a new event in a line, in the account's calendar
            page.keyboard.press("c")
            card.get_by_label("Calendar").select_option(label="Home")
            card.get_by_label("What it is").fill("Lunch with Grace tomorrow 1pm at Hill Street")
            card.get_by_text("13:00 – 14:00").wait_for()
            shot(page, "2-one-line")
            readable(page, "The quick form")
            page.keyboard.press("Enter")
            text = until("it's on the server", lambda: on_server(url), lambda t: "Lunch with Grace" in t, 20)
            check("LOCATION:Hill Street" in text, "with its place")
            e = next(x for x in events(app) if x["title"] == "Lunch with Grace")
            check(e["start"] == f"{day(1)}T13:00" and e["remind"] == [10], f"at its time, with a reminder ({e['start']} {e['remind']})")

            # ---- from the phone, without a reload
            dav.ask("PUT", f"{url}/{dav.USER}/home/phone.ics", ics("phone", "Piano lesson", utc(TODAY, 9), 45), Content_Type="text/calendar")
            app.api("POST", "/api/calendar/calendars/check", {})
            page.evaluate("document.dispatchEvent(new Event('visibilitychange'))")
            go(f"/calendar?view=day&day={TODAY}")
            ev("Piano lesson").wait_for()
            check(True, "an event from the phone is here")
            check(page.get_by_text("Return the ladder").count() == 1, "beside a to-do for the day")

            # ---- drawn on the hours, then dragged, then made longer
            cols = page.locator(".fu-calcols").bounding_box()

            def y(hour):
                now = page.locator(".fu-calcols").bounding_box()
                return now["y"] + now["height"] * hour / 24
            page.locator(".fu-calscroll").evaluate("(el) => { el.scrollTop = 11.5 * 48; }")
            page.wait_for_timeout(100)
            drag(page, None, (cols["x"] + 300, y(16.5)), (cols["x"] + 300, y(15) + 2))
            card.wait_for()
            check("15:00 – 16:30" in card.inner_text(), f"what's drawn is the time ({card.inner_text()!r})")
            card.get_by_label("Calendar").select_option(label="Work")
            card.get_by_label("What it is").fill("Paint the fence")
            card.get_by_role("button", name="Save").click()
            ev("Paint the fence").wait_for()
            until("it's in Work on the server", lambda: on_server(url, "work"), lambda t: "Paint the fence" in t, 20)
            box = ev("Paint the fence").bounding_box()
            drag(page, box, (box["x"] + box["width"] / 2, box["y"] + 12 - 96))

            def fence():
                return next((x["start"][11:] + " " + x["end"][11:] for x in events(app) if x["title"] == "Paint the fence"), None)
            until("dragged two hours up", fence, lambda t: t == "13:00 14:30", 10)
            until("the page shows it there", lambda: ev("Paint the fence").get_attribute("aria-label"), lambda t: "13:00" in t, 10)
            # (while "Saved." slides in, the browser takes no press anywhere)
            until("the event takes a press again", lambda: page.evaluate("document.documentElement.className"), lambda c: "toast" not in c, 10)
            page.wait_for_timeout(400)
            box = ev("Paint the fence").bounding_box()
            drag(page, None, (box["x"] + 100, box["y"] + box["height"] + 24), (box["x"] + 100, box["y"] + box["height"] - 2))
            until("and its end half an hour down", fence, lambda t: t == "13:00 15:00", 10)
            page.get_by_role("button", name="Undo").first.click()
            until("Undo puts it back", fence, lambda t: t == "13:00 14:30", 10)

            # ---- one time of a weekly one
            go(f"/calendar?view=week&day={day(7)}")
            ev("Choir").click()
            card.get_by_text("Every week").wait_for()
            shot(page, "3-week")
            readable(page, "A week, with an event open")
            card.get_by_role("button", name="Change").click()
            page.get_by_label("At", exact=True).first.fill("19:30")
            page.get_by_role("button", name="Save", exact=True).click()
            page.get_by_role("button", name="This one", exact=True).click()

            def choir():
                return [x["start"] for x in events(app, -7, 24) if x["title"] == "Choir"]
            want = f"{MONDAY + datetime.timedelta(days=7)}T19:30"
            got = until("that one is moved", choir, lambda t: want in t, 10)
            check(sum("T18:00" in x for x in got) >= 2, f"and only that one ({got})")
            until("the server has it as one time of it", lambda: on_server(url), lambda t: "RECURRENCE-ID" in t, 20)

            # ---- an invitation answered
            go(f"/calendar?view=day&day={day(1)}")
            ev("Budget review").click()
            card.get_by_text("2 guests").wait_for()
            shot(page, "4-day")
            if card.get_by_role("group", name="Are you going?").count():
                card.get_by_role("button", name="Yes", exact=True).click()
                until("the answer is on the server", lambda: on_server(url, "work"), lambda t: t.count("PARTSTAT=ACCEPTED") == 2, 20)
            else:
                check(False, "the invitation can be answered")
            page.keyboard.press("Escape")
            check(card.count() == 0, "Esc shuts the card")
            budget = next(x for x in events(app) if x["title"] == "Budget review")
            at = f"/api/calendar/events/{budget['event']}?calendar={budget['calendar']}"
            st, no = app.api("PUT", at, {"place": "Room 2"})
            check(st == 400 and "guests" in str(no), f"an AI's change to one with guests is held back until it's asked about ({st} {no})")
            st, yes = app.api("PUT", at, {"place": "Room 2", "tell": True})
            check(st == 200, f"and made once it was ({st} {yes if st != 200 else ''})")

            # ---- the server away
            away.set()
            until("the server is away", lambda: state["up"], lambda u: not u, 20)
            ev("Lunch with Grace").click()
            card.get_by_role("button", name="Delete").click()
            until("deleted here at once", lambda: str(events(app)), lambda t: "Lunch with Grace" not in t, 10)
            app.api("POST", "/api/calendar/events", {"words": "Dentist tomorrow 9:30am", "calendar": e["calendar"]})
            until("a change waits", lambda: [x["waits"] for x in events(app) if x["title"] == "Dentist"], lambda t: t == [True], 10)
            go(f"/calendar?view=day&day={day(1)}")
            ev("Dentist").click()
            card.get_by_text("Saved here").wait_for()
            check(True, "and says so")
            page.keyboard.press("Escape")
            away.clear()
            until("the server is back", lambda: state["up"], bool, 20)
            app.api("POST", "/api/calendar/calendars/check", {})
            text = until("it goes when it can", lambda: on_server(url), lambda t: "Dentist" in t, 20)
            check("Lunch with Grace" not in text, "with what was deleted")

            # ---- linked, found
            dentist = next(x for x in events(app) if x["title"] == "Dentist")
            st, v = app.api("POST", "/api/todos", {"text": f"Bring the x-rays to [@Dentist](/calendar?event={dentist['event']})"})
            check(st == 200, f"a to-do mentions it ({st})")
            st, v = app.api("GET", f"/api/links?of=event:{dentist['event']}")
            check("x-rays" in str(v), f"the event knows what mentions it ({str(v)[:300]})")
            st, v = app.api("GET", "/api/spotlight?q=dentist")
            check(st == 200 and "event:" in str(v), f"the search box finds it ({st} {str(v)[:200]})")
            go("/calendar")
            page.keyboard.press("/")
            page.get_by_role("searchbox", name="Search your events").fill("dent")
            page.locator(".fu-calfound button").filter(has_text="Dentist").click()
            card.get_by_text("x-rays").wait_for()
            check(f"event={dentist['event']}" in page.url, "found by the page's own search, open at its own address")
            shot(page, "5-event-linked")
            page.keyboard.press("Escape")

            # ---- the other views
            for view, sees in (("month", "Choir"), ("schedule", "Choir"), ("year", None)):
                go(f"/calendar?view={view}")
                if sees:
                    ev(sees).wait_for()
                    check(page.get_by_text("Grace Park’s birthday").count() >= 1 or day(2).month != TODAY.month, f"{view}: a birthday is there")
                page.wait_for_timeout(300)
                shot(page, f"6-{view}")
                readable(page, f"The {view} view")
            go("/calendar?view=month")
            page.keyboard.press("w")
            page.locator(".fu-calgrid").wait_for()
            page.keyboard.press("j")
            check(re.search(r"day=", page.url), f"keys change the view and go on ({page.url})")

            # ---- every choice in the form
            page.keyboard.press("n")
            card.get_by_role("button", name="More choices").click()
            page.get_by_label("What it is").fill("Bins out")
            page.get_by_label("Repeats").select_option(label="Another way")
            page.get_by_label("Every", exact=True).fill("2")
            page.locator("label", has_text=re.compile("^Ends")).locator("select").select_option(label="After some times")
            page.get_by_label("How many times").fill("4")
            page.wait_for_timeout(500)
            shot(page, "7-form")
            readable(page, "The form")
            page.get_by_role("button", name="Create", exact=True).click()
            until("every two weeks, four times", lambda: len([x for x in events(app, -7, 90) if x["title"] == "Bins out"]), lambda n: n == 4, 10)

            # ---- told before it starts
            soon = datetime.datetime.now() + datetime.timedelta(minutes=11)
            if soon.date() == TODAY:
                app.api("POST", "/api/calendar/events", {"title": "Call the plumber", "start": soon.strftime("%Y-%m-%dT%H:%M"), "remind": [10], "calendar": "own"})
                until("a reminder is told", lambda: [n for n in app.api("GET", "/api/notifications")[1]["items"] if n["kind"] == "event"], lambda n: "Call the plumber" in str(n), 110)

            # ---- a phone
            phone = br.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=3 if SHOTS else 1, is_mobile=True, has_touch=True)
            q = phone.new_page()
            q.set_default_timeout(12000)
            q.on("pageerror", lambda e: errors.append(str(e)))
            q.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            for view in ("schedule", "week", "month", "day"):
                q.goto(f"{site}/calendar?view={view}", wait_until="networkidle")
                q.wait_for_timeout(300)
                wide = q.evaluate("document.documentElement.scrollWidth - document.documentElement.clientWidth")
                check(wide <= 0, f"nothing runs off the side of a phone, {view} ({wide})")
                shot(q, f"8-phone-{view}")
            q.get_by_role("button", name="New event").tap()
            q.locator(".fu-calcard").get_by_label("What it is").fill("Haircut today 5pm")
            q.wait_for_timeout(400)
            shot(q, "8-phone-new")
            readable(q, "A phone's new event")
            q.locator(".fu-calcard").get_by_role("button", name="Save").tap()
            until("made on a phone", lambda: str(events(app)), lambda t: "Haircut" in t, 10)
            q.get_by_role("button", name="Your calendars").tap()
            q.get_by_role("checkbox", name="Work").wait_for()
            q.wait_for_timeout(300)
            shot(q, "8-phone-calendars")
            readable(q, "A phone's calendars")

            # ---- the account taken away
            acc = app.api("GET", "/api/dav?service=calendars")[1]["accounts"][0]["id"]
            st, v = app.api("DELETE", f"/api/dav/accounts/{acc}?service=calendars")
            check(st == 200 and "Choir" not in str(events(app)), f"the account's events leave with it ({st} {v})")
            check("SUMMARY:Choir" in on_server(url), "and stay on the server")
            check(not errors, f"no page errors ({errors})")
            br.close()
    finally:
        web.terminate()
        web.wait(timeout=30)


if __name__ == "__main__":
    main()
