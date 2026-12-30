"""Days that files say, put on the calendar with one press, end to end: the real app, an email account in memory, and a
browser. No models: dates are read by rules.

- a letter in a watched folder and an email are read by themselves; their days to come are offered, a day gone by isn't;
- one press makes the event, named and timed by the sentence, with the sentence and a link to the file in its notes; a
  second press makes no other; Undo takes it off and it's offered again;
- a date said not to be in the file isn't offered.

    TMPDIR=$HOME/scratch/tmp python3 rust/tools/found_dates_e2e.py

FUSION_BIN, FUSION_WEB_DIST, CHROME, SHOTS and KEEP as in calendar_e2e. Its work is PARITY_FIXTURES/found-dates-e2e."""
import email.message
import email.utils
import os
import shutil
import sys
from datetime import date, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import calendar_e2e as c  # noqa: E402
import gallery_e2e as gallery  # noqa: E402
import sources_e2e as sources  # noqa: E402
from fake_mail import FakeMail  # noqa: E402

d, base, check, until = c.d, c.base, c.check, c.until
d.WORK = gallery.base.WORK = d.FIXTURES / "found-dates-e2e"
gallery.base.RUST = d.RUST
ME, SECRET, SHOTS = "ada@example.com", "not-a-real-password", os.environ.get("SHOTS")
PLAY, TRIP, OVER = date.today() + timedelta(40), date.today() + timedelta(75), date.today() - timedelta(400)


def words(x):
    return f"{x.day} {x:%B %Y}"


def letter():
    m = email.message.EmailMessage()
    m["From"], m["To"], m["Subject"], m["Message-ID"] = "Hill School <office@example.org>", ME, "Winter news", "<play@mail>"
    m["Date"] = email.utils.formatdate(localtime=True)
    m.set_content(f"Dear Ada,\n\nThe school play is on {words(PLAY)} at 6pm at the Town Hall. Tickets are free.\n\nThe last one was on {words(OVER)}.\n\nHill School\n")
    return m.as_bytes()


def days(app, ref):
    st, r = app.api("GET", f"/api/calendar/found/{ref}")
    return r.get("days", []) if st == 200 else []


def inbox(app):
    return (app.api("GET", "/api/mail/box?view=inbox")[1] or {}).get("items", [])


def main():
    shutil.rmtree(d.WORK, ignore_errors=True)
    d.WORK.mkdir(parents=True)
    home, env = d.make_home()
    if os.environ.get("FUSION_WEB_DIST"):
        env["FUSION_WEB_DIST"] = os.environ["FUSION_WEB_DIST"]
    media = d.WORK / "in"
    media.mkdir()
    (media / "Trip.txt").write_text(f"The trip\n\nWe leave on {words(TRIP)} at 15:30 from the north station.\nBring a coat.\n")
    sources.old(media / "Trip.txt")
    server = FakeMail(ME, SECRET)
    app, web = d.App(env, home), None
    app.start()
    with server:
        try:
            app.api("POST", "/api/watch", {"path": str(media), "options": {"kinds": ["document"]}})
            app.api("POST", "/api/watch/scan", {})
            row = until("the letter is in the library", lambda: sources.resources(home, str(media)), bool, 120)
            trip = f"x{row[0][0]}"
            got = until("its day is found", lambda: days(app, trip), bool, 240) or []
            check([x["day"] for x in got] == [str(TRIP)] and got[0]["start"] == f"{TRIP}T15:30" and got[0]["event"] is None, f"with its time ({got})")
            st, r = app.api("POST", "/api/calendar/events", {"found": got[0]["find"], "look": True})
            check(st == 200 and c.events(app, last=90) == [], f"looked at, nothing is made ({st} {r})")
            st, _ = app.api("POST", "/api/calendar/events", {"found": 999999})
            check(st == 400, f"one that isn't there says so ({st} {_})")

            st, r = app.api("POST", "/api/mail/accounts", {"user": ME, "title": "Personal", "host": "127.0.0.1", "port": server.imap, "tls": "none", "secret": SECRET,
                                                           "smtp": f"127.0.0.1:{server.smtp}", "whole": True, "from_name": "Ada Park"})
            check(st == 200, f"an email account ({st} {r if st != 200 else ''})")
            server.put("INBOX", letter())
            m = until("the email is there", lambda: next((x for x in inbox(app) if x["subject"] == "Winter news"), None), bool, 90)
            app.api("POST", f"/api/mail/inbox/{m['id']}/import", {})
            ref = until("and in the library", lambda: app.api("GET", f"/api/mail/inbox/{m['id']}/thread")[1]["messages"][0].get("ref"), bool, 60)
            got = until("the email's day is found", lambda: days(app, ref), bool, 240) or []
            check([(x["day"], x["title"]) for x in got] == [(str(PLAY), "The school play")], f"the one to come, by what it is ({got})")
            web = gallery.Web(app, env)
            pages(app, web.at, m, trip, ref)
            log = (d.WORK / "app.log").read_text(errors="replace")
            check("panicked" not in log and SECRET not in log, "no panic and no password in the log")
        finally:
            if web:
                web.proc.terminate()
            app.stop()
    print(f"\n{len(d.PASSED)} passed, {len(d.FAILS)} failed")
    if d.FAILS:
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(d.WORK, ignore_errors=True)


