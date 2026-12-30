"""Contacts (ADR-203) end to end with the real app, in a browser, with invented people: a phone's file dropped on the page
and taken back, one written down by hand, found, changed, labelled, written to from Email, deleted and put back, two that
are one person joined and parted, someone Fusion already knows given a number on their own page, and out again as vCard;
and an address book on a real server (Radicale) connected, changed on both sides, turned off and on, and disconnected.

    PARITY_FIXTURES=~/scratch/fixtures python3 rust/tools/contacts_e2e.py   # KEEP=1 keeps the screenshots

Needs the release binary (with the web app built), Playwright, and Radicale (`pip install radicale`).
"""

import json
import os
import shutil
import sqlite3
import subprocess
import sys
import time
import urllib.parse
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402
import dav_servers as dav  # noqa: E402
from catch_up_e2e import print_of  # noqa: E402
from papers_e2e import Hand  # noqa: E402

base.WORK = Path(os.environ.get("CONTACTS_E2E_WORK") or base.FIXTURES / "contacts-e2e")
base.RUST = Path(os.environ.get("FUSION_BIN") or base.RUST)
check = base.check


def until(what, get, ok, seconds=120, every=0.5):
    """Waited for, and a check of its own: one that never comes fails."""
    last = base.until(what, get, ok, seconds, every)
    check(ok(last), what)
    return last

DOT = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg=="
PHONE = "\r\n".join([
    "BEGIN:VCARD", "VERSION:3.0", "N:Rivers;Omar;;;", "FN:Omar Rivers", "ORG:Tide Co;", "TITLE:Baker",
    "item1.TEL;type=pref:+61 400 000 001", "item1.X-ABLabel:Boat", "TEL;type=CELL;type=VOICE:0400 000 002",
    "EMAIL;type=INTERNET;type=HOME;type=pref:omar@home.example", "ADR;type=HOME:;;1 Pier Rd;Newport;VIC;3015;Australia",
    "BDAY;X-APPLE-OMIT-YEAR=1604:1604-04-03", "NOTE:Likes tea", "PHOTO;ENCODING=b;TYPE=PNG:" + DOT, "CATEGORIES:Friends", "END:VCARD",
    "BEGIN:VCARD", "VERSION:3.0", "N:Moss;Lena;;;", "FN:Lena Moss", "EMAIL;type=INTERNET:lena@moss.example", "END:VCARD",
    "BEGIN:VCARD", "VERSION:3.0", "N:Moss;Len;;;", "FN:Len Moss", "TEL:0300 000 009", "EMAIL;type=INTERNET:LENA@moss.example", "END:VCARD",
    "BEGIN:VCARD", "VERSION:3.0", "N:;;;;", "FN:Moss Bakery", "ORG:Moss Bakery;", "X-ABShowAs:COMPANY", "TEL;type=WORK:0300 000 001", "END:VCARD", ""])


def contacts(app, **q):
    return app.api("GET", "/api/contacts" + ("?" + urllib.parse.urlencode(q) if q else ""))[1]


def names(app, **q):
    return [c["name"] for c in contacts(app, **q)["items"]]


def readable(page, where):
    wide = page.evaluate("document.documentElement.scrollWidth - window.innerWidth")
    check(wide <= 0, f"nothing runs off the side on {where} ({wide})")


def on_server(url):
    """Every card in the server's address book, by its href."""
    said = dav.ask("REPORT", f"{url}/{dav.USER}/people/", '<?xml version="1.0"?><C:addressbook-query xmlns="DAV:" xmlns:C="urn:ietf:params:xml:ns:carddav"><prop><C:address-data/></prop></C:addressbook-query>', Depth="1", Content_Type="application/xml")[2]
    return said.replace("&#13;", "")


