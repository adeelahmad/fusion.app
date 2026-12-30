"""The games (ADR-224) played in a real browser, on a copy of the fixture's home with invented finds: drawn pictures with
things and faces in them, voices nobody named, links between people and words transcription wasn't sure of.

- the page: a tile for each game that has something to ask, the person's own AI, the people it knows as houses;
- the AI is named and dressed, and it's kept;
- each of the five games is played with its own answers, on the keys and by hand, and what was answered is what the
  catalogue says after; Undo puts it back; two people on one screen, who have to agree;
- the AI's turn: only what the person leaves in is settled;
- on a computer and on a phone, light and dark, against WCAG 2.2 AA, with no error on the page.

No model and no network. After `npm --prefix web run build` and `cargo build --release` in rust/app, with playwright and
Pillow: SHOTS=... python3 -I rust/tools/games_e2e.py (about a minute). Its work is GAMES_E2E_WORK, else
PARITY_FIXTURES/games-e2e, removed at the end unless KEEP=1."""
import hashlib
import json
import math
import os
import re
import shutil
import sqlite3
import struct
import sys
import time
from pathlib import Path

from PIL import Image, ImageDraw

sys.path.insert(0, str(Path(__file__).resolve().parent))
import a11y_check  # noqa: E402
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
import gallery_e2e as gallery  # noqa: E402  (the web app beside it)
import sources_e2e as sources  # noqa: E402  (resources(), old())

base.WORK = Path(os.environ.get("GAMES_E2E_WORK") or base.FIXTURES / "games-e2e")
check, until = base.check, base.until
PEOPLE = ["Maya", "Tom", "Ruth", "Oscar", "Lena"]
THINGS = {"boat": 9, "kite": 6, "umbrella": 5}
INK = [(214, 72, 62), (52, 120, 200), (240, 176, 40), (70, 160, 110), (150, 90, 190), (230, 120, 60)]
SKIN = [(244, 206, 172), (222, 170, 130), (170, 116, 82), (120, 78, 54), (250, 222, 200)]


def thing(what, n):
    im = Image.new("RGB", (640, 480), (176 + n * 7 % 60, 214, 236))
    d = ImageDraw.Draw(im)
    d.rectangle([0, 300, 640, 480], fill=(60, 120 + n * 9 % 60, 170) if what == "boat" else (120, 170 + n * 5 % 40, 96))
    x, y, c = 120 + n * 53 % 360, 170 + n * 31 % 90, INK[n % len(INK)]
    if what == "boat":
        d.polygon([(x - 90, y + 110), (x + 110, y + 110), (x + 70, y + 170), (x - 50, y + 170)], fill=c)
        d.polygon([(x, y - 60), (x, y + 95), (x + 85, y + 95)], fill=(250, 250, 245))
        return im, [x - 90, y - 60, 200, 230]
    if what == "kite":
        d.polygon([(x, y - 110), (x + 65, y - 30), (x, y + 80), (x - 65, y - 30)], fill=c)
        d.line([(x, y + 80), (x + 40, y + 140), (x - 10, y + 210)], fill=(40, 40, 40), width=4)
        return im, [x - 65, y - 110, 130, 190]
    d.pieslice([x - 100, y - 80, x + 100, y + 120], 180, 360, fill=c)
    d.line([(x, y + 20), (x, y + 170)], fill=(50, 40, 40), width=8)
    return im, [x - 100, y - 80, 200, 250]


def face(who, n):
    im = Image.new("RGB", (360, 360), INK[(who + n) % len(INK)])
    d = ImageDraw.Draw(im)
    hair = [(40, 28, 22), (150, 90, 40), (210, 210, 205), (90, 40, 30), (230, 190, 90)][who]
    d.ellipse([70, 50, 290, 330], fill=hair)
    d.ellipse([90, 84, 270, 320], fill=SKIN[who])
    for x in (145, 215):
        d.ellipse([x - 12, 180, x + 12, 206], fill=(30, 26, 26))
    d.arc([140, 210 + n * 6 % 14, 220, 270], 20, 160, fill=(120, 40, 40), width=7)
    return im


