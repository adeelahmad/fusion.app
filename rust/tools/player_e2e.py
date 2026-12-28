"""The recording page's waveform player with the people in it, end to end with the real app on a copy of the fixture's
home. Invented data only: the fixture's launch planning (recording 1: Hina, Ali and Sara speak) is made into a video
(ffmpeg's test picture with the meeting's sound), and faces are put on its keyframes by hand (cartoon faces drawn
here, as `face` derivatives and face prints, the way the `video-faces` workflow keeps them): Ali at 0:10 and 1:30,
someone not named yet at 0:40, Sara at 1:00. Ali's own face picture is then the face of his voice too.

- GET /api/files/1/peaks: the waveform, worked out once and kept (the second answer comes from the catalogue);
- GET /api/files/1/people: the faces at their keyframes' times, with their pictures, and each named speaker's face
  (Ali and Sara have one, Hina none);
- a face's picture is served;
- GET /api/files/1: `media.plays_from` is `here`; recording 3, its file taken away and a copy recorded in the
  archive store, is `copy` (played from the store through rclone serve; rclone itself isn't run here);
- the recording page (with the web build in the binary) has the waveform, the people's badges, a hover that names
  them and a click that plays from their time, checked in Chromium when Playwright is there (screenshots in WORK).

Run after `npm --prefix web run build` and `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/player_e2e.py
Its work is PLAYER_E2E_WORK, else PARITY_FIXTURES/player-e2e, removed at the end unless KEEP=1. SERVE=1 leaves the
app running on its port afterwards (to look at it in a browser) until Ctrl-C."""
import hashlib
import os
import shutil
import sqlite3
import struct
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("PLAYER_E2E_WORK") or base.FIXTURES / "player-e2e")
check, until = base.check, base.until

FACES = [  # (time, who or None, skin, hair)
    (10.0, "Ali", "#c68642", "#1b1b1b"),
    (40.0, None, "#f1c27d", "#7a4b1f"),
    (60.0, "Sara", "#e0ac69", "#3b2412"),
    (90.0, "Ali", "#c68642", "#1b1b1b"),
]


def cartoon(out, skin, hair):
    """A made-up cartoon face (no real person), 96x96 PNG."""
    from PIL import Image, ImageDraw  # Pillow: only for drawing the fixture
    im = Image.new("RGB", (96, 96), "#dfe7f2")
    d = ImageDraw.Draw(im)
    d.ellipse((14, 6, 82, 70), fill=hair)
    d.ellipse((20, 16, 76, 88), fill=skin)
    d.ellipse((34, 42, 42, 50), fill="#222")
    d.ellipse((54, 42, 62, 50), fill="#222")
    d.arc((36, 54, 60, 74), 20, 160, fill="#7a2a2a", width=3)
    im.save(out)


def make_video(home, work):
    """Recording 1 as a video: the test picture for its length, with its sound."""
    con = sqlite3.connect(home / "pytts.db")
    path, duration = con.execute("SELECT path, duration FROM media WHERE id = 1").fetchone()
    con.close()
    video = work / "media" / "2024-03-02 Launch planning.mp4"
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", f"testsrc2=size=640x360:rate=10:duration={duration}",
                    "-i", path, "-map", "0:v", "-map", "1:a", "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac",
                    "-shortest", str(video)], check=True)
    return video


def put_faces(home, work, video):
    con = sqlite3.connect(home / "pytts.db")
    with con:
        st = os.stat(video)
        con.execute("UPDATE media SET path = ?, name = ?, ext = 'mp4', has_video = 1, size = ?, mtime_ns = ? WHERE id = 1",
                    (str(video), video.name, st.st_size, st.st_mtime_ns))
        con.execute("INSERT OR IGNORE INTO resources(uid, kind, origin, media_id, first_seen, updated) "
                    "VALUES ('e2e-m1', 'video', 'found', 1, 0, 0)")
        rid = con.execute("SELECT id FROM resources WHERE media_id = 1").fetchone()[0]
        con.executescript("""
CREATE TABLE IF NOT EXISTS face_prints (
  id INTEGER PRIMARY KEY, resource_id INTEGER NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
  face TEXT NOT NULL, derivative_id INTEGER, box TEXT, quality TEXT, model TEXT NOT NULL, emb BLOB NOT NULL,
  voice_id INTEGER REFERENCES voices(id) ON DELETE SET NULL, how TEXT, score REAL, example INTEGER NOT NULL DEFAULT 0,
  grp INTEGER, created REAL, updated REAL, UNIQUE(resource_id, face, model));
CREATE TABLE IF NOT EXISTS face_rejects (print_id INTEGER NOT NULL, voice_id INTEGER NOT NULL, created REAL,
  PRIMARY KEY (print_id, voice_id));
CREATE TABLE IF NOT EXISTS tagged_people (resource_id INTEGER NOT NULL, voice_id INTEGER NOT NULL, source TEXT NOT NULL,
  name TEXT, created REAL, PRIMARY KEY (resource_id, voice_id, source));
INSERT INTO meta(key, value) VALUES ('fusion_faces', '2') ON CONFLICT(key) DO UPDATE SET value = excluded.value;
""")
        memo = hashlib.sha256(b"player-e2e faces").hexdigest()  # the derived store's layout: ab/ab<62 hex>/<name>
        folder = home / "derived" / memo[:2] / memo
        folder.mkdir(parents=True, exist_ok=True)
        emb = struct.pack("<128f", *([1 / 128 ** 0.5] * 128))
        for i, (t, who, skin, hair) in enumerate(FACES):
            key = f"t={t:010.3f}/face=000"
            cartoon(folder / f"{i}.png", skin, hair)
            cur = con.execute("INSERT INTO derivatives(resource_id, kind, key, producer, t0, mime, file, created) "
                              "VALUES (?, 'face', ?, 'image.faces@1', ?, 'image/png', ?, 0)",
                              (rid, key, t, f"{memo[:2]}/{memo}/{i}.png"))
            voice = con.execute("SELECT id FROM voices WHERE name = ?", (who,)).fetchone() if who else None
            con.execute("INSERT INTO face_prints(resource_id, face, derivative_id, box, model, emb, voice_id, how, score, "
                        "example, grp, created, updated) VALUES (?, ?, ?, '[0.3,0.2,0.2,0.3]', 'sface-2021dec', ?, ?, ?, ?, ?, ?, 0, 0)",
                        (rid, key, cur.lastrowid, emb, voice[0] if voice else None, "named" if who else None,
                         0.9 if who else None, 1 if who else 0, None if who else 7))
        # recording 3: its file gone, a copy in the archive store
        con.execute("UPDATE media SET path = ? WHERE id = 3", (str(work / "media" / "gone.wav"),))
        con.execute("INSERT INTO copies(media_id, store, path, at) VALUES (3, 'archive', 'archive:Fusion/lahore.wav', 1)")
    con.close()
    return rid


