"""Makes rust/demo/family.tar.gz: the invented family that "Try everything" shows Fusion on (ADR-153).

    python3 rust/tools/make_family.py [pictures] [voices] [read] [pack]     (all of them when none is named)

- pictures: a passport (a specimen), a whiteboard and a recipe, photographed from rust/demo/family/pictures/pages.html
  with Playwright. Their days aren't drawn: Fusion writes those in as the session is made.
- voices: every line of rust/demo/family/story.json said by Fusion's own voices, then put together as recordings.
- read: a real Fusion transcribes the recordings, tells the voices apart and is told who three of them are. The fourth
  is left for the person to name. What Fusion made of it is kept as it is, mistakes and all.
- pack: all of it, with the files Fusion reads in front of the person.

Everyone and everything here is made up. Needs the release binary, ffmpeg and Playwright. Nothing of it runs in Fusion.
"""

import io
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tarfile
import time
import urllib.parse
import urllib.request
import wave
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
SRC = REPO / "rust/demo/family"
OUT = REPO / "rust/demo/family.tar.gz"
WORK = Path(os.environ.get("FAMILY_WORK") or Path.home() / "scratch/make-family")
BIN = Path(os.environ.get("FUSION_BIN") or REPO / "rust/app/target/release/fusion")
MARK = "@TRY_MEDIA@"
STORY = json.loads((SRC / "story.json").read_text())
ORDER = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789<"
CONFIG = """\
# The Hartleys (rust/tools/make_family.py): an invented family, nothing of yours. Deleting the namespace removes it all.
graph_owner_names: [Nina Hartley]
graph_auto: false
graph_dbpedia: "off"
watch_settle: 1
watch_interval: 3
"""
FONTS = "https://fonts.googleapis.com/css2?family=Patrick+Hand&family=Roboto+Mono:wght@600&family=Lora:wght@400;700&family=Libre+Franklin:wght@400;700&display=block"


class Fusion:
    """A real Fusion on a home of its own."""

    def __init__(self, home, port=18931):
        sys.path.insert(0, str(REPO / "rust/tools"))
        self.home, self.port = home, port
        home.mkdir(parents=True, exist_ok=True)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
        env.update(FUSION_HOME=str(home), FUSION_CACHE=str(Path.home() / "scratch/cache"), TZ="UTC", FUSION_SETTINGS_STORE="file",
                   FUSION_SECRETS_STORE="file", NO_PROXY="127.0.0.1,localhost")
        self.log = open(WORK / "fusion.log", "a")
        self.p = subprocess.Popen([str(BIN), "api", "--port", str(port)], env=env, stdout=self.log, stderr=self.log)
        for _ in range(240):
            try:
                self.api("GET", "/api/namespaces")
                return
            except OSError:
                time.sleep(0.5)
        raise SystemExit(f"Fusion didn't start: {WORK}/fusion.log")

    def api(self, method, path, body=None, raw=False):
        token = self.home / "web.token"
        h = {"Content-Type": "application/json", "X-Fusion": "1"}
        if token.is_file():
            h["Authorization"] = "Bearer " + token.read_text().strip()
        r = urllib.request.Request(f"http://127.0.0.1:{self.port}{path}", method=method, headers=h,
                                   data=None if body is None else json.dumps(body).encode())
        with urllib.request.urlopen(r, timeout=900) as a:
            b = a.read()
            return b if raw else json.loads(b or b"null")

    def stop(self):
        self.p.terminate()
        self.p.wait(60)