def pages(app, site, m, trip, ref):
    from playwright.sync_api import sync_playwright
    with sync_playwright() as p:
        br = p.chromium.launch(executable_path=os.environ.get("CHROME"), args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
        page = br.new_page(viewport={"width": 1440, "height": 960}, device_scale_factor=2 if SHOTS else 1)
        page.set_default_timeout(15000)
        errors = []
        page.on("pageerror", lambda e: errors.append(str(e)))

        def shot(name):
            if SHOTS:
                page.screenshot(path=str(Path(SHOTS) / f"dates-{name}.png"))
        page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
        page.goto(f"{site}/inbox", wait_until="domcontentloaded")
        page.get_by_text("Winter news").first.click()
        box = page.get_by_role("region", name="Days in this email")
        box.get_by_text("The school play").wait_for()
        shot("1-email")
        c.readable(page, "An email with a day in it")
        box.get_by_role("button", name="Add to calendar").click()
        box.get_by_text("On your calendar").wait_for()
        shot("2-added")
        e = next(iter(c.events(app, last=90)), {})
        check((e.get("title"), e.get("start"), e.get("place")) == ("The school play", f"{PLAY}T18:00", "the Town Hall"), f"one press: it's on the calendar ({e})")
        check("Tickets" not in e["title"] and f"](/resource/{ref})" in e["notes"] and "at 6pm" in e["notes"], f"with the words and the email ({e.get('notes')!r})")
        st, r = app.api("POST", "/api/calendar/events", {"found": days(app, ref)[0]["find"]})
        check(st == 200 and r.get("already") is True and len(c.events(app, last=90)) == 1, f"asked again, it's there once ({st} {r})")
        page.get_by_role("button", name="Undo").first.click()
        box.get_by_role("button", name="Add to calendar").wait_for()
        check(c.events(app, last=90) == [], "Undo takes it off, and it's offered again")

        page.goto(f"{site}/resource/{trip}", wait_until="domcontentloaded")
        add = page.get_by_role("button", name="Add to calendar").first
        add.wait_for()
        shot("3-letter")
        add.click()
        page.get_by_text("On your calendar", exact=True).first.wait_for()
        page.get_by_text("On your calendar", exact=True).first.click()
        page.locator(".fu-calcard").get_by_text("north station").first.wait_for()
        shot("4-event")
        check(True, "from a document too, and it opens the event")
        # a No in the file: not offered
        g = days(app, ref)[0]
        app.api("POST", f"/api/questions/about/{ref}", {"group": g["group"], "answer": "no", "via": "page"})
        check(days(app, ref) == [], "said not to be in the email, it isn't offered")
        check(errors == [], f"no errors on the page ({errors})")
        br.close()


if __name__ == "__main__":
    main()
