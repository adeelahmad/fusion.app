"""The morning and evening briefing, and calendars (ADR-200, ADR-201), end to end with the real app and an invented day:

- a calendar read by its address (a stand-in server), its address never given back; one that's wrong says so; an event
  of the owner's own, added, moved and deleted in the page;
- the briefing says what's on, what's to do and whose birthday it is, on Home and on its own page; a to-do ticked there
  is done; a part left out isn't said;
- the episode: made by pressing, and by itself once it's turned on, told of once, and played.

    FUSION_VOICES=$HOME/scratch/voices python3 -I rust/tools/briefing_e2e.py

FUSION_VOICES is a folder the voices are kept in (151 MB, downloaded the first time); without it no episode is made.
SHOTS=<folder> keeps pictures of the pages. Its work is PARITY_FIXTURES/briefing-e2e; KEEP=1 keeps it. No AI is set up."""
import datetime
import os
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import flows_e2e as base  # noqa: E402
import make_e2e as m  # noqa: E402

d = m.d
d.WORK = d.FIXTURES / "briefing-e2e"
check, until = d.check, d.until
SHOTS = os.environ.get("SHOTS")
NOW = datetime.datetime.now()
TODAY, TOMORROW = NOW.date(), NOW.date() + datetime.timedelta(days=1)
LATE = NOW.hour >= 23  # (nothing is still to come today)


class Calendar(BaseHTTPRequestHandler):
    """A calendar at a secret address, as Google writes one."""
    name = "Dentist"

    def log_message(self, *a):
        pass

    def do_GET(self):
        if "basic.ics" not in self.path:
            self.send_response(404)
            self.end_headers()
            return
        day = TODAY.strftime("%Y%m%d")
        next_day = TOMORROW.strftime("%Y%m%d")
        body = "\r\n".join([
            "BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//Stand-in//EN", "X-WR-CALNAME:Alex's work",
            "BEGIN:VEVENT", "UID:a@example.com", f"DTSTART:{day}T233000", f"DTEND:{day}T235500", f"SUMMARY:{Calendar.name}", "LOCATION:12 High Street", "END:VEVENT",
            "BEGIN:VEVENT", "UID:b@example.com", f"DTSTART:{next_day}T093000", f"DTEND:{next_day}T100000", "RRULE:FREQ=WEEKLY;COUNT=5", "SUMMARY:Team meeting",
            "DESCRIPTION:Join at https://meet.google.com/abc-defg-hij", "END:VEVENT", "END:VCALENDAR", ""]).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/calendar")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def calendar_server():
    s = HTTPServer(("127.0.0.1", 0), Calendar)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s.server_port


def by_api(app, port):
    st, v = app.api("GET", "/api/calendar")
    check(st == 200 and v["events"] == [], f"nothing on to begin with ({st} {str(v)[:200]})")
    st, v = app.api("GET", "/api/ask/settings")
    s = v["settings"]
    s["web"]["allow_hosts"] = ["127.0.0.1"]
    st, v = app.api("PUT", "/api/ask/settings", {"settings": s})
    check(st == 200, f"the stand-in's host may be read from ({st} {str(v)[:200]})")
    secret = f"http://127.0.0.1:{port}/private-0123abcd/basic.ics"
    st, v = app.api("POST", "/api/calendar/calendars", {"url": secret.replace("basic", "nothing")})
    check(st >= 400 and "0123abcd" not in str(v), f"a wrong address is said, without the address ({st} {str(v)[:200]})")
    st, v = app.api("POST", "/api/calendar/calendars", {"url": secret})
    check(st == 200, f"the calendar is read ({st} {str(v)[:300]})")
    st, v = app.api("GET", "/api/calendar")
    check([e["title"] for e in v["events"]].count("Team meeting") == 2 and "Dentist" in str(v), f"what's on in two weeks ({[(e['title'], e['day']) for e in v['events']]})")
    check("0123abcd" not in str(v), "its address isn't given back")
    st, v = app.api("GET", "/api/briefing?when=morning")
    check(st == 200 and "ladder" in v["text"].lower() and "Maya" in v["text"], f"the morning: a to-do and a birthday ({v.get('text')})")
    check(LATE or "Dentist" in v["text"], "and what's on today")
    st, v = app.api("GET", "/api/briefing?when=evening")
    check(st == 200 and "Team meeting" in v["text"], f"the evening: what's on tomorrow ({v.get('text')})")
    st, _ = app.api("PATCH", "/api/briefing/choices", {"length": "endless"})
    check(st >= 400, f"a length there isn't is refused ({st})")
    return v