def emb(who, off):
    v = [0.0] * 8
    v[who], v[(who + 1) % 8] = 1.0, off
    n = math.hypot(*v)
    return struct.pack("<8f", *(x / n for x in v))


def make_pictures(media):
    boxes = {}
    for what, k in THINGS.items():
        for n in range(k):
            im, (x, y, w, h) = thing(what, n)
            boxes[f"{what} {n + 1}"] = (what, [x / 640, y / 480, w / 640, h / 480])
            im.save(media / f"{what} {n + 1}.jpg", quality=88)
    for who, name in enumerate(PEOPLE[:3]):
        for n in range(5):
            face(who, n).save(media / f"face {who} {n}.jpg", quality=88)
    return boxes


def seed(home, by, boxes):
    """What the models would have found, put in as they write it."""
    db = sqlite3.connect(home / "pytts.db", timeout=30)
    now = time.time()
    ids = [r[0] for r in db.execute("SELECT id FROM voices WHERE COALESCE(auto, 0) = 0 ORDER BY id")]
    for i, name in zip(ids, PEOPLE):
        db.execute("UPDATE voices SET name = ? WHERE id = ?", (name, i))
    for name in PEOPLE[len(ids):]:
        db.execute("INSERT INTO voices(name) VALUES (?)", (name,))
    who = {n: i for i, n in db.execute("SELECT id, name FROM voices")}
    db.execute("DELETE FROM kg_evidence")
    db.execute("DELETE FROM kg_relations")
    db.execute("DELETE FROM kg_entities")
    for n, (stem, (what, box)) in enumerate(boxes.items()):
        # (one kite is really a boat)
        label = "kite" if stem == "boat 9" else what
        db.execute("INSERT INTO derivatives(resource_id, kind, key, producer, data, created) VALUES (?, 'objects', '', 'image.detect@2', ?, ?)",
                   (by[stem], json.dumps([{"label": label, "confidence": round(.55 + n * .02, 2), "box": box}]), now))
    memo = hashlib.sha256(b"games-e2e faces").hexdigest()  # (the derived store's layout: ab/ab<62 hex>/<name>)
    crops = home / "derived" / memo[:2] / memo
    crops.mkdir(parents=True, exist_ok=True)
    model = "sface-2021dec"  # (rust/images: the prints compared now)
    for p in range(3):
        for n in range(5):
            r = by[f"face {p} {n}"]
            shutil.copy(gallery_media / f"face {p} {n}.jpg", crops / f"{p}-{n}.jpg")
            d = db.execute("INSERT INTO derivatives(resource_id, kind, key, producer, mime, file, created) VALUES (?, 'face', 'face=000', 'image.faces@3', "
                           "'image/jpeg', ?, ?)", (r, f"{memo[:2]}/{memo}/{p}-{n}.jpg", now)).lastrowid
            good = json.dumps({"sharpness": 1.0, "frontal": 1.0, "size": 200, "score": .9})
            named = n == 0 and p < 2
            db.execute("INSERT INTO face_prints(resource_id, face, derivative_id, box, quality, model, emb, voice_id, how, grp, created, updated) "
                       "VALUES (?, 'face=000', ?, '[0.1,0.1,0.8,0.8]', ?, ?, ?, ?, ?, ?, ?, ?)",
                       (r, d, good, model, emb(p * 2, .2 * n), who[PEOPLE[p]] if named else None, "named" if named else None, 7 if p == 2 else None, now, now))
    thing_of = {}
    for name in PEOPLE:
        thing_of[name] = db.execute("INSERT INTO kg_entities(name, type, key, origin, voice_id, created, updated) VALUES (?, 'Person', ?, 'llm', ?, 1, 1)",
                                    (name, name.lower(), who[name])).lastrowid
    media, lines = zip(*db.execute("SELECT media_id, COUNT(*) FROM segments GROUP BY 1 ORDER BY 2 DESC LIMIT 2"))
    for i, (a, what, b) in enumerate((("Maya", "sister of", "Tom"), ("Ruth", "mother of", "Maya"), ("Oscar", "works with", "Lena"))):
        l = db.execute("INSERT INTO kg_relations(src, dst, type, origin, created, updated) VALUES (?, ?, ?, 'llm', 1, 1)",
                       (thing_of[a], thing_of[b], what)).lastrowid
        db.execute("INSERT INTO kg_evidence(media_id, relation_id, idx, t, quote, origin, how, created) VALUES (?, ?, ?, 1, ?, 'llm', 'said', 1)",
                   (media[0], l, i, f"{a} is the {what} {b}"))
    # (the table is made by the first recording transcribed: its own words, from where it's made)
    db.executescript(re.search(r"CREATE TABLE IF NOT EXISTS unsure_words.*?(?=\"#;)", (base.ROOT / "rust/reads/src/unsure.rs").read_text(), re.S)[0])
    db.execute("INSERT OR REPLACE INTO meta(key, value) VALUES (?, '1')", (re.search(r'KEY: &str = "(\w+)"', (base.ROOT / "rust/reads/src/unsure.rs").read_text())[1],))
    for i in range(3):
        db.execute("UPDATE segments SET text = ? WHERE media_id = ? AND idx = ?", (["We met on the queue by the harbour", "The queue was wet that day",
                   "I left my coat on the queue again"][i], media[0], i))
        db.execute("INSERT INTO unsure_words(media_id, word, before, after, p) VALUES (?, 'queue', 'the', ?, .4)", (media[0], ["by", "was", "again"][i]))
    db.commit()
    db.close()


