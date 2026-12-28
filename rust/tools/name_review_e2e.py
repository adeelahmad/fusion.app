"""The name review (ADR-096) on the real binary and the web app, with before and after screenshots.

On a copy of the HTTP fixture (invented people Hina, Ali, Sara; never real data), Sara's page is given the junk older
builds left on the owner's pages: everyday Roman Urdu and Punjabi words as people (Hoon, Dekhi, Kaha, Bahar, Ghar) and
places (zara, dete, Bade, jao, Office, AIR...) beside real places (Karachi, Pakistan, Dubai, Thailand) and a misspelt
one (Karchi). A stand-in chat model on 127.0.0.1 answers the review's batches. Checked:
- before: Sara's People and Places cards show the junk (screenshot 1);
- the ⋯ beside a place offers Not a place and It's a ... (2); Not a place hides it, Undo brings it back;
- Clean up names shows what's waiting (3); Clean up now hides the everyday words for free, asks the model about the
  rest in one batch, keeps the real places, merges Karchi into Karachi, makes "Fusion app" a project (4, 5);
- a second Clean up now asks the model nothing (each name once), and the API reports the same.

    TMPDIR=$HOME/scratch/tmp ~/scratch/venv/bin/python -I rust/tools/name_review_e2e.py

Needs Python Playwright and Chromium (/opt/pw-browsers/chromium). Screenshots in its work folder (NAME_REVIEW_WORK,
else PARITY_FIXTURES/name-review-e2e), removed at the end unless KEEP=1."""
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("NAME_REVIEW_WORK") or base.FIXTURES / "name-review-e2e")
check, until = base.check, base.until

PEOPLE = {"Hoon": 6, "Dekhi": 5, "Kaha": 5, "Bahar": 4, "Ghar": 4}
PLACES = {"zara": 59, "dete": 53, "Bade": 47, "jao": 38, "Karachi": 22, "Pakistan": 21, "naila": 20, "saam": 17,
          "sare": 16, "Office": 13, "sabah": 12, "Dubai": 10, "baar": 9, "AIR": 9, "tumara": 9, "chale": 9, "atna": 8,
          "Bala": 8, "pati": 7, "Banda": 6, "Baise": 5, "bataan": 5, "Thailand": 5, "Karchi": 4}
OTHER = {"Fusion app": 3}
REAL = {"Karachi": "Location", "Pakistan": "Location", "Dubai": "Location", "Thailand": "Location"}
JUNK = (set(PLACES) | set(PEOPLE)) - set(REAL) - {"Karchi"}
ASKED = []


class Model(BaseHTTPRequestHandler):
    """A stand-in chat model for the review: real places stay, Karchi is Karachi, Fusion app is a project, the rest
    aren't names; duplicate pairs are never the same."""

    def log_message(self, *a):
        pass

    def do_GET(self):
        self.answer({"data": [{"id": "stand-in"}]})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
        text = "\n".join(str(m.get("content", "")) for m in body.get("messages", []))
        ASKED.append(text)
        if "Pairs:" in text:
            out = {"pairs": [{"n": int(n), "same": False} for n in re.findall(r"^(\d+)\. ", text, re.M)]}
        else:
            items = []
            part = text.split("Names to check:", 1)[-1]
            for n, name in re.findall(r"^(\d+)\. (.+?) \(", part, re.M):
                if name in REAL:
                    items.append({"n": int(n), "entity": True, "type": REAL[name], "name": name, "same_as": None})
                elif name == "Karchi":
                    items.append({"n": int(n), "entity": True, "type": "Location", "name": "Karachi", "same_as": None})
                elif name == "Fusion app":
                    items.append({"n": int(n), "entity": True, "type": "Project", "name": "Fusion app", "same_as": None})
                elif name in JUNK:
                    items.append({"n": int(n), "entity": False})
                else:  # the fixture's own names (Lahore, Party, Khan...) are names
                    items.append({"n": int(n), "entity": True})
            out = {"names": items}
        self.answer({"id": "x", "object": "chat.completion", "model": body.get("model", "stand-in"),
                     "choices": [{"index": 0, "finish_reason": "stop",
                                  "message": {"role": "assistant", "content": "```json\n" + json.dumps(out) + "\n```"}}],
                     "usage": {"prompt_tokens": 100, "completion_tokens": 50}})

    def answer(self, d):
        b = json.dumps(d).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)


def key(name):
    return re.sub(r"[\W_]+", " ", name.casefold()).strip()