def pictures():
    from playwright.sync_api import sync_playwright
    css = subprocess.run(["curl", "-sfL", "-A", "Mozilla/5.0 Chrome/120", FONTS], check=True, capture_output=True, text=True).stdout
    here = WORK / "pictures"
    here.mkdir(parents=True, exist_ok=True)
    for k, url in enumerate(dict.fromkeys(x.split(")")[0] for x in css.split("url(")[1:])):
        subprocess.run(["curl", "-sfL", "-o", str(here / f"f{k}.woff2"), url], check=True)
        css = css.replace(url, f"f{k}.woff2")
    (here / "fonts.css").write_text(css)
    shutil.copy(SRC / "pictures/pages.html", here / "pages.html")
    with sync_playwright() as p:
        chrome = next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium") if Path(c).exists()), None)
        b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox"])
        page = b.new_page(viewport={"width": 1700, "height": 1300})
        page.goto((here / "pages.html").as_uri())
        page.evaluate("document.fonts.ready")
        page.evaluate("t => { document.getElementById('letters').textContent = t }", ORDER)
        page.wait_for_timeout(500)
        shot = lambda i, to, **q: page.locator(i).screenshot(path=str(SRC / "pictures" / to), **q)  # noqa: E731
        shot("#passport", "passport.jpg", type="jpeg", quality=80)
        shot("#board", "board.jpg", type="jpeg", quality=80)
        shot("#letters", "letters.png")
        at = page.evaluate("""() => { const o = document.getElementById('passport').getBoundingClientRect();
          return Object.fromEntries(['issued', 'expires', 'l1', 'l2'].map(i => { const r = document.getElementById(i).getBoundingClientRect();
            return [i, [Math.round(r.x - o.x), Math.round(r.y - o.y)]] })) }""")
        wide = page.locator("#letters").bounding_box()["width"] / len(ORDER)
        page.evaluate("for (const e of [...document.body.children]) if (e.id !== 'card') e.remove(); document.body.style.background = '#fff'")
        page.evaluate("document.title = \"Mum's carrot cake\"")
        page.pdf(path=str(SRC / "post/Mum's carrot cake.pdf"), width="794px", height="1123px", print_background=True)
        b.close()
    # (no day of its own: it's dated as the family is made, like the rest)
    pdf = SRC / "post/Mum's carrot cake.pdf"
    pdf.write_bytes(re.sub(rb"/(CreationDate|ModDate) \(D:[^)]*\)", lambda m: b" " * len(m[0]), pdf.read_bytes()))
    # the letters' own pictures must be the same number of dots wide each
    from PIL import Image
    im = Image.open(SRC / "pictures/letters.png").convert("L")
    im.resize((48 * len(ORDER), round(im.height * 48 / wide)), Image.LANCZOS).save(SRC / "pictures/letters.png", optimize=True)
    small, strip = 38 / 80, 0.62
    first = ("P<UTOHARTLEY<<THEO" + "<" * 44)[:44]
    text = lambda k, s: {"text": s, "x": at[k][0], "y": at[k][1] - 6, "scale": small, "step": 23}  # noqa: E731
    line = lambda k, q: {**q, "x": at[k][0], "y": at[k][1], "scale": strip, "step": 30.2}  # noqa: E731
    (SRC / "pictures/passport.json").write_text(json.dumps({"order": ORDER, "letters": "pictures/letters.png", "texts": [
        text("issued", "{{-1746|short}}"), text("expires", "{{68|short}}"), line("l1", {"text": first}),
        line("l2", {"strip": True, "number": "X12345678", "country": "UTO", "born": "170814", "sex": "M", "day": 68})]}, indent=1) + "\n")


def say(app, voice, text, to):
    to.write_bytes(app.api("POST", "/api/voice/speak", {"engine": "kokoro", "voice": voice, "text": text, "markdown": False}, raw=True))


def talk(app, lines, to):
    """The lines one after another, with the little waits people leave, in a room rather than in nothing."""
    parts = WORK / "lines"
    parts.mkdir(parents=True, exist_ok=True)
    said, rate = b"", 24000
    for k, (who, text) in enumerate(lines):
        f = parts / f"{to.stem}-{k}.wav"
        if not f.is_file():
            say(app, STORY["voices"][who], text, f)
        with wave.open(str(f)) as w:
            rate = w.getframerate()
            said += w.readframes(w.getnframes()) + bytes(2 * int(rate * (0.9 if k % 3 else 1.2)))
    whole = parts / f"{to.stem}.wav"
    with wave.open(str(whole), "wb") as w:
        w.setparams((1, 2, rate, 0, "NONE", "NONE"))
        w.writeframes(said)
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", str(whole), "-f", "lavfi", "-i", f"anoisesrc=color=pink:amplitude=0.0025:sample_rate={rate}",
                    "-filter_complex", "[0][1]amix=duration=first:normalize=0", "-ac", "1", "-ar", "24000", "-b:a", "40k", "-map_metadata", "-1", str(to)], check=True)