gallery_media = base.WORK / "in"


class Play:
    """One browser window on the games."""

    def __init__(self, b, app, at, shots, name, **how):
        self.app, self.at, self.shots, self.name, self.bad = app, at, shots, name, []
        self.page = b.new_context(**how).new_page()
        self.page.set_default_timeout(8000)
        self.page.on("pageerror", lambda e: self.bad.append(str(e)))
        self.page.on("response", lambda r: self.bad.append(f"{r.status} {r.url}") if r.status >= 400 and r.status != 404 else None)
        self.page.on("console", lambda m: self.bad.append(m.text) if m.type == "error" and "404" not in m.text else None)
        self.page.goto(f"{at}/games?token={app.token}")
        self.page.get_by_role("heading", name="Games").first.wait_for(timeout=30000)
        self.page.wait_for_timeout(800)

    def shot(self, what):
        if self.shots:
            self.page.wait_for_timeout(500)
            self.page.screenshot(path=self.shots / f"games-{self.name}-{what}.png")

    def axe(self, what):
        got = [f"{v['id']}: {v['nodes'][0]['target']} {v['nodes'][0]['why']}" for v in a11y_check.axe_run(self.page)]
        check(not got, f"WCAG 2.2 AA, {self.name}: {what} {got[:3]}")

    def open(self, game):
        self.page.goto(f"{self.at}/games?play={game}")
        self.page.locator("dialog h2").first.wait_for(timeout=15000)
        self.page.wait_for_timeout(400)

    def answers(self):
        return self.app.api("GET", "/api/questions/answers?n=100")[1]["answers"]


def one(home, sql, *a):
    db = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True, timeout=30)
    try:
        return db.execute(sql, a).fetchone()
    finally:
        db.close()


