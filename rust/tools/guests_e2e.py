"""Guests of an event (ADR-228), end to end: the real app, an email account in memory, and a browser.

- people picked in the event's form get an invitation once it's said yes to, with buttons to answer it in their mail
  app; one taken back within seconds never goes;
- their answer comes back by email and is on the event, from them alone; a new time asks them again, and a deleted
  event tells them it's off;
- an invitation that came by email is answered by email;
- a calendar on a server that writes to nobody (Radicale) is told of by Fusion's email too;
- an AI's call that would email anyone is held back until it's asked about.

    PATH=<venv with radicale>/bin:$PATH TMPDIR=$HOME/scratch/tmp python3 rust/tools/guests_e2e.py

FUSION_BIN, FUSION_WEB_DIST, SHOTS and KEEP as in calendar_e2e. Its work is PARITY_FIXTURES/guests-e2e."""
import email
import email.policy
import os
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import calendar_e2e as c  # noqa: E402
from fake_mail import FakeMail  # noqa: E402

b, d, dav, base, check, until, day = c.b, c.d, c.dav, c.base, c.check, c.until, c.day
d.WORK = d.FIXTURES / "guests-e2e"
ME, SECRET = "ada@example.com", "not-a-real-password"
SHOTS = os.environ.get("SHOTS")


class Letter:
    """One that was sent: to whom, its subject, and the calendar in it."""
    def __init__(self, s):
        m = email.message_from_bytes(s["raw"], policy=email.policy.default)
        self.to, self.subject = sorted(s["to"]), str(m["Subject"])
        parts = [p for p in m.walk() if p.get_content_type() == "text/calendar"]
        self.parts = len(parts)
        self.beside = any(p.get_content_type() == "text/calendar" for a in m.walk() if a.get_content_type() == "multipart/alternative" for p in a.iter_parts())
        self.method = parts[0].get_param("method") if parts else None
        raw = parts[0].get_payload(decode=True).decode() if parts else ""
        self.ics = raw.replace("\r\n ", "")
        self.text = m.get_body(("plain",)).get_content()

    def line(self, name):
        return next((x for x in self.ics.splitlines() if x.split(":")[0].split(";")[0] == name), "")

    def __repr__(self):
        return f"<{self.method} {self.subject!r} to {self.to}>"


def answer(of, who, said):
    """What Gmail or Outlook sends back when someone presses Yes."""
    n = answer.n = getattr(answer, "n", 0) + 1
    ics = "\r\n".join(["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//Other//EN", "METHOD:REPLY", "BEGIN:VEVENT", of.line("UID"), of.line("SEQUENCE") or "SEQUENCE:0",
                       "DTSTAMP:20270101T000000Z", of.line("DTSTART"), of.line("ORGANIZER"), f"ATTENDEE;PARTSTAT={said}:mailto:{who[1]}", "END:VEVENT", "END:VCALENDAR", ""])
    return message(who, f"{said.title()}: {of.subject}", ics, "REPLY", f"reply{n}")


def message(who, subject, ics, method, key):
    m = email.message.EmailMessage()
    m["From"], m["To"], m["Subject"], m["Message-ID"] = f"{who[0]} <{who[1]}>", ME, subject, f"<{key}@mail>"
    m["Date"] = email.utils.formatdate(localtime=True)
    m.set_content(subject)
    m.add_alternative(ics, subtype="calendar", params={"method": method})
    return m.as_bytes()