def an_address_book(app, page, phone, site, url, shot):
    """The person's phone and Fusion, through a server in between."""
    box = page.get_by_role("dialog")
    look = lambda: page.get_by_role("button", name="Look for changes now").click()  # noqa: E731
    card = lambda uid, name, tel: "\r\n".join(["BEGIN:VCARD", "VERSION:3.0", f"UID:{uid}", f"FN:{name}", f"N:{name.split()[-1]};{name.split()[0]};;;", f"TEL;TYPE=CELL:{tel}", "END:VCARD", ""])  # noqa: E731
    put = lambda uid, *a: dav.ask("PUT", f"{url}/{dav.USER}/people/{uid}.vcf", card(uid, *a), Content_Type="text/vcard")[0]  # noqa: E731
    check(put("pia", "Pia Lund", "0400 000 201") in (201, 204), "a contact on the phone")
    before = names(app)

    page.goto(f"{site}/contacts", wait_until="networkidle")
    page.get_by_role("link", name="Address books").click()
    page.get_by_text("None connected.").wait_for()
    shot(page, "20-no-address-book")
    page.get_by_role("button", name="Connect an address book").click()
    box.get_by_role("button", name="Another server").click()
    box.get_by_label("Email address or user name").fill(dav.USER)
    box.get_by_label("Password").fill("wrong")
    box.get_by_label("Its address").fill(url)
    box.get_by_role("button", name="Sign in", exact=True).click()
    box.get_by_role("alert").wait_for()
    check("password" in box.get_by_role("alert").inner_text().lower(), f"a wrong password is said ({box.get_by_role('alert').inner_text()!r})")
    shot(page, "21-connect")
    box.get_by_label("Password").fill(dav.PASSWORD)
    box.get_by_role("button", name="Sign in", exact=True).click()
    until("the phone's contact is in Fusion", lambda: names(app), lambda n: "Pia Lund" in n, 20)
    page.get_by_role("heading", name="People", exact=True).wait_for()
    page.get_by_text("New contacts go here").wait_for()
    check(sorted(names(app)) == sorted([*before, "Pia Lund"]), "beside those that were here")
    shot(page, "22-connected")
    readable(page, "/contacts/books")

    page.get_by_role("button", name="too", exact=False).last.click()
    text = until("Fusion's own go to the phone", lambda: on_server(url), lambda t: "Omar Rivers" in t, 30)
    check("x-ablabel:boat" in text.lower() and "Likes tea" in text, "with everything they say")

    put("pia", "Pia Lund", "0400 000 202")
    put("joe", "Joe Vale", "0400 000 203")
    look()
    until("a new one and a change on the phone come in", lambda: (names(app), json.dumps(contacts(app, q="Pia"))), lambda v: "Joe Vale" in v[0] and "202" in v[1], 20)
    ref = contacts(app, q="Pia")["items"][0]["ref"]
    page.goto(f"{site}/contacts/{ref}", wait_until="networkidle")
    about = page.get_by_role("complementary")
    about.get_by_role("button", name="Change", exact=True).click()
    box.get_by_label("Job", exact=True).fill("Sailor")
    box.get_by_role("button", name="Save").click()
    until("a change here goes to the phone", lambda: on_server(url), lambda t: "TITLE:Sailor" in t, 30)
    about.get_by_role("button", name="Delete", exact=True).click()
    until("one deleted here is gone there", lambda: on_server(url), lambda t: "Pia Lund" not in t, 30)

    page.goto(f"{site}/contacts/books", wait_until="networkidle")
    page.get_by_role("button", name="Turn off People").click()
    until("turned off, its contacts are out of Fusion", lambda: names(app), lambda n: "Joe Vale" not in n, 20)
    check("Joe Vale" in on_server(url), "and still on the server")
    page.get_by_role("button", name="Turn on People").click()
    until("turned on, they're back", lambda: names(app), lambda n: "Joe Vale" in n and "Omar Rivers" in n, 30)

    phone.goto(f"{site}/contacts/books", wait_until="networkidle")
    shot(phone, "23-phone-address-books")
    readable(phone, "/contacts/books on a phone")
    phone.get_by_role("button", name="Connect an address book").click()
    phone.get_by_role("dialog").get_by_role("button", name="iCloud").click()
    phone.wait_for_timeout(400)
    shot(phone, "24-phone-connect")

    have = sorted(names(app))
    page.get_by_role("button", name="Disconnect").click()
    shot(page, "25-disconnect")
    box.get_by_role("button", name="Keep them").click()
    page.get_by_text("None connected.").wait_for()
    check(sorted(names(app)) == have and "Joe Vale" in on_server(url), "disconnected: they stay in Fusion, and on the server")