def letters(app, home):
    """An email from Maya in the inbox and one in spam: the first is told of, the second isn't."""
    app.api("GET", "/api/mail/inbox")  # (the mail's tables are made when it's first asked for)
    con = sqlite3.connect(home / "pytts.db", timeout=20)
    with con:
        maya = con.execute("SELECT id FROM voices WHERE name = 'Maya'").fetchone()[0]
        con.execute("INSERT INTO mail_addresses(address, name, voice_id, how) VALUES ('maya@example.com', 'Maya', ?, 'named')", (maya,))
        for n, (role, subject) in enumerate([("inbox", "Saturday's picnic"), ("junk", "A prize for you")], 1):
            con.execute("INSERT INTO mail_inbox(id, account, path, subject, from_address, from_name, dated, relevant, at) "
                        "VALUES (?, 'a', ?, ?, 'maya@example.com', 'Maya', ?, 1, ?)", (n, f"{home}/none-{n}.eml", subject, time.time() - 60, time.time()))
            con.execute("INSERT INTO mail_folders(account, name, shown, role) VALUES ('a', ?, ?, ?)", (role, role, role))
            con.execute("INSERT INTO mail_places(account, folder, uid_validity, uid, inbox_id) VALUES ('a', ?, 1, ?, ?)", (role, n, n))
    con.close()
    st, v = app.api("GET", "/api/briefing?when=morning")
    check("picnic" in v["text"] and "prize" not in v["text"], f"an email from Maya is told of, one in spam isn't ({v.get('text')})")
    check("/inbox?id=1" in str(v), "and it opens in Email")


def readable(page, where):
    axe = Path(__file__).resolve().parents[2] / "web/node_modules/axe-core/axe.min.js"
    page.add_script_tag(path=str(axe))
    for theme in ("light", "dark"):
        page.emulate_media(color_scheme=theme)
        page.wait_for_timeout(400)
        bad = page.evaluate("""() => axe.run('main', {runOnly: ['wcag2a', 'wcag2aa', 'wcag21aa', 'wcag22aa']})
            .then(r => r.violations.map(v => v.id + ': ' + v.nodes.map(n => n.target).join(', ')))""")
        check(not bad, f"{where} can be read by everyone, {theme} ({bad})")
    page.emulate_media(color_scheme="light")


def pages(app, env, voices):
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
            page.screenshot(path=str(Path(SHOTS) / f"{name}.png"), full_page=name.endswith("all"))
    try:
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server", "--autoplay-policy=no-user-gesture-required"])
            page = b.new_page(viewport={"width": 1400, "height": 1000}, device_scale_factor=2 if SHOTS else 1)
            page.set_default_timeout(20000)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            card = page.locator(".fu-homebrief")
            card.wait_for()
            check("briefing" in card.inner_text(), f"Home has the briefing ({card.inner_text()!r})")
            shot(page, "1-home")

            # the calendar: an event written, moved, deleted
            page.goto(f"{site}/calendar", wait_until="networkidle")
            page.get_by_role("button", name="New event").first.click()
            page.get_by_label("What it is").fill("Lunch with Maya")
            page.wait_for_timeout(600)
            shot(page, "2-new-event")
            page.get_by_role("button", name="Create", exact=True).click()
            page.get_by_text("Lunch with Maya").first.wait_for()
            mine = [e for e in app.api("GET", "/api/calendar")[1]["events"] if e["title"] == "Lunch with Maya"]
            check(len(mine) == 1, f"one event is written ({mine})")
            page.locator("section, main").get_by_role("button", name="Lunch with Maya").last.click()
            page.locator(".fu-papercard").get_by_role("button", name="Change", exact=True).click()
            page.get_by_label("What it is").fill("Supper with Maya")
            page.get_by_role("button", name="Save", exact=True).click()
            page.get_by_text("Supper with Maya").first.wait_for()
            shot(page, "3-calendar")
            readable(page, "Calendar")
            page.locator(".fu-papercard").get_by_role("button", name="Delete", exact=True).click()
            until("the event is gone", lambda: str(app.api("GET", "/api/calendar")[1]["events"]), lambda t: "Supper" not in t, 10)
            page.goto(f"{site}/calendar?add", wait_until="networkidle")
            page.get_by_role("dialog").wait_for()
            shot(page, "4-add-a-calendar")

            # the briefing
            page.goto(f"{site}/briefing?when=morning", wait_until="networkidle")
            page.locator(".fu-briefpart").first.wait_for()
            shot(page, "5-morning-all")
            readable(page, "Briefing")
            page.get_by_role("button", name="Done: Return the ladder").click()
            until("ticked there, it's done", lambda: app.api("GET", "/api/briefing?when=morning")[1]["text"], lambda t: "ladder" not in t.lower(), 10)
            page.get_by_role("button", name="What goes in, and who reads it").click()
            page.get_by_role("switch", name="Birthdays").click(force=True)
            until("a part left out isn't said", lambda: app.api("GET", "/api/briefing?when=morning")[1]["text"], lambda t: "Maya" not in t, 10)
            readable(page, "its choices")
            shot(page, "6-choices-all")
            page.get_by_role("radio", name="Evening").or_(page.get_by_role("button", name="Evening", exact=True)).first.click()
            page.get_by_text("Team meeting").first.wait_for()
            shot(page, "7-evening-all")

            if voices:
                page.get_by_role("button", name="Make an episode of it").click()
                page.locator(".fu-brief .fu-playhere").wait_for(timeout=240000)
                check(True, "an episode is made and there to play")
                shot(page, "8-episode-all")
                v = app.api("GET", "/api/made")[1]["made"]
                check(v and v[0]["kind"] == "audio" and v[0]["title"].startswith("Evening briefing"), f"it's in Make ({str(v[:1])[:300]})")
                by_itself(app)

            phone = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=3 if SHOTS else 1, is_mobile=True, has_touch=True)
            q = phone.new_page()
            q.on("pageerror", lambda e: errors.append(str(e)))
            q.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            for i, at in enumerate(("/", "/calendar", "/briefing?when=morning")):
                q.goto(site + at, wait_until="networkidle")
                q.wait_for_timeout(500)
                wide = q.evaluate("document.documentElement.scrollWidth - document.documentElement.clientWidth")
                check(wide <= 0, f"nothing runs off the side of a phone at {at} ({wide})")
                shot(q, f"9-phone-{i}")
            check(not errors, f"no page errors ({errors})")
            b.close()
    finally:
        web.terminate()
        web.wait(timeout=30)