def voices():
    app = Fusion(WORK / "speaker")
    try:
        (WORK / "media").mkdir(parents=True, exist_ok=True)
        (WORK / "note").mkdir(exist_ok=True)
        for r in STORY["recordings"]:
            talk(app, r["lines"], WORK / "media" / r["file"])
        talk(app, STORY["note"]["lines"], WORK / "note" / STORY["note"]["file"])
    finally:
        app.stop()


def rows(db, sql, *a):
    con = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    con.row_factory = sqlite3.Row
    try:
        return [dict(r) for r in con.execute(sql, a)]
    finally:
        con.close()


def read():
    home = WORK / "home"
    shutil.rmtree(home, ignore_errors=True)
    home.mkdir(parents=True)
    Fusion(home).stop()  # (its first start picks what suits this computer)
    with open(home / "config.yml", "a") as f:
        f.write(CONFIG)
    shutil.rmtree(WORK / "watched", ignore_errors=True)
    shutil.copytree(WORK / "media", WORK / "watched")
    app = Fusion(home)
    db = home / "pytts.db"
    try:
        app.api("POST", "/api/watch", {"path": str(WORK / "watched"), "options": {"kinds": ["audio"]}})
        app.api("POST", "/api/watch/scan", {})
        want, end = len(STORY["recordings"]), time.time() + 1500
        while time.time() < end:
            got = rows(db, "SELECT m.name, COUNT(s.id) AS n FROM media m LEFT JOIN segments s ON s.media_id = m.id GROUP BY m.id")
            print("  ", got, flush=True)
            if len(got) == want and all(r["n"] for r in got):
                break
            time.sleep(10)
        time.sleep(20)  # (what follows a transcript: words found by meaning, Catch up)
        # who each voice is: whoever says most of its words in the story
        words = lambda t: set(re.findall(r"[a-z]{4,}", t.lower()))  # noqa: E731
        story = {who: set().union(*(words(t) for r in STORY["recordings"] for w, t in r["lines"] if w == who)) for who in STORY["voices"]}
        only = {who: w - set().union(*(o for k, o in story.items() if k != who)) for who, w in story.items()}
        is_who = {}
        for r in rows(db, "SELECT v.name, v.auto, GROUP_CONCAT(s.text, ' ') AS said FROM voices v JOIN speakers sp ON sp.voice_id = v.id "
                          "JOIN segments s ON s.media_id = sp.media_id AND s.speaker = sp.label GROUP BY v.id"):
            who = max(only, key=lambda k: len(only[k] & words(r["said"])))
            print("  ", r["name"], "is", who, {k: len(w & words(r["said"])) for k, w in only.items()}, flush=True)
            is_who.setdefault(who, []).append(r["name"])
        for who, names in is_who.items():
            for name in names if who != "Grace Park" else []:
                app.api("POST", f"/api/voices/{urllib.parse.quote(name)}/rename", {"to": who})
        assert len(is_who.get("Grace Park", [])) == 1 and len(is_who) == len(STORY["voices"]), is_who
        for r in rows(db, "SELECT m.name, v.name AS who, s.text FROM segments s JOIN media m ON m.id = s.media_id LEFT JOIN speakers sp "
                          "ON sp.media_id = m.id AND sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id ORDER BY m.id, s.idx"):
            print("  ", r["name"], "|", r["who"], "|", r["text"], flush=True)
    finally:
        app.stop()


