"""Photos from Apple (ADR-151) end to end with the real app and an invented library: drawn pictures in zip files laid
out as people say Apple's are. Looked into, brought over, Fusion killed in the middle and going on by itself, every
file as it was sent, dates, places, favourites and albums in the library, a picture taken out of an album staying out,
a missing zip told, the check catching a changed file, the command line, and the page at a desktop's and a phone's size.

    PARITY_FIXTURES=~/scratch/fixtures python3 rust/tools/photos_e2e.py   # KEEP=1 keeps the folder and screenshots

Needs the release binary (with the web app built), Pillow and Playwright. The Photos app's route needs a Mac and isn't
tried here (its helper's protocol is, in rust/photos).
"""

import base64
import datetime
import hashlib
import io
import os
import shutil
import sqlite3
import subprocess
import sys
import zipfile
from pathlib import Path

from PIL import Image, ImageDraw

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("PHOTOS_E2E_WORK") or base.FIXTURES / "photos-e2e")
check, until = base.check, base.until
UTC = datetime.timezone.utc
START = datetime.datetime(2019, 6, 1, 9, 30, tzinfo=UTC)
MANY = 240


def picture(n, taken=None, gps=None):
    """A drawn JPEG, no two the same, with a camera's date and place when given."""
    im = Image.effect_noise((900, 675), 60).convert("RGB")
    d = ImageDraw.Draw(im)
    d.ellipse((60 + n % 300, 80, 360 + n % 300, 380), fill=(n * 7 % 255, n * 13 % 255, 200))
    exif = Image.Exif()
    if taken:
        exif[0x8769] = {0x9003: taken.strftime("%Y:%m:%d %H:%M:%S"), 0x9011: "+00:00"}
    if gps:
        def dms(v):
            v = abs(v)
            return (float(int(v)), float(int(v * 60 % 60)), round(v * 3600 % 60, 2))
        exif[0x8825] = {1: "S" if gps[0] < 0 else "N", 2: dms(gps[0]), 3: "W" if gps[1] < 0 else "E", 4: dms(gps[1])}
    out = io.BytesIO()
    im.save(out, "JPEG", quality=88, exif=exif)
    return out.getvalue()


def listed(data):
    return base64.b64encode(b"\x01" + hashlib.sha1(b"com.apple.XattrObjectSalt\0com.apple.DataObjectSalt\0" + data).digest()).decode()


def said(t):
    return f'"{t:%A %B} {t.day},{t.year} {t.hour % 12 or 12}:{t:%M %p} GMT"'


def make_library(downloads):
    """Two of three zips; {name: bytes} of what's in them."""
    files, rows, album = {}, [], []
    for n in range(MANY):
        taken = START + datetime.timedelta(days=n)
        name = f"IMG_{n:04}.JPG"
        files[name] = picture(n, None if n % 10 == 3 else taken, (-37.81, 144.96) if n % 4 == 0 else None)
        rows.append(f"{name},{listed(files[name])},{'yes' if n % 20 == 0 else 'no'},{'yes' if n == 7 else 'no'},no,{said(taken)},1,")
        if n < 12:
            album.append(name)
    files["IMG_0001.MOV"] = b"\0\0\0\x14ftypqt  \0\0\0\0qt  " + os.urandom(5000)
    head = "imgName,fileChecksum,favorite,hidden,deleted,originalCreationDate,viewCount,importDate"
    half = MANY // 2
    for part, names in ((1, rows[:half]), (2, rows[half:])):
        with zipfile.ZipFile(downloads / f"iCloud Photos Part {part} of 2.zip", "w", zipfile.ZIP_DEFLATED) as z:
            for r in names:
                n = r.split(",")[0]
                z.writestr(f"iCloud Photos/Photos/{n}", files[n])
            z.writestr(f"iCloud Photos/Photos/Photo Details{'' if part == 1 else '-1'}.csv", "\n".join([head, *names]) + "\n")
            if part == 1:
                z.writestr("iCloud Photos/Photos/IMG_0001.MOV", files["IMG_0001.MOV"])
                z.writestr("iCloud Photos/Albums/Lake weekend.csv", "Images\n" + "\n".join(album) + "\n")
                z.writestr("iCloud Photos/Memories/One year ago.csv", "Images\nIMG_0002.JPG\n")
    return files


def rows(home, sql, *args):
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    try:
        return con.execute(sql, args).fetchall()
    except sqlite3.OperationalError:
        return []
    finally:
        con.close()


