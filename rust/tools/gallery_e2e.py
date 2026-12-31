"""The Photos page (ADR-195) end to end with the real app, a real browser and an invented library: drawn pictures over
seven years in zip files laid out as Google Takeout's are. Brought over with dates, places, captions, albums, favourites
and archived; by day, on this day, places and albums; small copies; an edit kept and put back with the original as it
was; then the page by hand: scroll, the date slider, picking, the viewer, its keys, zoom, details, the editor, a
phone's width, and WCAG 2.2 AA on each.

    PARITY_FIXTURES=~/scratch/fixtures python3 rust/tools/gallery_e2e.py

Needs the release binary (with the web app built), Pillow and Playwright. KEEP=1 keeps the folder, SHOTS=<folder> the
pictures of the page, STAY=1 leaves Fusion running at the end (for looking at it by hand)."""
import datetime
import hashlib
import io
import json
import math
import os
import random
import re
import shutil
import sqlite3
import subprocess
import sys
import zipfile
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("GALLERY_E2E_WORK") or base.FIXTURES / "gallery-e2e")
check, until = base.check, base.until
UTC = datetime.timezone.utc
CHROME = os.environ.get("CHROME") or next((str(p) for p in Path("/opt/pw-browsers").glob("chromium-*/chrome-linux*/chrome")), None)
TODAY = datetime.datetime.now(UTC).replace(hour=10, minute=0, second=0, microsecond=0)
PLACES = {"Amsterdam": (52.3702, 4.8952), "Lisbon": (38.7223, -9.1393), "Melbourne": (-37.8136, 144.9631), "Reykjavik": (64.1466, -21.9426)}
SKIES = [((252, 176, 112), (70, 62, 110), (30, 40, 70)), ((130, 190, 235), (90, 140, 90), (50, 90, 60)), ((190, 220, 240), (240, 200, 90), (120, 100, 80)),
         ((245, 200, 190), (150, 90, 110), (80, 50, 80)), ((160, 210, 215), (60, 110, 120), (30, 60, 75)), ((250, 225, 170), (200, 130, 70), (110, 70, 50)),
         ((60, 70, 120), (35, 40, 80), (15, 18, 40)), ((215, 230, 235), (140, 160, 170), (70, 85, 95))]