def pack():
    out = WORK / "pack"
    shutil.rmtree(out, ignore_errors=True)
    for d in ("home", "media", "post", "note", "pictures"):
        (out / d).mkdir(parents=True)
    old, db = str(WORK / "watched"), out / "home/pytts.db"
    src, dst = sqlite3.connect(WORK / "home/pytts.db"), sqlite3.connect(db)
    src.backup(dst)
    src.close()
    # nothing of this computer's stays: the watched folder, what's been read for Catch up (its days move), logs
    has = {t for (t,) in dst.execute("SELECT name FROM sqlite_master WHERE type = 'table'")}
    for t in ("watches", "runs", "notes_seen", "catchup_items", "catchup_reads", "noticed_facts", "noticed_reads", "noticed_said"):
        if t in has:
            dst.execute(f"DELETE FROM {t}")
    dst.execute("UPDATE media SET path = replace(path, ?, ?), dir = ?", (old, MARK, MARK))
    left = []
    for t in has:
        cols = [c[1] for c in dst.execute(f'PRAGMA table_info("{t}")')]
        for c in cols:
            try:
                n = dst.execute(f'SELECT COUNT(*) FROM "{t}" WHERE CAST("{c}" AS TEXT) LIKE ?', (f"%{Path.home()}%",)).fetchone()[0]
            except sqlite3.Error:
                continue
            if n:
                left.append((t, c, n))
                dst.execute(f'UPDATE "{t}" SET "{c}" = replace(replace("{c}", ?, ?), ?, "") WHERE typeof("{c}") = \'text\'', (old, MARK, str(Path.home())))
    print("   paths rewritten in", left, flush=True)
    dst.commit()
    dst.execute("VACUUM")
    dst.execute("PRAGMA journal_mode=DELETE")
    still = [(t, c) for t, c, _ in left if dst.execute(f'SELECT COUNT(*) FROM "{t}" WHERE CAST("{c}" AS TEXT) LIKE ?', (f"%{Path.home()}%",)).fetchone()[0]]
    assert not still, f"this computer's paths are still in {still}"
    dst.close()
    (out / "home/config.yml").write_text(CONFIG)
    for r in STORY["recordings"]:
        shutil.copy(WORK / "media" / r["file"], out / "media" / r["file"])
    shutil.copy(WORK / "note" / STORY["note"]["file"], out / "note" / STORY["note"]["file"])
    for f in (SRC / "post").iterdir():
        shutil.copy(f, out / "post" / f.name)
    shutil.copy(SRC / "pictures/passport.jpg", out / "post/Theo's passport.jpg")
    shutil.copy(SRC / "pictures/board.jpg", out / "post/On the kitchen board.jpg")
    shutil.copy(SRC / "pictures/letters.png", out / "pictures/letters.png")
    n = STORY["note"]
    files = {f"note/{n['file']}": {"day": n["day"], "time": n["time"]}, "post/On the kitchen board.jpg": {"day": -5, "time": "19:05"},
             "post/Theo's passport.jpg": {"day": -8, "time": "20:10", **json.loads((SRC / "pictures/passport.json").read_text())},
             "post/Booking confirmed.eml": {"day": -9, "time": "09:12", "filled": True},
             "post/Invoice from Colin.eml": {"day": -5, "time": "17:48", "filled": True},
             "post/This week at the Corner Bookshop.eml": {"day": -4, "time": "08:00", "filled": True},
             "post/Mum's carrot cake.pdf": {"day": -4, "time": "10:20"}, "post/Gran's stories.txt": {"day": -40, "time": "14:00"}}
    assert set(files) == {f"{d}/{f.name}" for d in ("post", "note") for f in (out / d).iterdir()}, "a file without a day"
    (out / "plan.json").write_text(json.dumps({"recordings": {r["file"]: {"day": r["day"], "time": r["time"]} for r in STORY["recordings"]},
                                               "files": files}, indent=1))
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz", compresslevel=9) as tar:
        for p in sorted(x for x in out.rglob("*") if x.is_file()):
            info = tar.gettarinfo(str(p), arcname=str(p.relative_to(out)))
            info.mtime, info.uid, info.gid, info.uname, info.gname = 1700000000, 0, 0, "", ""
            with open(p, "rb") as fh:
                tar.addfile(info, fh)
    OUT.write_bytes(buf.getvalue())
    print(f"{OUT}: {OUT.stat().st_size // 1024} KB")


if __name__ == "__main__":
    WORK.mkdir(parents=True, exist_ok=True)
    steps = {"pictures": pictures, "voices": voices, "read": read, "pack": pack}
    for name in sys.argv[1:] or steps:
        print(name, flush=True)
        steps[name]()