def add_junk(home):
    """Junk as older builds left it, on Sara's lines of the fixture's first recording (origin llm: a rebuild keeps it)."""
    con = sqlite3.connect(home / "pytts.db")
    with con:
        sara = con.execute("SELECT id FROM kg_entities WHERE voice_id = (SELECT id FROM voices WHERE name = 'Sara')").fetchone()[0]
        lines = [r for r in con.execute(
            "SELECT s.media_id, s.idx, s.speaker FROM segments s JOIN speakers sp ON sp.media_id = s.media_id AND "
            "sp.label = s.speaker JOIN voices v ON v.id = sp.voice_id WHERE v.name = 'Sara' ORDER BY s.media_id, s.idx")]
        assert lines, "Sara speaks in the fixture"

        def entity(name, typ, origin):
            row = con.execute("SELECT id FROM kg_entities WHERE key = ?", (key(name),)).fetchone()
            if row:
                return row[0]
            return con.execute("INSERT INTO kg_entities(name, type, key, origin, created, updated) VALUES (?, ?, ?, ?, 0, 0)",
                               (name, typ, key(name), origin)).lastrowid

        def said(eid, n, name):
            for k in range(n):
                mid, idx, spk = lines[k % len(lines)]
                con.execute("INSERT INTO kg_evidence(media_id, entity_id, idx, quote, speaker, origin, how, created) "
                            "VALUES (?, ?, ?, ?, ?, 'llm', 'mention', 0)", (mid, eid, idx, f"Haan {name} ki baat ho rahi thi", spk))

        for name, n in PLACES.items():
            said(entity(name, "Location", "dbpedia" if name.islower() else "rules"), n, name)
        for name, n in OTHER.items():
            said(entity(name, "Other", "rules"), n, name)
        for name, n in PEOPLE.items():
            eid = entity(name, "Person", "rules")
            said(eid, 2, name)
            rid = con.execute("INSERT INTO kg_relations(src, dst, type, origin, created, updated) VALUES (?, ?, "
                              "'mentioned with', 'rules', 0, 0)", (sara, eid)).lastrowid
            for k in range(n):
                mid, idx, spk = lines[k % len(lines)]
                con.execute("INSERT INTO kg_evidence(media_id, relation_id, idx, quote, speaker, origin, how, created) "
                            "VALUES (?, ?, ?, ?, ?, 'llm', 'together', 0)", (mid, rid, idx, f"{name} Sara ne kaha", spk))
        # the review waits until the first screenshot
        con.execute("INSERT OR REPLACE INTO kg_meta(key, value) VALUES ('review_auto', '0')")
    con.close()


def names(app, nid):
    st, d = app.api("GET", f"/api/graph/node/{nid}/dossier?per=1&qper=1")
    check(st == 200, f"Sara's dossier answers ({st})")
    return [p["name"] for p in d["people"]], [p["name"] for p in d["places"]]