def pages(app, env, shots):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(base.WORK), stdout=open(base.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    at = f"http://127.0.0.1:{port}"

    def answers():
        try:
            return base.http("GET", at + "/", raw=True)[0]
        except OSError:
            return 0
    try:
        until("the web app answers", answers, lambda s: s == 200, 30)
        look(app, at, shots, sync_playwright)
    finally:
        web.terminate()
        web.wait()


def look(app, at, shots, sync_playwright):
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=os.environ.get("CHROME"), args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
        for size, (w, h) in {"desktop": (1440, 900), "phone": (390, 844)}.items():
            c = b.new_context(viewport={"width": w, "height": h}, device_scale_factor=2)
            page = c.new_page()
            bad = []
            page.on("pageerror", lambda e: bad.append(str(e)))
            page.goto(f"{at}/?token={app.token}", wait_until="networkidle")
            page.goto(f"{at}/capture/photos")
            page.get_by_role("heading", name="are here").wait_for(timeout=30000)
            page.screenshot(path=shots / f"done-{size}.png", full_page=True)
            page.get_by_role("button", name="Bring from somewhere else").click()
            page.get_by_role("button", name="Find it in Downloads").click()
            page.get_by_role("button", name="Bring them over").wait_for(timeout=30000)
            page.screenshot(path=shots / f"look-{size}.png", full_page=True)
            wide = page.evaluate("document.documentElement.scrollWidth <= window.innerWidth")
            check(not bad and wide, f"the page at a {size}'s size: no errors, nothing cut off {bad}")
            c.close()
        b.close()


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    work = base.WORK
    shutil.rmtree(work, ignore_errors=True)
    downloads = work / "Downloads"
    downloads.mkdir(parents=True)
    files = make_library(downloads)
    sent = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in downloads.iterdir()}
    home, env = base.make_home()
    to = work / "Pictures/Photos from Apple"
    app = base.App(env, home)
    app.start()

    def state():
        return app.api("GET", "/api/photos")[1]
    try:
        st, v = app.api("GET", "/api/photos")
        check(st == 200 and v["last"] is None and v["usual"] == str(to), "nothing brought yet, and where it would go")
        st, v = app.api("POST", "/api/photos/look", {})
        check(st == 200 and len(v["paths"]) == 2 and v["pictures"] == MANY - 1 and v["hidden"] == 1 and v["live"] == 1
              and v["albums"] == 1 and v["parts_missing"] == [] and v["apple"], "Apple's files found in Downloads and looked into")
        paths = v["paths"]
        st, v = app.api("POST", "/api/photos/look", {"paths": paths[1:]})
        check(st == 200 and v["parts_missing"] == ["Part 1 of 2"], "a zip that isn't there is told")
        st, v = app.api("POST", "/api/photos/start", {"paths": [str(downloads)], "to": str(downloads / "out")})
        check(st == 400 and "isn't the one" in str(v), "not into the folder Apple's files are in")
        st, v = app.api("POST", "/api/photos/start", {"paths": [str(work / "nowhere")]})
        check(st == 400 and "isn't there" in str(v), "a folder that isn't there is told")

        # started, then the whole of Fusion killed in the middle
        st, v = app.api("POST", "/api/photos/start", {"paths": paths})
        check(st == 200 and v["work"], "started")
        until("some came", state, lambda s: (s["work"] or {}).get("done", 0) >= 20 or not s["work"], 60, 0.02)
        app.proc.kill()
        app.proc.wait()
        got = len(list(to.glob("20*/*/*.JPG")))
        check(0 < got < MANY - 1, f"killed in the middle ({got} of {MANY - 1})")
        app.start()
        v = until("it goes on by itself", state, lambda s: s["last"]["report"] is not None and not s["work"], 120)
        r = v["last"]["report"]
        check(r["of"] == r["here"] == MANY - 1 and v["last"]["whole"] and r["failed"] == [] and 0 < r["new"] < MANY - 1,
              f"went on by itself, and it's all here ({r['new']} after the restart)")
        check((r["live"], r["albums"], r["favourites"], r["left_hidden"], r["as_listed"], r["undated"]) == (1, 1, 12, 1, MANY - 1, 0), f"the numbers add up {r}")
        same = sum(p.read_bytes() == files[p.name] for p in to.glob("20*/*/*.JPG"))
        check(same == MANY - 1 and not list(to.glob(".coming*")), "every picture is byte for byte what was sent, and nothing half done is left")
        check((to / "Live Photo videos/2019/2019-06/IMG_0001.MOV").read_bytes() == files["IMG_0001.MOV"], "the Live Photo's video beside them")
        when = datetime.datetime.fromtimestamp((to / "2019/2019-06/IMG_0003.JPG").stat().st_mtime, UTC)
        check(when == START + datetime.timedelta(days=3), "a picture with no date of its own is dated as Apple has it")
        check({p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in downloads.iterdir()} == sent, "Apple's files are as they were")

        # in the library, like any other folder
        like = f"{to}%"
        seen = until("in the library", lambda: rows(home, "SELECT path, dated, lat FROM resources WHERE path LIKE ? AND dated IS NOT NULL", like),
                     lambda x: len(x) >= MANY - 1, 300, 2)
        check(len(seen) == MANY - 1, f"every picture is in the library with its date ({len(seen)})")
        by = {Path(p).name: (d, lat) for p, d, lat in seen}
        check(by.get("IMG_0003.JPG", (0, 0))[0] == (START + datetime.timedelta(days=3)).timestamp(), "the date Apple had, for one that had none")
        check(abs((by.get("IMG_0004.JPG", (0, 0))[1] or 0) + 37.81) < 1e-3, "and its place")
        others = rows(home, "SELECT path FROM resources WHERE path LIKE ? AND path NOT LIKE ?", like, f"{to}/20%") + \
            rows(home, "SELECT path FROM media WHERE path LIKE ?", like)
        check(others == [], f"Live Photo videos aren't in it twice {others[:2]}")

        def album():
            return rows(home, "SELECT r.id, r.name FROM collections c JOIN collection_resources m ON m.collection_id = c.id "
                        "JOIN resources r ON r.id = m.resource_id WHERE c.name = 'Lake weekend' AND m.how = 'added'")
        a = until("the album", album, lambda x: len(x) == 11, 90, 1)
        check(len(a) == 11, f"the album is a collection, without the hidden one ({len(a)})")
        check(rows(home, "SELECT COUNT(*) FROM collections WHERE name = 'One year ago'")[0][0] == 0, "Apple's Memories aren't")
        st, _ = app.api("POST", "/api/resources/collect", {"collection": "Lake weekend", "action": "remove", "resources": [f"x{a[0][0]}"]})
        check(st == 200 and len(album()) == 10, f"one taken out ({st})")

        # again, with the hidden one: only that comes, and the one taken out stays out
        st, v = app.api("POST", "/api/photos/start", {"paths": paths, "hidden": True})
        v = until("again", state, lambda s: not s["work"] and s["last"]["report"], 60)
        check(v["last"]["report"]["new"] == 1 and (to / "Hidden/2019/2019-06/IMG_0007.JPG").is_file(), "again: only the hidden one, in a folder of its own")
        import time
        time.sleep(25)
        check(len(album()) == 10, "the one taken out of the album stays out")

        st, _ = app.api("POST", "/api/photos/check")
        v = until("checked", state, lambda s: not s["work"] and s["last"]["check"], 60)
        check(st == 200 and v["last"]["check"]["wrong"] == [] and v["last"]["check"]["right"] == MANY + 1, "every file read again: all as they came")
        shots = work / "shots"
        shots.mkdir()
        pages(app, env, shots)
        victim = to / "2019/2019-07/IMG_0040.JPG"
        victim.write_bytes(victim.read_bytes()[:-10] + b"0123456789")
        app.api("POST", "/api/photos/check")
        v = until("checked again", state, lambda s: not s["work"] and s["last"]["check"]["wrong"], 60)
        check(v["last"]["check"]["wrong"] == ["2019/2019-07/IMG_0040.JPG"], "a changed file is caught")
    finally:
        app.stop()

    # the command line, somewhere else
    out = work / "elsewhere"
    r = subprocess.run([str(base.RUST), "photos", str(downloads), "--to", str(out)], env=env, capture_output=True, text=True)
    check(r.returncode == 0 and f"{MANY - 1} of {MANY - 1} are in" in r.stdout, f"fusion photos: {r.stdout.splitlines()[:1]} {r.stderr[-200:]}")
    r = subprocess.run([str(base.RUST), "photos", "check", "--to", str(out)], env=env, capture_output=True, text=True)
    check(r.returncode == 0 and "as they came" in r.stdout, "fusion photos check")
    if sys.platform != "darwin":  # on a Mac it would ask for the photos of whoever runs this
        r = subprocess.run([str(base.RUST), "photos", "--from-photos-app", "--to", str(out)], env=env, capture_output=True, text=True)
        check(r.returncode == 1 and "only on a Mac" in r.stderr, "the Photos app is only on a Mac")

    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