def the_pages(app, env, work):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(work), stdout=open(work / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"

    def up():
        try:
            return base.http("GET", site + "/", raw=True)[0]
        except OSError:
            return 0
    until("the pages", up, lambda s: s == 200, 30)
    chrome = next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium",
                               "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)
    shots = work / "shots"
    shots.mkdir(exist_ok=True)
    phone = work / "contacts.vcf"
    phone.write_bytes(PHONE.encode())
    try:
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome)
            context = b.new_context(viewport={"width": 1440, "height": 1000}, device_scale_factor=2, accept_downloads=True)
            page = context.new_page()
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            shot = lambda q, n: q.screenshot(path=str(shots / f"{n}.png"))  # noqa: E731
            box = lambda: page.get_by_role("dialog")  # noqa: E731
            hand = Hand(page)

            page.set_default_timeout(10000)
            try:
                page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
                page.goto(f"{site}/contacts", wait_until="networkidle")
                page.get_by_text("No contacts yet").wait_for()
                shot(page, "01-empty")
                hand.drop(page.locator(".fu-droppage"), phone)
                page.get_by_text("4 contacts added.").wait_for()
                check(names(app) == ["Len Moss", "Lena Moss", "Moss Bakery", "Omar Rivers"], f"a phone's file, dropped ({names(app)})")
                page.get_by_role("button", name="Undo").first.click()
                until("Undo takes them all out", lambda: names(app), lambda n: n == [], 10)
                check(contacts(app)["deleted"] == 0 and names(app) == [], "Undo takes the file out, and nothing is left as deleted")
                hand.drop(page.locator(".fu-droppage"), phone)
                until("dropped again", lambda: len(names(app)), lambda n: n == 4, 10)
                hand.drop(page.locator(".fu-droppage"), phone)
                page.get_by_text("Nothing new in there.").wait_for()
                check(len(names(app)) == 4, "the same file twice adds nobody")

                # found by a name, a number written another way, a street
                page.goto(f"{site}/contacts", wait_until="networkidle")
                for q, who in (("omar", "Omar Rivers"), ("+61 400 000 002", "Omar Rivers"), ("pier rd", "Omar Rivers"), ("bakery", "Moss Bakery")):
                    page.get_by_role("searchbox", name="Find a contact").fill(q)
                    until(f"“{q}” finds {who}", lambda: page.locator(".fu-row h3").all_inner_texts(), lambda t, w=who: t == [w], 10)
                page.get_by_role("searchbox", name="Find a contact").fill("")
                page.get_by_role("button", name="Omar Rivers", exact=True).click()
                card = page.get_by_role("complementary")
                for t in ("Boat", "+61 400 000 001", "omar@home.example", "1 Pier Rd, Newport, VIC, 3015, Australia", "Birthday: 3 April", "Likes tea"):
                    card.get_by_text(t, exact=True).first.wait_for()
                check(card.locator("img.fu-rowdisc").count() == 1, "with their photo")
                shot(page, "02-contacts")
                days = app.api("GET", "/api/dates")[1]["items"]
                check([(d["person"], d["day"], d["month"], d["year"]) for d in days] == [("Omar Rivers", 3, 4, None)], f"their birthday is in Birthdays ({days})")

                # changed
                card.get_by_role("button", name="Change", exact=True).click()
                box().get_by_label("Job", exact=True).fill("Pilot")
                box().get_by_role("button", name="+ Website").click()
                box().get_by_label("Website 1", exact=True).fill("omar.example")
                page.wait_for_timeout(400)
                shot(page, "03-form")
                box().get_by_role("button", name="Save").click()
                card.get_by_text("Pilot, Tide Co").wait_for()
                card.get_by_role("link", name="omar.example").wait_for()
                one = app.api("GET", "/api/contacts/" + contacts(app, q="omar")["items"][0]["ref"])[1]
                check(sorted(f["label"] for f in one["details"]["fields"] if f["kind"] == "phone") == ["Boat", "mobile"], "what wasn't changed is as it was")

                # someone new
                page.get_by_role("button", name="New contact").click()
                box().get_by_label("First name").fill("Ines")
                box().get_by_label("Last name").fill("Reed")
                box().get_by_label("Phone 1", exact=True).fill("0400 000 077")
                box().get_by_label("Labels").fill("Family")
                box().get_by_role("button", name="Create").click()
                page.get_by_text("Ines Reed is in your contacts.").wait_for()
                card.get_by_role("heading", name="Ines Reed").wait_for()
                page.goto(f"{site}/contacts?label=Family", wait_until="networkidle")
                check(page.locator(".fu-row h3").all_inner_texts() == ["Ines Reed"], "a label shows those who have it")

                # someone Fusion knows by voice, given a number on their page
                page.goto(f"{site}/people/Alex%20Rivers", wait_until="networkidle")
                part = page.get_by_role("region", name="How to reach Alex Rivers")
                part.get_by_role("button", name="Add a number or an address").click()
                box().get_by_label("Email 1", exact=True).fill("alex@home.example")
                box().get_by_role("button", name="Save").click()
                part.get_by_role("link", name="alex@home.example").wait_for()
                part.scroll_into_view_if_needed()
                shot(page, "04-person")
                people = [v["name"] for v in app.api("GET", "/api/voices")[1]["voices"]]
                check(people.count("Alex Rivers") == 1 and "Alex Rivers" in names(app), f"one person, not two ({people})")

                # what's typed in Email, in the search box and in @
                found = app.api("GET", "/api/mail/contacts?q=ome")[1]["people"] + app.api("GET", "/api/mail/contacts?q=omar")[1]["people"]
                check([(f["name"], f["address"]) for f in found] == [("Omar Rivers", "omar@home.example")], f"offered when writing an email ({found})")
                tops = lambda q: [(i["kind"], i["title"], i.get("detail")) for i in app.api("GET", "/api/spotlight?q=" + urllib.parse.quote(q))[1]["items"]]  # noqa: E731
                check(any(k == "person" and "0400 000 077" in (d or "") for k, _, d in tops("ines")), f"the search box says their number ({tops('ines')[:3]})")
                check(("contact", "Moss Bakery", "Contact") in tops("moss bak"), "and finds a company")
                check(any(k == "contact" and t == "Omar Rivers" for k, t, _ in tops("0400 000 002")), "and whose number it is")

                # two that are one
                page.goto(f"{site}/contacts", wait_until="networkidle")
                page.get_by_role("link", name="Two contacts look like one person").click()
                page.get_by_role("button", name="are two people").wait_for()
                shot(page, "05-same")
                page.get_by_role("button", name="Join them").or_(page.get_by_role("button", name="Join Len")).first.click()
                until("joined", lambda: [n for n in names(app) if "Moss" in n and "Bakery" not in n], lambda n: len(n) == 1, 15)
                kept = contacts(app, q="lena@moss.example")["items"][0]
                check(kept["phone"] == "0300 000 009", f"what both said is kept ({kept})")
                page.get_by_role("button", name="Undo").first.click()
                until("and Undo parts them", lambda: [n for n in names(app) if "Moss" in n], lambda n: len(n) == 3, 15)
                check(len(names(app)) == 6, "joined and parted, everyone is there")
                page.goto(f"{site}/contacts/same", wait_until="networkidle")
                page.get_by_role("button", name="are two people").click()
                page.get_by_text("No two contacts look alike.").wait_for()

                # several at once: a label, a file of them, deleted, put back
                page.goto(f"{site}/contacts", wait_until="networkidle")
                page.get_by_role("button", name="Pick several").click()
                page.get_by_role("checkbox", name="Pick Lena Moss").check()
                page.get_by_role("checkbox", name="Pick Moss Bakery").check()
                bar = page.get_by_role("group", name="2 contacts picked")
                bar.get_by_label("Label to add").fill("Cakes")
                bar.get_by_label("Label to add").press("Enter")
                until("labelled", lambda: names(app, label="Cakes"), lambda n: n == ["Lena Moss", "Moss Bakery"], 10)
                shot(page, "06-several")
                with page.expect_download() as d:
                    bar.get_by_role("button", name="Export").click()
                out = Path(d.value.path()).read_text()
                check(out.count("BEGIN:VCARD") == 2 and "FN:Moss Bakery" in out and d.value.suggested_filename == "contacts.vcf", "out as vCard")
                bar.get_by_role("button", name="Delete").click()
                until("deleted", lambda: names(app), lambda n: "Lena Moss" not in n, 10)
                check("Lena Moss" not in [v["name"] for v in app.api("GET", "/api/voices")[1]["voices"]], "a person who was only a contact goes with it")
                page.goto(f"{site}/contacts/deleted", wait_until="networkidle")
                shot(page, "07-deleted")
                page.get_by_role("button", name="Put Lena Moss back").click()
                page.get_by_role("button", name="Put Moss Bakery back").click()
                until("put back", lambda: names(app, label="Cakes"), lambda n: n == ["Lena Moss", "Moss Bakery"], 10)

                # written to: the address goes into a new email's To
                page.goto(f"{site}/contacts/{contacts(app, q='omar')['items'][0]['ref']}", wait_until="networkidle")
                check(card.get_by_role("link", name="Write").get_attribute("href") == "/inbox?to=omar%40home.example", "Write opens a new email to them")

                hall = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=2, has_touch=True, is_mobile=True)
                q = hall.new_page()
                q.on("pageerror", lambda e: errors.append(str(e)))
                q.goto(f"{site}/?token={app.token}", wait_until="networkidle")
                for n, path in (("08-phone-contacts", "/contacts"), ("09-phone-same", "/contacts/same"), ("10-phone-deleted", "/contacts/deleted")):
                    q.goto(site + path, wait_until="networkidle")
                    shot(q, n)
                    readable(q, path)
                q.goto(f"{site}/contacts", wait_until="networkidle")
                q.get_by_role("button", name="Omar Rivers", exact=True).click()
                q.get_by_role("dialog").get_by_text("Boat", exact=True).wait_for()
                q.wait_for_timeout(400)
                shot(q, "11-phone-contact")
                q.get_by_role("button", name="Change", exact=True).click()
                q.get_by_label("Phone 1", exact=True).wait_for()
                q.wait_for_timeout(400)
                shot(q, "12-phone-form")
                with dav.radicale(work / "radicale") as url:
                    an_address_book(app, page, q, site, url, shot)
                check(not errors, f"no page errors ({errors})")
            except Exception:
                print(f"page errors: {errors}")
                page.screenshot(path=str(shots / "broken.png"))
                raise
            b.close()
    finally:
        web.terminate()
        web.wait(timeout=30)


