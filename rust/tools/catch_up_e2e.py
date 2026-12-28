"""Catch up (ADR-144) end to end with the real app and invented people: conversations read by rules when the page
opens, who the owner is asked first, what they promised and were promised, ticking off and Undo, a line's moment
played, something written down, someone never brought up, Merge people keeping it all, the built-in `catch-up`
workflow over one recording, and the page at a desktop's and a phone's size, with screenshots.

    PARITY_FIXTURES=~/scratch/fixtures python3 rust/tools/catch_up_e2e.py   # KEEP=1 keeps the screenshots

Needs the release binary (with the web app built) and Playwright. No AI model is used or set up.
"""

import datetime
import math
import os
import shutil
import sqlite3
import struct
import subprocess
import sys
import urllib.parse
import wave
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("CATCH_UP_E2E_WORK") or base.FIXTURES / "catch-up-e2e")
check, until = base.check, base.until
NOW = datetime.datetime.now(datetime.timezone.utc).replace(hour=11, minute=0, second=0, microsecond=0)


def ahead(days):
    """A day as people say it: "the 5th"."""
    return (NOW + datetime.timedelta(days=days)).strftime("%-d %B")


# (days ago, title, lines); everyone here is made up
TALKS = [
    (3, "Tea with Maya", [
        ("Alex", "It was so good to see everyone on Sunday."),
        ("Maya", "It was. My daughter's driving test is on " + ahead(-1) + ", she is so nervous."),
        ("Alex", "She'll be fine. I'll send you the photos from Sunday tomorrow."),
        ("Maya", "Lovely. And I'll bring your drill back next week."),
        ("Maya", "Oh, could you send me the plumber's number?"),
        ("Alex", "Sure, no problem."),
    ]),
    (6, "Call with Daniel", [
        ("Daniel", "I have an interview at the hospital on " + ahead(4) + "."),
        ("Alex", "That's brilliant. How are you feeling about it?"),
        ("Daniel", "Good, I think. My mum is in hospital again though."),
        ("Alex", "I'm sorry to hear that."),
    ]),
    (9, "Standup with Priya", [
        ("Priya", "I'll share the budget with you by the end of the week."),
        ("Alex", "Great, thank you."),
    ]),
    (12, "Omar at the garage", [
        ("Omar", "Main kal tumhe tasveerein bhej dunga."),
        ("Alex", "Shukriya Omar."),
    ]),
    (5, "Lunch, Priya and Omar", [
        ("Priya", "I'll send you the invoice tomorrow."),
        ("Omar", "Thanks."),
    ]),
] + [(d, "Sunday call with Grandad", [("Grandad", "Hello, how is the garden?"), ("Alex", "Growing. How are you keeping?")])
     for d in (90, 83, 76, 69, 62, 55)]


def sound(path, seconds):
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(8000)
        w.writeframes(b"".join(struct.pack("<h", int(2000 * math.sin(k / 5))) for k in range(8000 * seconds)))


def print_of(who):
    """A made-up voiceprint, the same each time for the same name."""
    v = [math.sin(sum(map(ord, who)) * (k + 1)) for k in range(16)]
    n = math.sqrt(sum(x * x for x in v))
    return struct.pack("<16f", *(x / n for x in v))


def add_talk(con, media, mid, days, title, lines):
    at = (NOW - datetime.timedelta(days=days)).timestamp()
    path = media / f"talk-{mid}.wav"
    sound(path, len(lines) * 5)
    con.execute("INSERT INTO media(id, path, name, dir, ext, title, duration, dated, first_seen) VALUES (?, ?, ?, ?, 'wav', ?, ?, ?, ?)",
                (mid, str(path), path.name, str(media), title, len(lines) * 5.0, at, at))
    for k, (who, text) in enumerate(lines):
        con.execute("INSERT OR IGNORE INTO voices(name, auto, centroid, model) VALUES (?, 0, ?, 'e2e')", (who, print_of(who)))
        con.execute("INSERT OR IGNORE INTO speakers(media_id, label, seconds, turns, centroid, model, voice_id) VALUES (?, ?, 5, 1, ?, 'e2e', "
                    "(SELECT id FROM voices WHERE name = ?))", (mid, f"S-{who}", print_of(who), who))
        con.execute("INSERT INTO segments(media_id, idx, t0, t1, speaker, language, text) VALUES (?, ?, ?, ?, ?, 'en', ?)",
                    (mid, k, k * 5.0, k * 5.0 + 4.5, f"S-{who}", text))