def by_itself(app):
    """Turned on for a minute or two from now, one is made without anybody pressing."""
    soon = datetime.datetime.now() + datetime.timedelta(minutes=2)
    if soon.date() != TODAY:
        return
    was = len(app.api("GET", "/api/made")[1]["made"])
    st, v = app.api("PATCH", "/api/briefing/choices", {"morning": {"on": True, "at": soon.strftime("%H:%M")}})
    check(st == 200 and v["morning"]["on"], f"the morning one is turned on ({st})")
    until("it's made by itself", lambda: len(app.api("GET", "/api/made")[1]["made"]), lambda n: n == was + 1, 240)

    def told():
        return [n for n in app.api("GET", "/api/notifications")[1]["items"] if n["kind"] == "briefing"]
    until("it's told of", told, lambda n: any("when=morning" in (x.get("link") or "") for x in n), 180)
    check(len([x for x in told() if "when=morning" in x["link"]]) == 1, f"once ({told()})")


def main():
    shutil.rmtree(d.WORK, ignore_errors=True)
    d.WORK.mkdir(parents=True)
    home, env = d.make_home()
    voices = os.environ.get("FUSION_VOICES")
    if voices:
        Path(voices).mkdir(parents=True, exist_ok=True)
        env["PYTTS_CACHE"] = voices
        env["FUSION_MODEL_DOWNLOAD"] = "1"
    with sqlite3.connect(home / "pytts.db") as con:
        con.execute("INSERT OR IGNORE INTO voices(name, auto) VALUES ('Maya', 0)")
    con.close()
    app = d.App(env, home)
    app.start()
    try:
        yesterday = TODAY - datetime.timedelta(days=1)
        st, _ = app.api("POST", "/api/todos", {"text": "Return the ladder", "due": yesterday.isoformat()})
        check(st == 200, f"a to-do is added ({st})")
        st, v = app.api("POST", "/api/dates", {"person": "Maya", "date": TODAY.strftime("--%m-%d")})
        check(st == 200, f"a birthday is written down ({st} {str(v)[:200]})")
        by_api(app, calendar_server())
        letters(app, home)
        pages(app, env, voices)
        log = (d.WORK / "app.log").read_text(errors="replace")
        check("0123abcd" not in log, "the calendar's address isn't in the log")
    finally:
        app.stop()
    print(f"\n{len(d.PASSED)} passed, {len(d.FAILS)} failed")
    if d.FAILS:
        print(f"see {d.WORK / 'app.log'}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(d.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