def many(app):
    """A lifetime's contacts: how long they take in and to list."""
    file = "".join(f"BEGIN:VCARD\r\nVERSION:3.0\r\nN:Foo{n};Bar{n};;;\r\nFN:Bar{n} Foo{n}\r\nTEL:0411{n:06d}\r\nEMAIL:bar{n}@example.com\r\nEND:VCARD\r\n" for n in range(2000))
    t = time.time()
    req = urllib.request.Request(f"http://127.0.0.1:{app.port}/api/contacts/import", data=file.encode(), method="POST", headers={**app.headers(), "Content-Type": "text/vcard"})
    with base.OPEN.open(req, timeout=300) as r:
        said = json.loads(r.read())
    took = time.time() - t
    check(said["added"] == 2000, f"2,000 contacts in {took:.1f} s")
    t = time.time()
    check(len(contacts(app, limit=200)["items"]) == 200, f"listed in {time.time() - t:.2f} s")
    check(took < 60, "in under a minute")


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    con = sqlite3.connect(home / "pytts.db")
    with con:
        for t in ("media", "speakers", "segments", "kg_evidence", "kg_relations", "kg_aliases", "kg_entities", "voices"):
            con.execute(f"DELETE FROM {t}")
        con.execute("INSERT INTO voices(name, auto, centroid, model) VALUES ('Alex Rivers', 0, ?, 'e2e')", (print_of("Alex"),))
    con.close()
    app = base.App(env, home)
    app.start()
    try:
        the_pages(app, env, base.WORK)
        many(app)
    finally:
        app.stop()
        if not os.environ.get("KEEP"):
            shutil.rmtree(base.WORK, ignore_errors=True)
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    for f in base.FAILS:
        print(f"  FAILED: {f}")
    sys.exit(1 if base.FAILS else 0)


if __name__ == "__main__":
    main()