def browser(app, env, work, vid):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(work), stdout=open(work / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium",
                               "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)
    shots = work / "shots"
    shots.mkdir(exist_ok=True)
    try:
        def answers():
            try:
                return base.http("GET", site + "/")[0]
            except OSError:
                return None
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1440, "height": 1100}, device_scale_factor=2)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            page.evaluate("localStorage.setItem('fu-pages-advanced', '0')")
            page.goto(f"{site}/people/Sara")
            rail = page.get_by_role("complementary", name="About Sara")
            rail.wait_for(timeout=30000)
            places = rail.get_by_role("region", name="Places")
            people = rail.get_by_role("region", name="People")
            places.wait_for(timeout=15000)
            check(places.get_by_text("zara", exact=False).count() >= 1, "before: Places lists zara")
            check(people.get_by_text("Hoon").count() >= 1, "before: People lists Hoon")
            page.wait_for_timeout(800)
            page.screenshot(path=str(shots / "1-before.png"))
            rail.screenshot(path=str(shots / "1-before-cards.png"))

            # ⋯ beside a place: Not a place, with Undo
            chip = places.locator(".th-chipwrap", has_text="Office").first
            chip.hover()
            chip.get_by_role("button", name="Fix Office").click()
            menu = page.get_by_role("menu")
            menu.wait_for(timeout=5000)
            check(menu.get_by_role("menuitem", name=re.compile("Not a place")).count() == 1, "⋯ offers Not a place")
            check(menu.get_by_role("menuitem", name=re.compile("It’s an organisation")).count() == 1, "and It's an organisation")
            page.screenshot(path=str(shots / "2-fix-menu.png"))
            menu.get_by_role("menuitem", name=re.compile("Not a place")).click()
            toast = page.get_by_text("Office is hidden")
            toast.wait_for(timeout=10000)
            check(True, "Not a place hides it, saying so")
            until("Office gone from Places", lambda: places.get_by_text("Office").count(), lambda n: n == 0, 10)
            check(places.get_by_text("Office").count() == 0, "Office left the Places card")
            page.get_by_role("button", name="Undo").first.click()
            until("Office back", lambda: places.get_by_text("Office").count(), lambda n: n >= 1, 10)
            check(places.get_by_text("Office").count() >= 1, "Undo brings Office back")

            # Clean up names
            page.get_by_role("button", name=re.compile(r"^Clean up names")).click()
            pop = page.get_by_role("region", name="Clean up names")
            pop.wait_for(timeout=10000)
            page.wait_for_timeout(500)
            check(pop.get_by_text(re.compile(r"\d+ waiting")).count() == 1, "it says how many names are waiting")
            pop.get_by_role("switch", name=re.compile("Clean up on its own")).click(force=True)
            until("the review runs on its own again", lambda: app.api("GET", "/api/graph/review")[1]["auto"], bool, 10)
            check(app.api("GET", "/api/graph/review")[1]["auto"], "the switch turns the review on its own back on")
            page.screenshot(path=str(shots / "3-clean-up.png"))
            asked = len(ASKED)
            pop.get_by_role("button", name="Clean up now").click()
            page.get_by_text(re.compile(r"Hid \d+ words")).wait_for(timeout=60000)
            check(len(ASKED) > asked, f"the model was asked in batches ({len(ASKED) - asked} calls)")
            page.wait_for_timeout(1000)
            page.screenshot(path=str(shots / "4-decisions.png"))
            page.keyboard.press("Escape")
            page.wait_for_timeout(1500)
            check(places.get_by_text("zara").count() == 0 and people.get_by_text("Hoon").count() == 0,
                  "after: zara and Hoon are gone")
            for real in [*REAL, "Lahore"]:
                check(places.get_by_text(real).count() >= 1, f"after: {real} stays")
            conns = rail.get_by_role("region", name="Connections")
            check(conns.get_by_text("Hoon").count() == 0, "after: Connections don't list hidden names")
            page.screenshot(path=str(shots / "5-after.png"))
            rail.screenshot(path=str(shots / "5-after-cards.png"))
            check(not errors, f"no errors on the page ({errors[:4]})")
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
    add_junk(home)
    srv = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    app = base.App(env, home)
    app.start()
    try:
        st, _ = app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_model": "stand-in", "ai_retries": 0,
                                                  "ai_base_url": f"http://127.0.0.1:{srv.server_address[1]}/v1"})
        check(st == 200, f"the AI settings saved ({st})")
        st, r = app.api("GET", "/api/graph/review")
        check(st == 200 and r["pending"] >= len(PLACES), f"the junk waits for review ({st} {r and r.get('pending')})")
        vid = sqlite3.connect(home / "pytts.db").execute("SELECT id FROM voices WHERE name = 'Sara'").fetchone()[0]
        browser(app, env, base.WORK, vid)
        people, places = names(app, f"v{vid}")
        check(not {"Hoon", "Dekhi", "Kaha", "Bahar", "Ghar"} & set(people), f"API: no junk people ({people})")
        check(set(REAL) <= set(places) and "Karchi" not in places, f"API: real places stay, Karchi merged ({places})")
        check(not {"zara", "dete", "jao", "AIR", "Bade"} & set(places), f"API: no junk places ({places})")
        st, r = app.api("GET", "/api/graph/review")
        check(r["pending"] == 0 and r["dropped"] >= 20, f"API: nothing waits, junk hidden ({r['pending']}, {r['dropped']})")
        con = sqlite3.connect(home / "pytts.db")
        typ = con.execute("SELECT type FROM kg_entities WHERE name = 'Fusion app'").fetchone()
        check(typ and typ[0] == "Project", f"Fusion app is a project ({typ})")
        con.close()
        asked = len(ASKED)
        st, j = app.api("POST", "/api/graph/review", {})
        until("the second clean-up ends", lambda: app.api("GET", f"/api/jobs/{j['job']}")[1].get("status"),
              lambda s: s != "running", 30)
        names_asked = [a for a in ASKED[asked:] if "Names to check:" in a]
        check(not names_asked, f"a second clean-up asks about no name again ({len(names_asked)})")
        st, j = app.api("POST", "/api/graph/entities/999999/fix", {"type": "Location"})
        check(st >= 400, f"fixing a name that isn't there is refused ({st})")
    finally:
        app.stop()
        srv.shutdown()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