def play(b, app, at, home, shots):
    p = Play(b, app, at, shots, "desktop", viewport={"width": 1280, "height": 860}, device_scale_factor=2)
    page = p.page
    p.shot("page")
    p.axe("the page")
    text = page.locator("main").inner_text()
    for name in ("Swipe", "Who’s that?", "Odd one out", "Connect", "Fix the line"):
        check(name in text, f"the page has {name}")

    page.goto(f"{at}/games?play=name")
    page.get_by_label("Its name").fill("Pip")
    page.get_by_role("button", name="Green").click()
    p.shot("name")
    p.axe("naming the AI")
    page.get_by_role("button", name="Save").click()
    ai = until("the AI's name", lambda: app.api("GET", "/api/your-ai")[1], lambda a: a["name"] == "Pip", 10)
    check(ai["name"] == "Pip" and ai["colour"] == "mint", "the AI is called Pip, in mint")

    for game, act in (("swipe", swipe), ("odd", odd), ("who", who), ("connect", connect), ("line", line)):
        p.open(game)
        p.shot(game)
        p.axe(game)
        before = len(p.answers())
        try:
            act(p, home)
        except Exception as e:  # (the other games are still played)
            check(False, f"{game}: {str(e)[:300]}")
        got = until(f"{game}'s answer", p.answers, lambda a, k=before: len(a) > k, 10)
        check(len(got) > before, f"{game}: the answer is kept ({got[0]['answer'] if got else ''} to {got[0]['question'] if got else ''})")
        p.shot(f"{game}-answered")
    for f in (two, round_, turn):
        try:
            f(p)
        except Exception as e:
            check(False, f"{f.__name__}: {str(e)[:300]}")
    check(not p.bad, f"no error on the page ({p.bad[:3]})")

    m = Play(b, app, at, shots, "phone", viewport={"width": 390, "height": 844}, device_scale_factor=2, has_touch=True, is_mobile=True, color_scheme="dark")
    m.shot("page")
    m.axe("the page, dark")
    for game in ("swipe", "who", "odd", "connect", "turn"):
        m.open(game)
        m.shot(game)
        m.axe(f"{game}, dark")
        over = m.page.evaluate("() => document.documentElement.scrollWidth - document.documentElement.clientWidth")
        check(over <= 1, f"{game} fits a phone ({over} too wide)")
    check(not m.bad, f"no error on a phone ({m.bad[:3]})")


def swipe(p, home):
    page = p.page
    first = page.locator("dialog h2").first.inner_text()
    # by hand: dragged to the right
    box = page.get_by_test_id("card").bounding_box()
    x, y = box["x"] + box["width"] / 2, box["y"] + box["height"] / 2
    page.mouse.move(x, y)
    page.mouse.down()
    page.mouse.move(x + 60, y, steps=4)
    p.shot("swipe-drag")
    page.mouse.move(x + 240, y, steps=6)
    page.mouse.up()
    got = until("a yes", p.answers, lambda a: a and a[0]["undone"] is None, 10)
    check(got and got[0]["answer"] == "yes" and got[0]["question"] == first, f"a card dragged right is a yes ({got[0] if got else None})")
    page.get_by_role("button", name="Undo").first.click()
    got = until("Undo", p.answers, lambda a: a[0]["undone"] is not None, 10)
    check(got[0]["undone"] is not None, "Undo takes it back")
    page.wait_for_timeout(600)
    page.keyboard.press("ArrowLeft")


def odd(p, home):
    page = p.page
    page.locator(".gm-grid button").nth(1).click()
    p.shot("odd-out")
    page.get_by_role("button", name="Leave out 1").click()


def who(p, home):
    page = p.page
    if page.locator(".gm-four button").count():
        page.keyboard.press("1")
    elif page.locator(".gm-two button").count():
        page.keyboard.press("1")
    else:
        page.get_by_label("Their name").fill("Nina")
        page.keyboard.press("Enter")


def connect(p, home):
    p.page.locator("[data-n][data-k]").first.click()
    p.shot("connect-picked")
    p.page.locator("[data-k=Enter]").click()


def line(p, home):
    page = p.page
    page.get_by_role("button", name="Another word").click()
    page.get_by_label("The word that was said").fill("quay")
    page.keyboard.press("Enter")
    n = until("the lines", lambda: one(home, "SELECT COUNT(*) FROM segments WHERE text LIKE '% quay%'")[0], lambda n: n >= 1, 10)
    check(n >= 1, f"the word is put right in the recording ({n} lines)")