def browser(app, env, work):
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        print("no Playwright for this Python (pip install playwright): the page isn't checked in a browser")
        return
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(work), stdout=open(work / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium",
                               "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)
    try:
        def answers():
            try:
                return base.http("GET", site + "/")[0]
            except OSError:
                return None
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1440, "height": 1000}, device_scale_factor=2)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            page.goto(f"{site}/file/1")
            page.wait_for_selector(".fu-pmark", timeout=30000)
            page.wait_for_timeout(2500)
            marks = page.locator(".fu-pmark")
            check(marks.count() >= 6, f"the people's badges are on the waveform ({marks.count()})")
            faces = page.locator(".fu-pmark img")
            check(faces.count() >= 3, f"faces where there are faces ({faces.count()})")
            letters = [t for t in page.locator(".fu-pmark span").all_inner_texts() if t]
            check("H" in letters, f"a first letter where there's no face (Hina: {letters})")
            player = page.locator("section[aria-label=Player]")
            player.screenshot(path=str(work / "player.png"))
            sara = page.locator(".fu-pmark[aria-label^='Sara at 1:00'], .fu-pmark[aria-label^='Sara at 0:59']").first
            sara.hover()
            page.wait_for_timeout(300)
            tip = page.locator(".fu-pmark-tip").inner_text()
            check("Sara" in tip and "1:00" in tip, f"hover says who and when ({tip!r})")
            player.screenshot(path=str(work / "player-hover.png"))
            page.evaluate("window.scrollTo(0, 0)")
            page.screenshot(path=str(work / "page.png"))
            sara.click()
            page.wait_for_timeout(1500)
            now = page.evaluate("document.querySelector('video.fu-video')?.currentTime ?? -1")
            check(now >= 59, f"a click plays from their time ({now:.1f} s)")
            page.goto(f"{site}/file/3")
            page.wait_for_timeout(2500)
            check(page.get_by_text("Playing the copy").count() == 1, "a recording that isn't here says it plays the copy")
            page.screenshot(path=str(work / "copy.png"))
            check(not errors, f"no errors on the pages ({errors[:4]})")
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
    app.start()  # (the catalogue brought up to this build: resources, derivatives)
    # the recording's resource (made when a flow is asked to run on it: the pictures flow takes no sound, so nothing runs)
    st, r = app.api("POST", "/api/flows/pictures/runs", {"scope": {"by": "ids", "ids": ["m1"]}})
    check(st in (200, 201, 202), f"the recording has its resource ({st} {r})")
    app.stop()
    video = make_video(home, base.WORK)
    put_faces(home, base.WORK, video)
    app = base.App(env, home)
    app.start()
    try:
        t0 = time.time()
        st, w = app.api("GET", "/api/files/1/peaks?n=1600")
        first = time.time() - t0
        check(st == 200 and len(w["peaks"]) > 1000 and max(w["peaks"]) > 100, f"the waveform is worked out ({first:.1f} s)")
        st, again = app.api("GET", "/api/files/1/peaks?n=1600&cached=1")
        check(st == 200 and again["peaks"] == w["peaks"], "and kept: the next answer comes from the catalogue")

        st, on = app.api("GET", "/api/files/1/people")
        check(st == 200, f"GET /api/files/1/people answers ({st})")
        check([f["t"] for f in on["faces"]] == [t for t, *_ in FACES], f"the faces at their keyframes' times {on['faces']}")
        check([f["person"] for f in on["faces"]] == [w for _, w, *_ in FACES], "each with who it is (or nobody yet)")
        check(on["faces"][1]["group"] == 7, "an unnamed face keeps its lookalike group")
        check(bool(on["voices"].get("Ali")) and bool(on["voices"].get("Sara")) and on["voices"].get("Hina") is None,
              f"the speakers' own faces: Ali and Sara have one, Hina none ({on['voices']})")
        st, img = app.raw(on["faces"][0]["image"])
        check(st == 200 and img[:4] == b"\x89PNG", "a face's picture is served")

        st, doc = app.api("GET", "/api/files/1")
        check(doc["media"]["plays_from"] == "here", "a file here plays from here")
        st, doc = app.api("GET", "/api/files/3")
        check(doc["media"]["exists"] is False and doc["media"]["plays_from"] == "copy",
              "a file not here with a copy in the store plays from the copy")
        browser(app, env, base.WORK)
        if os.environ.get("SERVE") == "1":
            print(f"serving on http://127.0.0.1:{app.port}/?token={app.token} (Ctrl-C to stop)")
            try:
                while True:
                    time.sleep(1)
            except KeyboardInterrupt:
                pass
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