def main():
    shutil.rmtree(d.WORK, ignore_errors=True)
    d.WORK.mkdir(parents=True)
    home, env = d.make_home()
    if os.environ.get("FUSION_WEB_DIST"):
        env["FUSION_WEB_DIST"] = os.environ["FUSION_WEB_DIST"]
    server = FakeMail(ME, SECRET)
    app = d.App(env, home)
    app.start()
    with server:
        try:
            st, no = app.api("POST", "/api/calendar/events", {"title": "Dinner", "start": f"{day(3)}T19:00", "guests": ["ann@example.com"], "tell": True})
            check(st == 400 and "email account" in str(no), f"with no email account, it says what to do first ({st} {no})")
            st, r = app.api("POST", "/api/mail/accounts", {"user": ME, "title": "Personal", "host": "127.0.0.1", "port": server.imap, "tls": "none", "secret": SECRET,
                                                           "smtp": f"127.0.0.1:{server.smtp}", "whole": True, "from_name": "Ada Park"})
            check(st == 200, f"an email account ({st} {r if st != 200 else ''})")
            st, r = app.api("POST", "/api/contacts", {"name": "Ann Lee", "fields": [{"kind": "email", "value": "ann@example.com"}]})
            check(st == 200, f"a contact ({st} {r if st != 200 else ''})")
            pages(app, env, server)
            service(app, server)
            log = (d.WORK / "app.log").read_text(errors="replace")
            check(SECRET not in log and "panicked" not in log, "no password and no panic in the log")
        finally:
            app.stop()
    print(f"\n{len(d.PASSED)} passed, {len(d.FAILS)} failed")
    if d.FAILS:
        print(f"see {d.WORK / 'app.log'}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(d.WORK, ignore_errors=True)


def letters(server, n, seconds=40):
    until(f"{n} letters have gone", lambda: len(server.sent), lambda k: k >= n, seconds)
    return [Letter(s) for s in server.sent]


def event(app, title):
    return next((x for x in c.events(app) if x["title"] == title), None)


def said(app, title, who):
    app.api("POST", "/api/calendar/calendars/check", {})
    e = event(app, title)
    return next((p["said"] for p in e["people"] if p["email"] == who), None) if e else None


def service(app, server):
    """A server for calendars that writes to nobody: Fusion's email does."""
    port = dav.port()
    n = len(server.sent)
    with dav.radicale(d.WORK / "radicale", port):
        st, r = app.api("POST", "/api/dav/accounts", {"kind": "other", "user": dav.USER, "password": dav.PASSWORD, "url": f"http://127.0.0.1:{port}", "service": "calendars"})
        check(st == 200, f"a calendar account ({st} {str(r)[:200]})")
        app.api("POST", "/api/calendar/calendars/check", {})
        cal = next(x for x in app.api("GET", "/api/calendar")[1]["calendars"] if x["kind"] == "caldav")
        st, r = app.api("POST", "/api/calendar/events", {"title": "Recital", "start": f"{day(5)}T18:00", "guests": ["tom@example.com"], "tell": True, "calendar": cal["id"]})
        check(st == 200 and r.get("letters") == 1, f"asked to one there, Tom gets Fusion's email ({st} {r})")
        check(letters(server, n + 1)[-1].to == ["tom@example.com"], "and it goes")
        text = until("the server has the guest", lambda: c.on_server(f"http://127.0.0.1:{port}").replace("\r\n ", ""), lambda t: "mailto:tom@example.com" in t, 20)
        check("ORGANIZER" in text, "and who asks")


def pages(app, env, server):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(d.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(d.WORK), stdout=open(d.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = os.environ.get("CHROME") or next((x for x in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium",
             "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(x).exists()), None)

    def up():
        try:
            return base.http("GET", site + "/")[0]
        except OSError:
            return None

    def shot(page, name):
        if SHOTS:
            Path(SHOTS).mkdir(parents=True, exist_ok=True)
            page.screenshot(path=str(Path(SHOTS) / f"guests-{name}.png"))
    try:
        until("the web app answers", up, lambda s: s == 200, 30)
        with sync_playwright() as p:
            br = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = br.new_page(viewport={"width": 1440, "height": 960}, device_scale_factor=2 if SHOTS else 1)
            page.set_default_timeout(12000)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            card, ask = page.locator(".fu-calcard"), page.get_by_role("dialog").last

            def go(n):
                page.goto(f"{site}/calendar?view=day&day={day(n)}", wait_until="domcontentloaded")
                page.locator(".fu-calmain .fu-calgrid").first.wait_for()

            def ev(title):
                return page.locator(".fu-calmain [data-event]").filter(has_text=title).first

            # ---- asked, in the form
            go(3)
            page.get_by_role("button", name="New event").first.click()
            page.get_by_label("What it is").fill(f"Dinner {day(3)} 7pm at 12 Hill Street")
            page.get_by_role("button", name="More choices").click()
            box = page.get_by_role("combobox", name="Guests")
            box.fill("ann")
            page.get_by_role("option", name="Ann Lee").click()
            box.fill("tom@example.com")
            box.press("Enter")
            check(page.locator(".fu-mailchip").count() == 2, "a contact picked by name, and an address typed")
            shot(page, "1-form")
            c.readable(page, "The form with guests")
            page.get_by_role("button", name="Create").click()
            ask.get_by_text("Invite Ann Lee and tom@example.com?").wait_for()
            shot(page, "2-ask")
            ask.get_by_role("button", name="Back").click()
            page.wait_for_timeout(600)
            check(event(app, "Dinner") is None and not server.sent, "Back: nothing is made and nothing goes")
            page.get_by_role("button", name="Create").click()
            ask.get_by_role("button", name="Send").click()
            page.get_by_text("An email goes to the guests").wait_for()
            first = letters(server, 1)[0]
            check(first.to == ["ann@example.com", "tom@example.com"] and first.method == "REQUEST" and first.subject.startswith("Invitation: Dinner"), f"both are invited ({first})")
            check(first.beside and first.parts == 2, f"with buttons in their mail app, and a file for the rest ({first.parts})")
            check("12 Hill Street" in first.text and "19:00" in first.text and "Ada Park" in first.text, f"in words too ({first.text!r})")
            check("VALARM" not in first.ics and ME in first.line("ORGANIZER"), "it's from the owner, without their reminders")

            # ---- they answer
            server.put("INBOX", answer(first, ("Ann Lee", "ann@example.com"), "ACCEPTED"))
            until("Ann's yes is on the event", lambda: said(app, "Dinner", "ann@example.com"), lambda s: s == "accepted", 60)
            fake = answer(first, ("Eve", "eve@example.com"), "DECLINED").replace(b"mailto:eve@", b"mailto:tom@")
            server.put("INBOX", fake)
            server.put("INBOX", answer(first, ("Zoe", "zoe@example.com"), "ACCEPTED"))
            page.wait_for_timeout(6000)
            check(said(app, "Dinner", "tom@example.com") == "" and len(event(app, "Dinner")["people"]) == 2, "nobody answers for someone else, or asks themselves in")
            until("and it's in the bell", lambda: [n["title"] for n in app.api("GET", "/api/notifications")[1]["items"]], lambda t: "Ann Lee is coming" in t, 20)
            go(3)
            ev("Dinner").click()
            card.get_by_text("2 guests: 1 coming").wait_for()
            shot(page, "3-card")
            page.keyboard.press("Escape")

            # ---- what only the owner sees goes without a word; a new time doesn't
            e = event(app, "Dinner")
            at = f"/api/calendar/events/{e['event']}?calendar={e['calendar']}"
            st, r = app.api("PUT", at, {"remind": [60]})
            check(st == 200 and r["letters"] == 0, f"a reminder is nobody else's business ({st} {r})")
            st, no = app.api("PUT", at, {"start": f"{day(3)}T20:00"})
            check(st == 400 and "tell" in str(no), f"an AI's change waits until it's asked about ({st} {no})")
            st, no = app.api("POST", "/api/calendar/events", {"title": "Party", "start": f"{day(4)}T20:00", "guests": ["tom@example.com"]})
            check(st == 400 and event(app, "Party") is None, f"so does an invitation ({st} {no})")
            b1 = ev("Dinner").bounding_box()
            page.locator(".fu-calgrid").first.wait_for()
            c.drag(page, b1, (b1["x"] + b1["width"] / 2, b1["y"] + 12 + b1["height"]))
            ask.get_by_text("Tell the guests?").wait_for()
            ask.get_by_role("button", name="Send").click()
            new = letters(server, 2)[1]
            check(new.subject.startswith("Changed: Dinner") and new.method == "REQUEST" and new.line("SEQUENCE") > first.line("SEQUENCE"), f"dragged to another time, they hear of it ({new} {new.line('SEQUENCE')})")
            check(said(app, "Dinner", "ann@example.com") == "", "and Ann is asked again")

            # ---- taken back before it goes; then deleted
            st, r = app.api("PUT", at, {"title": "Supper", "tell": True})
            check(st == 200 and r["letters"] == 1, f"a new name ({st} {r})")
            st, u = app.api("POST", "/api/calendar/undo", {"undo": r["undo"], "tell": True})
            check(st == 200 and u["letters"] == 0 and event(app, "Dinner"), f"Undo within seconds: no letter goes ({st} {u})")
            page.wait_for_timeout(12000)
            check(len(server.sent) == 2, f"none did ({len(server.sent)})")
            go(3)
            ev("Dinner").click()
            card.get_by_role("button", name="Delete").click()
            ask.get_by_role("button", name="Delete and send").click()
            off = letters(server, 3)[2]
            check(off.method == "CANCEL" and off.subject.startswith("Cancelled: Dinner") and "STATUS:CANCELLED" in off.ics, f"deleted, they hear it's off ({off})")

            # ---- the owner is asked, by email
            when = f"DTSTART:{c.utc(day(3), 12):%Y%m%dT%H%M%SZ}"
            party = "\r\n".join(["BEGIN:VCALENDAR", "VERSION:2.0", "PRODID:-//Other//EN", "METHOD:REQUEST", "BEGIN:VEVENT", "UID:picnic@other", "SEQUENCE:0", "DTSTAMP:20270101T000000Z", when, "DURATION:PT2H",
                                 "SUMMARY:Picnic", "ORGANIZER;CN=Ann Lee:mailto:ann@example.com", f"ATTENDEE;PARTSTAT=NEEDS-ACTION;RSVP=TRUE:mailto:{ME}", "END:VEVENT", "END:VCALENDAR", ""])
            server.put("INBOX", message(("Ann Lee", "ann@example.com"), "Invitation: Picnic", party, "REQUEST", "picnic"))

            def came():
                app.api("POST", "/api/calendar/calendars/check", {})
                v = app.api("GET", f"/api/calendar?from={day(0)}&to={day(9)}")[1]
                for i in v["invitations"]:
                    app.api("POST", f"/api/calendar/invitations/{i['id']}", {"keep": True})
                return event(app, "Picnic")
            until("an invitation from email is on the calendar", came, bool, 60)
            go(3)
            ev("Picnic").click()
            card.get_by_role("button", name="Yes", exact=True).click()
            yes = letters(server, 4)[3]
            check(yes.method == "REPLY" and yes.to == ["ann@example.com"] and "PARTSTAT=ACCEPTED" in yes.ics and yes.subject.startswith("Yes: Picnic"), f"Yes goes to whoever asked ({yes})")
            check(event(app, "Picnic")["said"] == "accepted", "and it's kept")
            check(not errors, f"no errors on the page ({errors})")
            br.close()
    finally:
        web.terminate()
        web.wait(10)


if __name__ == "__main__":
    main()