def person(app, name):
    return app.api("GET", "/api/catch-up/person/" + urllib.parse.quote(name))[1]


def texts(items):
    return [i["text"] for i in items]


def the_page(app, env, work):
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
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server", "--autoplay-policy=no-user-gesture-required"])
            page = b.new_page(viewport={"width": 1440, "height": 1000}, device_scale_factor=2)
            errors, asked = [], []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.on("request", lambda r: asked.append(r.url))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            page.goto(f"{site}/catch-up", wait_until="networkidle")
            page.get_by_role("heading", name="Which one is you?").wait_for(timeout=30000)
            page.screenshot(path=str(work / "1-which-one-is-you.png"))
            page.get_by_role("button", name="Alex", exact=True).click()
            page.get_by_role("heading", name="You said you would").first.wait_for(timeout=30000)
            until("the conversations are read", lambda: app.api("GET", "/api/catch-up")[1]["waiting"], lambda n: n == 0, 30)
            page.goto(f"{site}/catch-up", wait_until="networkidle")
            page.get_by_text("Send Maya the photos from Sunday").first.wait_for(timeout=30000)
            page.keyboard.press("Escape")
            page.wait_for_timeout(500)
            page.screenshot(path=str(work / "2-catch-up.png"))
            body = page.locator("body").inner_text()
            check("It’s been a while" in body and "Grandad" in body, "someone not talked to for longer than usual comes up")
            # play the moment
            page.get_by_role("button", name="Play where it was said").first.click()
            page.wait_for_timeout(1500)
            check(any("/media/" in u or "/audio" in u for u in asked), "pressing play plays the recording")
            page.screenshot(path=str(work / "3-playing.png"))
            # tick and undo
            page.get_by_role("button", name="Done: Send Maya the photos from Sunday").click()
            page.get_by_text("Marked as done.").wait_for(timeout=10000)
            check("Send Maya the photos from Sunday" not in texts(person(app, "Maya")["mine"]), "ticking it marks it done")
            page.get_by_role("button", name="Undo").click()
            until("it's back", lambda: texts(person(app, "Maya")["mine"]), lambda t: "Send Maya the photos from Sunday" in t, 10)
            check("Send Maya the photos from Sunday" in texts(person(app, "Maya")["mine"]), "Undo puts it back")
            # write one down
            page.get_by_role("button", name="Add something yourself").click()
            page.get_by_role("textbox", name="What").fill("Lend them the tent")
            page.get_by_role("button", name="Add", exact=True).click()
            until("it's saved", lambda: texts(person(app, "Maya")["mine"]), lambda t: "Lend them the tent" in t, 10)
            check("Lend them the tent" in texts(person(app, "Maya")["mine"]), "a promise written by hand is kept")
            page.goto(f"{site}/catch-up/Daniel", wait_until="networkidle")
            page.get_by_text("How is their mother now?").first.wait_for(timeout=30000)
            page.screenshot(path=str(work / "4-daniel.png"))
            page.goto(f"{site}/people/Maya", wait_until="networkidle")
            page.get_by_role("region", name="Catch up with Maya").wait_for(timeout=30000)
            page.screenshot(path=str(work / "5-person-page.png"))
            phone = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=3, is_mobile=True, has_touch=True,
                                  storage_state=page.context.storage_state())
            q = phone.new_page()
            q.on("pageerror", lambda e: errors.append(str(e)))
            q.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            q.goto(f"{site}/catch-up", wait_until="networkidle")
            q.get_by_role("button", name="Maya").wait_for(timeout=30000)
            q.screenshot(path=str(work / "6-phone-list.png"))
            q.get_by_role("button", name="Maya").click()
            q.get_by_text("Send Maya the photos from Sunday").last.wait_for(timeout=30000)
            q.wait_for_timeout(800)
            q.screenshot(path=str(work / "7-phone-maya.png"))
            wide = q.evaluate("document.documentElement.scrollWidth - document.documentElement.clientWidth")
            check(wide <= 0, f"nothing runs off the side of a phone ({wide})")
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
    con = sqlite3.connect(home / "pytts.db")
    with con:
        # only the invented people here: the fixture's own are for other tests
        con.execute("DELETE FROM media")
        con.execute("DELETE FROM speakers")
        con.execute("DELETE FROM segments")
        for t in ("kg_evidence", "kg_relations", "kg_aliases", "kg_entities", "voices"):
            con.execute(f"DELETE FROM {t}")
        for n, (days, title, lines) in enumerate(TALKS):
            add_talk(con, base.WORK / "media", 101 + n, days, title, lines)
    con.close()
    app = base.App(env, home)
    app.start()
    try:
        the_page(app, env, base.WORK)
        maya, daniel, omar, priya = (person(app, n) for n in ("Maya", "Daniel", "Omar", "Priya"))
        check(texts(maya["mine"]) == ["Send Maya the photos from Sunday", "Lend them the tent", "Send Maya the plumber's number"], f"what you promised Maya ({texts(maya['mine'])})")
        check(texts(maya["theirs"]) == ["Bring your drill back"], f"what Maya promised ({texts(maya['theirs'])})")
        check(texts(maya["news"]) == ["How did their daughter’s driving test go?"], f"what to ask Maya ({texts(maya['news'])})")
        check(set(texts(daniel["news"])) == {"Their interview is coming up", "How is their mother now?"}, f"what to ask Daniel ({texts(daniel['news'])})")
        check(texts(priya["theirs"]) == ["Share the budget with you"], f"only what was promised to the owner ({texts(priya['theirs'])})")
        check(texts(omar["theirs"]) == ["Main kal tumhe tasveerein bhej dunga"], f"a promise in Roman Urdu ({texts(omar['theirs'])})")
        who = {p["name"]: p["why"] for p in app.api("GET", "/api/catch-up")[1]["people"]}
        check(who == {"Maya": "keep", "Daniel": "ask", "Grandad": "while", "Omar": "owed", "Priya": "owed"}, f"why each comes up ({who})")
        app.api("PUT", "/api/catch-up/person/Grandad", {"every": 0})
        who = {p["name"]: p["why"] for p in app.api("GET", "/api/catch-up")[1]["people"]}
        check(who["Grandad"] is None, "someone never to be brought up isn't")

        # the workflow reads a recording by itself or by hand
        st, flow = app.api("GET", "/api/flows/catch-up")
        check(st == 200 and "media.transcribed" in str(flow), f"the catch-up workflow is there ({st})")

        # the same person twice: everything goes with them, and comes back
        con = sqlite3.connect(home / "pytts.db")
        with con:
            add_talk(con, base.WORK / "media", 201, 1, "Maya B at the shop", [("Maya B", "I'll call you on Friday."), ("Alex", "Do.")])
        con.close()
        app.api("POST", "/api/catch-up/read", {"wait": True})
        app.api("POST", "/api/catch-up/items", {"person": "Maya B", "kind": "note", "text": "Allergic to nuts"})
        st, _ = app.api("POST", "/api/people/merge", {"into": "Maya", "names": ["Maya B"]})
        maya = person(app, "Maya")
        check(st == 200 and texts(maya["notes"]) == ["Allergic to nuts"] and len(maya["theirs"]) == 2, f"Merge people brings it along ({st} {texts(maya['notes'])} {texts(maya['theirs'])})")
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