def turn(p):
    p.open("turn")
    p.shot("turn")
    p.axe("the AI's turn")
    before = len(p.answers())
    shown = p.page.locator(".gm-stage button[data-k][aria-pressed]").count()
    pick = p.page.locator(".gm-stage button[data-k][aria-pressed]").last
    name = pick.inner_text()
    pick.click()
    p.page.locator("[data-k=Enter]").click()
    got = until("the AI's turn", p.answers, lambda a: len(a) >= before + shown, 15)
    new = got[:len(got) - before]
    check(len(new) == shown and sum(a["answer"] == "no" for a in new) == 1, f"the AI's turn: {shown} answers, the one taken out ({name!r}) a no")
    p.shot("turn-kept")


def two(p):
    """Two people on one screen: an answer counts only when both give it."""
    p.open("swipe")
    p.page.get_by_role("button", name="Two players").click()
    p.shot("two")
    p.axe("two players")
    n = len(p.answers())
    p.page.keyboard.press("a")
    p.page.keyboard.press("ArrowRight")
    got = until("two who disagree", p.answers, lambda a: len(a) > n, 10)
    check(got[0]["answer"] == "unsure", "two who disagree settle nothing")


def round_(p):
    """Played to its end: it stops by itself, and says what it settled."""
    p.open("swipe")
    end = p.page.get_by_role("heading", name=re.compile("settled$|^Round over$|^All clear$"))
    for _ in range(12):
        if end.count():
            break
        p.page.keyboard.press("ArrowRight")
        p.page.wait_for_timeout(1500)
    check(end.count() == 1, f"the round ends ({end.inner_text() if end.count() else 'still going'})")
    p.page.wait_for_timeout(500)
    p.shot("end")
    p.axe("the end of a round")
    p.page.goto(f"{p.at}/games")
    p.page.locator(".gm-stories button").first.click()
    p.page.locator("dialog").wait_for()
    p.page.wait_for_timeout(400)
    p.shot("story")
    p.axe("a story")
    p.page.keyboard.press("Escape")
    p.page.locator("dialog").wait_for(state="detached")


def main():
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    gallery_media.mkdir()
    boxes = make_pictures(gallery_media)
    for f in gallery_media.iterdir():
        sources.old(f)
    shots = Path(os.environ["SHOTS"]) if os.environ.get("SHOTS") else None
    if shots:
        shots.mkdir(parents=True, exist_ok=True)
    app = base.App(env, home)
    app.start()
    web = None
    try:
        flows = (app.api("GET", "/api/flows")[1] or {}).get("flows", [])
        app.api("POST", "/api/watch", {"path": str(gallery_media), "options": {"kinds": ["image"], "flows": {f["id"]: False for f in flows}}})
        app.api("POST", "/api/watch/scan", {})
        want = len(list(gallery_media.iterdir()))
        rows = until("the pictures", lambda: sources.resources(home, str(gallery_media)), lambda r: len(r) >= want, 120) or []
        by = {Path(r[1]).stem: r[0] for r in rows}
        check(len(by) == want, f"the pictures are in the library ({len(by)} of {want})")
        for path in ("/api/questions", "/api/questions/people"):
            app.api("GET", path)
        app.api("POST", "/api/faces/regroup", {})  # (makes the faces' table, as the first face does)
        seed(home, by, boxes)
        for ask in ("is", "person", "voice", "face", "link", "word"):
            q = app.api("GET", f"/api/questions?n=50&members=9&ask={ask}")[1]
            print(f"     {ask}: {[x['question'] for x in (q or {}).get('questions', [])][:6]}")
        web = gallery.Web(app, env)
        from playwright.sync_api import sync_playwright
        with sync_playwright() as pw:
            b = pw.chromium.launch(executable_path=gallery.CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            try:
                play(b, app, web.at, home, shots)
            finally:
                b.close()
    finally:
        if web:
            web.proc.terminate()
        app.stop()
        if not os.environ.get("KEEP"):
            shutil.rmtree(base.WORK, ignore_errors=True)
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    raise SystemExit(1 if base.FAILS else 0)


if __name__ == "__main__":
    main()