def scene(n, size):
    """A drawn landscape, no two the same."""
    rnd = random.Random(n)
    w, h = size
    sky, mid, near = SKIES[n % len(SKIES)] if n % 3 else rnd.choice(SKIES)
    im = Image.new("RGB", (w, h), sky)
    d = ImageDraw.Draw(im)
    for y in range(0, int(h * .65)):
        k = y / (h * .65)
        d.line([(0, y), (w, y)], fill=tuple(int(a + (255 - a) * k * .55) for a in sky))
    x, y, r = rnd.uniform(.15, .85) * w, rnd.uniform(.12, .4) * h, rnd.uniform(.04, .09) * w
    d.ellipse([x - r, y - r, x + r, y + r], fill=(255, 246, 214))
    for colour, at, high in ((tuple((a + b) // 2 for a, b in zip(sky, mid)), .55, .16), (mid, .66, .14), (near, .82, .09)):
        ps = [rnd.uniform(0, 6.28) for _ in range(3)]
        d.polygon([(0, h)] + [(i * w / 40, h * (at + high * (math.sin(i / 6 + ps[0]) * .5 + math.sin(i / 2.7 + ps[1]) * .25 + math.sin(i / 1.4 + ps[2]) * .08)))
                              for i in range(41)] + [(w, h)], fill=colour)
    if n % 4 == 1:
        for _ in range(rnd.randint(3, 9)):
            x, k = rnd.uniform(.05, .95) * w, rnd.uniform(.5, 1)
            y = h * .9
            d.polygon([(x, y - .28 * h * k), (x - .05 * w * k, y), (x + .05 * w * k, y)], fill=tuple(int(c * .7) for c in near))
    return im.filter(ImageFilter.GaussianBlur(1))


def jpeg(im, taken=None, gps=None):
    exif = Image.Exif()
    if taken:
        exif[0x8769] = {0x9003: taken.strftime("%Y:%m:%d %H:%M:%S"), 0x9011: "+00:00"}
    if gps:
        def dms(v):
            v = abs(v)
            return (float(int(v)), float(int(v * 60 % 60)), round(v * 3600 % 60, 2))
        exif[0x8825] = {1: "S" if gps[0] < 0 else "N", 2: dms(gps[0]), 3: "W" if gps[1] < 0 else "E", 4: dms(gps[1])}
    out = io.BytesIO()
    im.save(out, "JPEG", quality=85, exif=exif)
    return out.getvalue()


def about(title, taken, **more):
    return json.dumps({"title": title, "description": more.pop("description", ""), "photoTakenTime": {"timestamp": str(int(taken.timestamp()))},
                       "geoData": {"latitude": 0.0, "longitude": 0.0}, **more})


def make_library(downloads):
    """Three zips as Google sends them; {name: bytes} of the pictures and {name: when}."""
    rnd = random.Random(7)
    files, when, entries = {}, {}, []
    days = []
    for back in range(0, 7 * 365, 9):
        days += [back] * rnd.choice([1, 1, 2, 3, 5, 12])
    days += [365] * 4 + [2 * 365 + 1] * 3 + [5 * 365 + 1] * 2   # (this day in other years, or the one beside it)
    names = list(PLACES)
    for n, back in enumerate(sorted(days)):
        taken = TODAY - datetime.timedelta(days=back, minutes=n % 500)
        if not back:  # (before ten in the morning, today's would be from later today)
            taken = min(taken, datetime.datetime.now(UTC).replace(microsecond=0) - datetime.timedelta(minutes=5 + n))
        name = f"IMG_{n:04}.jpg"
        size = (960, 1280) if n % 5 == 2 else (1280, 960)
        where = names[(back // 150) % 4]
        gps = PLACES[where] if n % 3 else None
        own = n % 7 != 0  # (the others have no date but Google's)
        files[name], when[name] = jpeg(scene(n, size), taken if own else None, gps if own else None), taken
        year = f"Takeout/Google Photos/Photos from {taken.year}"
        more = {}
        if n % 11 == 0:
            more["favorited"] = True
        if n in (5, 6):
            more["archived"] = True
        if n == 12:
            more["description"] = "The ferry back, just before the rain"
        if gps and not own:
            more["geoDataExif"] = {"latitude": gps[0], "longitude": gps[1]}
        entries.append((f"{year}/{name}", files[name]))
        entries.append((f"{year}/{name}.supplemental-metadata.json", about(name, taken, **more)))
        if 40 <= n < 70:
            entries.append((f"Takeout/Google Photos/Weekend by the sea/{name}", files[name]))
    entries.append(("Takeout/Google Photos/Weekend by the sea/metadata.json", json.dumps({"title": "Weekend by the sea"})))
    third = len(entries) // 3 + 1
    for part in range(3):
        with zipfile.ZipFile(downloads / f"takeout-20260110T101010Z-{part + 1:03}.zip", "w") as z:
            for path, data in entries[part * third:(part + 1) * third]:
                z.writestr(path, data)
    return files, when


def rows(home, sql, *args):
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    try:
        return con.execute(sql, args).fetchall()
    finally:
        con.close()


def clip(folder):
    """A short video and a phone's HEIC among them, when there's something to make them with."""
    folder.mkdir()
    ff = shutil.which("ffmpeg")
    if ff:
        subprocess.run([ff, "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=24:duration=4", "-f", "lavfi", "-i", "sine=frequency=330:duration=4",
                        "-pix_fmt", "yuv420p", "-metadata", "creation_time=2025-05-04T10:00:00Z", "-shortest", str(folder / "Kite.mp4")], check=True)
    shutil.copy(base.ROOT / "rust/images/src/fixtures/red.heic", folder / "IMG_9001.HEIC")


def part_two(app, home, files, when):
    seen = until("the pictures", lambda: app.api("GET", "/api/gallery")[1], lambda v: v["photos"] >= len(files) - 2, 300, 2)
    check(seen["photos"] >= len(files) - 2, f"every photo is on the page but the two archived ones ({seen['photos']} of {len(files)})")
    until("the albums", lambda: app.api("GET", "/api/gallery/explore")[1], lambda v: v["albums"] and v["archived"] == 2, 90, 2)
    st, top = app.api("GET", "/api/gallery/explore")
    check(top["archived"] == 2, f"Google's archived ones are put away ({top['archived']})")
    check([(a["name"], a["count"]) for a in top["albums"]] == [("Weekend by the sea", 30)], f"the album, each photo once {[(a['name'], a['count']) for a in top['albums']]}")
    check(len(top["places"]) == 4 and any("Lisbon" in p["name"] for p in top["places"]), f"the places {[p['name'] for p in top['places']]}")
    st, all_ = app.api("GET", "/api/gallery")
    days = {d: n for d, n in all_["days"]}
    check(sum(days.values()) == all_["photos"] + all_["videos"] and all_["days"] == sorted(all_["days"], reverse=True), "newest day first, and they add up")
    st, page = app.api("GET", "/api/gallery/items?offset=100&limit=50")
    check(page["total"] == sum(days.values()) and len(page["items"]) == 50, "a part of them")
    st, v = app.api("GET", f"/api/gallery/items?limit=0&find={page['items'][3]['r']}")
    check(v["at"] == 103 and v["items"] == [], "where one of them is")
    undated = next(n for n in files if int(n[4:8]) % 7 == 0 and int(n[4:8]) > 100)
    st, v = app.api("GET", "/api/gallery/items?limit=2000")
    by = {i["n"]: i for i in v["items"]}
    check(str(by[undated]["t"])[:8] == when[undated].strftime("%Y%m%d"), "a photo with no date of its own has Google's")
    st, m = app.api("GET", "/api/gallery/memories")
    check([y["ago"] for y in m["years"]][:1] == [1], f"on this day {[(y['ago'], y['count']) for y in m['years']]}")
    st, v = app.api("GET", f"/api/resources/{by['IMG_0012.jpg']['r']}/metadata")
    check("ferry" in json.dumps(v), "the caption")

    # small copies, and an edit
    r = by["IMG_0020.jpg"]["r"]
    code, b = app.raw(f"/api/gallery/small/{r}?side=320")
    im = Image.open(io.BytesIO(b))
    check(code == 200 and max(im.size) <= 640 and min(im.size) >= 200, f"a small copy {im.size}, {len(b)} bytes")
    path = Path(rows(home, "SELECT path FROM resources WHERE id = ?", int(r[1:]))[0][0])
    was = hashlib.sha256(path.read_bytes()).hexdigest()
    st, v = app.api("PUT", f"/api/gallery/edit/{r}", {"edit": {"turn": 1, "crop": [0, 0, .5, 1], "light": 20}})
    check(st == 200 and v["item"]["z"] != by["IMG_0020.jpg"]["z"], "an edit is kept")
    code, b = app.raw(f"/api/gallery/full/{r}")
    im = Image.open(io.BytesIO(b))
    check(im.size == (480, 1280), f"the whole photo with it {im.size}")
    code, b = app.raw(f"/api/gallery/full/{r}?original=1")
    check(hashlib.sha256(b).hexdigest() == was == hashlib.sha256(path.read_bytes()).hexdigest(), "the original is as it was")
    st, v = app.api("PUT", f"/api/gallery/edit/{r}", {"edit": None})
    check(v["item"]["z"] == by["IMG_0020.jpg"]["z"], "put back")

    # captions with a link in them, on a picture and on a video
    st, v = app.api("PATCH", f"/api/resources/{r}/metadata", {"set": {"description": "The walk in [@Lisbon trip](/tags/lisbon-trip)"}})
    said = [l["ref"] for l in app.api("GET", "/api/links?of=tag:lisbon-trip")[1]["links"]]
    check(st == 200 and said == [r], f"a picture's caption links to what it names ({said})")
    kite = next((i for i in app.api("GET", "/api/gallery/items?limit=2000&kind=video")[1]["items"]), None)
    if kite:
        st, v = app.api("PATCH", f"/api/files/{kite['r'][1:]}/description", {"summary": "The kite, [@Lisbon trip](/tags/lisbon-trip)"})
        check(st == 200 and "kite" in app.api("GET", f"/api/files/{kite['r'][1:]}")[1]["description"], f"a video's caption ({st})")
        said = sorted(l["ref"] for l in app.api("GET", "/api/links?of=tag:lisbon-trip")[1]["links"])
        check(said == sorted([r, kite["r"]]), f"and it links too ({said})")

    # favourites and the trash, which Files has
    liked = len([n for n in files if int(n[4:8]) % 11 == 0])
    v = until("Google's favourites", lambda: app.api("GET", "/api/gallery/explore")[1], lambda v: v["starred"] >= liked, 30, 1)
    check(v["starred"] == liked, f"Google's favourites are favourites here ({v['starred']} of {liked})")
    st, v = app.api("POST", "/api/files/trash", {"refs": [r]})
    check(st == 200 and v["done"] and not path.exists(), f"a photo goes to the trash ({v})")
    check(app.api("GET", "/api/gallery")[1]["photos"] == all_["photos"] - 1, "and off the page at once")
    st, v = app.api("POST", "/api/files/restore", {"refs": [r]})
    check(st == 200 and path.exists() and app.api("GET", "/api/gallery")[1]["photos"] == all_["photos"], f"and back ({v})")


class Web:
    def __init__(self, app, env):
        self.port = base.free_port()
        self.at = f"http://127.0.0.1:{self.port}"
        self.proc = subprocess.Popen([str(base.RUST), "ui", "--port", str(self.port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                                     cwd=str(base.WORK), stdout=open(base.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)

        def answers():
            try:
                return base.http("GET", self.at + "/", raw=True)[0]
            except OSError:
                return 0
        until("the web app answers", answers, lambda s: s == 200, 30)


def by_hand(app, at, shots):
    from playwright.sync_api import sync_playwright

    import a11y_check
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
        try:
            desktop(b, app, at, shots, a11y_check)
            phone(b, app, at, shots, a11y_check)
        finally:
            b.close()


def opened(b, app, at, **how):
    c = b.new_context(**how)
    page = c.new_page()
    page.bad = []
    page.on("pageerror", lambda e: page.bad.append(str(e)))
    page.goto(f"{at}/photos?token={app.token}")
    page.locator(".fu-phtile img").first.wait_for(timeout=30000)
    return page


def shot(page, shots, name):
    if shots:
        page.wait_for_timeout(700)
        page.screenshot(path=shots / f"{name}.png")


def axe(page, a11y, what):
    found = [f"{v['id']}: {v['nodes'][0]['target']} {v['nodes'][0]['why']}" for v in a11y.axe_run(page)]
    check(not found, f"WCAG 2.2 AA: {what} {found[:4]}")


def desktop(b, app, at, shots, a11y):
    page = opened(b, app, at, viewport={"width": 1440, "height": 900}, device_scale_factor=2)
    shot(page, shots, "photos")
    axe(page, a11y, "the page")
    n = page.locator(".fu-phtile").count()
    high = page.evaluate("document.documentElement.scrollHeight")
    check(n < 400 and high > 5000, f"the page has its whole length ({high}) and only what's in sight ({n} photos)")
    slider = page.get_by_role("slider", name="Date")
    slider.focus()
    page.keyboard.press("PageDown")
    page.wait_for_timeout(500)
    said = slider.get_attribute("aria-valuetext")
    check(str(TODAY.year - 1) in said, f"the slider goes to the year before ({said})")
    page.locator(".fu-phtile img").first.wait_for()
    shot(page, shots, "photos-slider")
    page.keyboard.press("Home")
    page.wait_for_timeout(400)

    # the viewer
    page.locator(".fu-phopen").nth(1).click()
    page.locator(".fu-vwstage img").wait_for()
    fits = page.evaluate("(() => { let r = document.querySelector('.fu-vwstage img').getBoundingClientRect(); return r.top >= -1 && r.bottom <= innerHeight + 1 && r.right <= innerWidth + 1; })()")
    check(fits, "a photo opens whole, a tall one too")
    first = page.url
    check("view=x" in first, "an open photo is in the address")
    shot(page, shots, "viewer")
    axe(page, a11y, "the viewer")
    page.keyboard.press("ArrowRight")
    page.wait_for_timeout(300)
    check(page.url != first, "the arrow goes to the next")
    page.keyboard.press("+")
    page.wait_for_timeout(200)
    check(page.locator(".fu-vwzoom").count() == 1, "zoomed")
    page.keyboard.press("0")
    page.keyboard.press("i")
    page.locator(".fu-vwinfo").wait_for()
    page.wait_for_timeout(1200)
    shot(page, shots, "viewer-details")
    axe(page, a11y, "the viewer with details")
    page.keyboard.press("i")
    # what's opened from an open photo is over it, not under it, and Enter in it does what its button does
    page.get_by_role("button", name="Add to an album").click()
    ask = page.get_by_role("dialog", name="Add to a collection")
    ask.get_by_text("A new collection").click()
    page.wait_for_timeout(500)
    over = ask.evaluate("e => { let r = e.getBoundingClientRect(); return e.contains(document.elementFromPoint(r.x + r.width / 2, r.y + 20)); }")
    check(over, "Add to an album opens over the photo")
    page.keyboard.type("From the viewer")
    page.keyboard.press("Enter")
    ask.wait_for(state="hidden")
    made = [a for a in app.api("GET", "/api/collections")[1] if a["name"] == "From the viewer"]
    check(len(made) == 1, f"and Enter makes the album ({made})")
    app.api("DELETE", f"/api/collections/{made[0]['id']}")
    page.wait_for_timeout(300)
    page.keyboard.press("e")
    page.locator(".fu-edpic img").wait_for()
    shot(page, shots, "editor")
    axe(page, a11y, "the editor")
    page.get_by_role("button", name="Square").click()
    page.get_by_role("button", name="Turn right").click()
    page.get_by_role("button", name="Light and colour").click()
    page.get_by_label("Warmth").fill("40")
    page.wait_for_timeout(600)
    shot(page, shots, "editor-colour")
    page.get_by_role("button", name="Save").click()
    page.locator(".fu-vwstage img").wait_for()
    page.wait_for_timeout(500)
    size = page.evaluate("(() => { let i = document.querySelector('.fu-vwstage img'); return [i.naturalWidth, i.naturalHeight]; })()")
    check(size[0] == size[1], f"saved as it was cut, square {size}")
    page.keyboard.press("Escape")
    page.wait_for_timeout(500)
    check(page.locator(".fu-viewer").count() == 0 and page.url.endswith("/photos"), "Esc closes it")

    # picking (what's looked at again after the edit stays in sight meanwhile)
    page.wait_for_timeout(2500)
    check(page.locator(".fu-phtile img").count() == page.locator(".fu-phtile").count() > 5, "every photo in sight is still there after the edit")
    page.locator(".fu-phtile").nth(0).hover()
    page.locator(".fu-phtile .fu-phcheck").nth(0).click()
    page.locator(".fu-phtile .fu-phopen").nth(6).click(modifiers=["Shift"])
    page.wait_for_timeout(200)
    check(page.get_by_text("7 picked").count() == 1, "one, then Shift to the seventh")
    shot(page, shots, "photos-picked")
    page.get_by_role("button", name="Album", exact=True).click()
    page.get_by_role("dialog").wait_for()
    page.keyboard.press("Escape")
    page.get_by_role("button", name="Pick none").click()

    # a favourite, the trash with Undo, and a link
    many = app.api("GET", "/api/gallery")[1]["photos"]
    page.locator(".fu-phopen").nth(3).click()
    page.locator(".fu-vwstage img").wait_for()
    page.get_by_role("button", name=re.compile("^(Not a f|F)avourite$")).wait_for()
    page.keyboard.press("f")
    page.wait_for_timeout(700)
    check(app.api("GET", "/api/gallery/explore")[1]["starred"] != 0, "F makes it a favourite")
    page.get_by_role("button", name="More", exact=True).last.click()
    page.get_by_role("menuitem", name="Share with a link").click()
    page.get_by_role("button", name="Make a link").wait_for()
    shot(page, shots, "viewer-link")
    page.get_by_role("button", name="Close", exact=True).last.click()
    page.wait_for_timeout(500)
    page.keyboard.press("Delete")
    page.get_by_role("button", name="Undo").wait_for()
    check(app.api("GET", "/api/gallery")[1]["photos"] == many - 1, "Delete puts it in the trash")
    page.get_by_role("button", name="Undo").click()
    page.wait_for_timeout(1500)
    check(app.api("GET", "/api/gallery")[1]["photos"] == many, "Undo brings it back")
    page.keyboard.press("Escape")
    page.locator(".fu-viewer").wait_for(state="detached")

    for show in ("people", "places", "albums"):
        page.goto(f"{at}/photos?show={show}")
        page.wait_for_timeout(900)
        shot(page, shots, f"photos-{show}")
    axe(page, a11y, "albums")
    page.locator(".fu-phshelf a").first.click()
    page.locator(".fu-phtile img").first.wait_for()
    check(page.locator("h1").inner_text() == "Weekend by the sea", "an album opens")
    check(not page.bad, f"no errors {page.bad[:2]}")
    page.context.close()


def phone(b, app, at, shots, a11y):
    page = opened(b, app, at, viewport={"width": 390, "height": 844}, device_scale_factor=3, is_mobile=True, has_touch=True)
    shot(page, shots, "phone-photos")
    check(page.evaluate("document.documentElement.scrollWidth <= window.innerWidth"), "nothing cut off at a phone's width")
    axe(page, a11y, "the page on a phone")
    page.locator(".fu-phopen").nth(2).tap()
    page.locator(".fu-vwstage img").wait_for()
    shot(page, shots, "phone-viewer")
    page.get_by_role("button", name="Edit").tap()
    page.locator(".fu-edpic img").wait_for()
    shot(page, shots, "phone-editor")
    axe(page, a11y, "the editor on a phone")
    check(not page.bad, f"no errors on a phone {page.bad[:2]}")
    page.context.close()


def clock_ahead(app, to):
    """A picture from a camera whose clock is nine hours ahead comes in once it's settled, not nine hours later."""
    was = app.api("GET", "/api/gallery")[1]["photos"]
    p = to / "Clock ahead.jpg"
    p.write_bytes(jpeg(scene(3, (1280, 960))))
    t = datetime.datetime.now().timestamp() + 9 * 3600
    os.utime(p, (t, t))
    v = until("the picture dated later than now", lambda: app.api("GET", "/api/gallery")[1], lambda v: v["photos"] > was, 260, 5)
    check(v["photos"] == was + 1, "a picture dated later than now is in the library")


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    work = base.WORK
    shutil.rmtree(work, ignore_errors=True)
    downloads = work / "Downloads"
    downloads.mkdir(parents=True)
    files, when = make_library(downloads)
    home, env = base.make_home()
    mine = work / "Phone"
    clip(mine)
    to = work / "Pictures/Photos from Google"
    app = base.App(env, home)
    app.start()
    web = None
    try:
        st, v = app.api("POST", "/api/photos/look", {"from": "google"})
        check(st == 200 and v["google"] and not v["apple"] and v["pictures"] == len(files) and v["albums"] == 1 and v["archived"] == 2 and v["parts_missing"] == [],
              f"Google's files found in Downloads and looked into: {len(files)} photos")
        st, v = app.api("POST", "/api/photos/start", {"from": "google", "paths": v["paths"]})
        check(st == 200 and v["work"]["from"] == "google", "started")
        v = until("brought over", lambda: app.api("GET", "/api/photos?from=google")[1], lambda s: not s["work"] and s["last"]["report"], 180, 1)
        r = v["last"]["report"]
        check(v["last"]["whole"] and r["here"] == len(files) and r["undated"] == 0 and v["last"]["to"] == str(to), f"all {r['here']} are here")
        check(app.api("GET", "/api/photos")[1]["last"] is None, "Apple's import is another one")
        part_two(app, home, files, when)
        shots = Path(os.environ["SHOTS"]) if os.environ.get("SHOTS") else None
        if shots:
            shots.mkdir(parents=True, exist_ok=True)
        web = Web(app, env)
        if os.environ.get("STAY") == "1":
            print(f"\nFusion stays at {web.at}/?token={app.token}  (api pid {app.proc.pid}, ui pid {web.proc.pid})")
            return
        by_hand(app, web.at, shots)
        clock_ahead(app, to)
    finally:
        if os.environ.get("STAY") != "1":
            web and web.proc.terminate()
            app.stop()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
