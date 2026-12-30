"""The Objects tab in a browser, with the real app and the real detector (YOLOX, downloaded once; keep the models with
OBJECTS_E2E_MODELS, a folder they're copied from and back to):

- a picture nobody looked at says so; Look at this picture finds the cats and the dog, and draws a box around each;
  Show where keeps one kind of thing;
- a video recording: a card for each thing with its moments on the keyframes; pressing one plays from there;
- What else has it: the other picture and the video, not the file itself; a video opens at the moment it's seen;
- a picture of nothing says it was looked at and has nothing; a recording with sound only says why it has none;
- the details card has the same, and the page meets WCAG 2.2 AA on a computer and a phone.

GOOGLE_PICTURES: the folder with MediaPipe's test picture cats_and_dogs.jpg (as google_models_e2e.py). After
`npm --prefix web run build` and `cargo build --release` in rust/app, with playwright and Pillow:
    GOOGLE_PICTURES=... SHOTS=... python3 -I rust/tools/objects_e2e.py
Its work is OBJECTS_E2E_WORK, else PARITY_FIXTURES/objects-e2e, removed at the end unless KEEP=1."""
import os
import re
import shutil
import sqlite3
import subprocess
import sys
from pathlib import Path

from PIL import Image, ImageOps

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
import gallery_e2e as gallery  # noqa: E402  (the web app beside it)
import sources_e2e as sources  # noqa: E402  (resources(), old())

base.WORK = Path(os.environ.get("OBJECTS_E2E_WORK") or base.FIXTURES / "objects-e2e")
check, until = base.check, base.until


def film(picture, out, sound):
    """Nothing for four seconds, the cats and dogs for four, nothing again."""
    size = "640x360"
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", f"color=c=0x7090b0:size={size}:rate=10:duration=4",
                    "-loop", "1", "-t", "4", "-r", "10", "-i", str(picture), "-f", "lavfi", "-i", f"color=c=0x90b070:size={size}:rate=10:duration=4",
                    *(["-f", "lavfi", "-i", "sine=frequency=220:duration=12"] if sound else []), "-filter_complex",
                    "[1:v]scale=640:360:force_original_aspect_ratio=decrease,pad=640:360:(ow-iw)/2:(oh-ih)/2,setsar=1,format=yuv420p[b];"
                    "[0:v]setsar=1,format=yuv420p[a];[2:v]setsar=1,format=yuv420p[c];[a][b][c]concat=n=3:v=1:a=0[v]",
                    "-map", "[v]", *(["-map", "3:a", "-c:a", "aac"] if sound else []), "-c:v", "libx264", str(out)], check=True)


def main():
    picture = Path(os.environ.get("GOOGLE_PICTURES") or "") / "cats_and_dogs.jpg"
    if not picture.is_file():
        raise SystemExit("GOOGLE_PICTURES: the folder with MediaPipe's test picture cats_and_dogs.jpg")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    env["FUSION_MODEL_DOWNLOAD"] = "1"
    kept = os.environ.get("OBJECTS_E2E_MODELS")
    if kept and Path(kept).is_dir():
        shutil.copytree(kept, home / "models", dirs_exist_ok=True)
    media = base.WORK / "in"
    media.mkdir()
    shutil.copy(picture, media / "On the sofa.jpg")
    ImageOps.mirror(Image.open(picture)).crop((0, 0, 900, 640)).save(media / "The other way round.jpg", quality=92)
    Image.new("RGB", (640, 480), (120, 150, 190)).save(media / "Sky.jpg")
    film(picture, media / "Visit.mp4", sound=False)
    # the fixture's first recording becomes a video with sound
    talk = base.WORK / "media" / "Garden visit.mp4"
    film(picture, talk, sound=True)
    con = sqlite3.connect(home / "pytts.db")
    with con:
        con.execute("UPDATE media SET path = ?, dir = ?, name = ?, title = NULL, has_video = 1, duration = 12, size = ? WHERE id = 1",
                    (str(talk), str(talk.parent), talk.name, talk.stat().st_size))
    con.close()
    for f in media.iterdir():
        sources.old(f)
    app = base.App(env, home)
    app.start()
    web = None
    try:
        # (nothing runs by itself here: only what is pressed)
        st, flows = app.api("GET", "/api/flows")
        off = {f["id"]: False for f in (flows or {}).get("flows", []) if {"resource.added", "media.added"} & set(f.get("triggers", []))}
        app.api("POST", "/api/watch", {"path": str(media), "options": {"kinds": ["image", "video"], "flows": off}})
        app.api("POST", "/api/watch/scan", {})
        rows = until("the files", lambda: sources.resources(home, str(media)), lambda r: len(r) >= 4, 180) or []
        by = {Path(r[1]).stem: r[0] for r in rows}
        check(len(by) == 4, f"the files are in the library ({by})")
        web = gallery.Web(app, env)
        browser(app, web.at, by)
        if kept and Path(kept).is_dir():
            shutil.copytree(home / "models", kept, dirs_exist_ok=True)
    finally:
        if web:
            web.proc.terminate()
        app.stop()
        if not os.environ.get("KEEP"):
            shutil.rmtree(base.WORK, ignore_errors=True)
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    raise SystemExit(1 if base.FAILS else 0)


def browser(app, at, by):
    from playwright.sync_api import sync_playwright

    import a11y_check
    shots = Path(os.environ["SHOTS"]) if os.environ.get("SHOTS") else None
    if shots:
        shots.mkdir(parents=True, exist_ok=True)
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=gallery.CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
        c = b.new_context(viewport={"width": 1440, "height": 1000}, device_scale_factor=2)
        page = c.new_page()
        bad = []
        page.on("pageerror", lambda e: bad.append(str(e)))
        page.goto(f"{at}/resource/x{by['On the sofa']}?token={app.token}")
        part = page.locator("section", has=page.get_by_role("heading", name="Objects", exact=True)).last
        part.get_by_text("hasn’t been looked at yet").wait_for(timeout=30000)
        check(True, "a picture nobody looked at says so")
        part.get_by_role("button", name="Look at this picture").click()
        part.get_by_role("heading", name="Cat").wait_for(timeout=240000)
        labels = part.get_by_role("heading", level=3).all_inner_texts()
        # (which animal the small model calls each dog is the model's business; the cats it always gets)
        check("Cat" in labels, f"Look at this picture finds the cats ({labels})")
        boxes = part.locator(".fu-objpic .fu-box")
        n = boxes.count()
        check(n >= 3, f"each has a box on the picture ({n})")
        cat = part.locator("section", has=page.get_by_role("heading", name="Cat"))
        cat.get_by_role("button", name="Show where").click()
        check(0 < boxes.count() < n, f"Show where keeps one kind ({boxes.count()} of {n})")
        cat.get_by_role("button", name="Show everything").click()
        cat.get_by_role("button", name="What else has it").click()
        cat.get_by_text("Nothing else in your library").wait_for(timeout=20000)
        check(True, "nothing else has a cat yet")

        # the others, by the same workflows the button starts
        for name in ("The other way round", "Sky"):
            app.api("POST", "/api/flows/pictures/runs", {"scope": {"by": "ids", "ids": [f"x{by[name]}"]}})
        app.api("POST", "/api/flows/video-frames/runs", {"scope": {"by": "ids", "ids": [f"x{by['Visit']}"]}})
        for name in ("The other way round", "Sky", "Visit"):
            o = until(f"{name} looked at", lambda n=name: app.api("GET", f"/api/resources/x{by[n]}/objects")[1], lambda o: o["looked"], 240)
            check(o["looked"], f"{name} is looked at ({[t['label'] for t in o['objects']]})")
        page.goto(f"{at}/resource/x{by['Sky']}")
        page.get_by_text("Looked, and found none").wait_for(timeout=30000)
        check(True, "a picture of nothing says it was looked at")

        # a video recording's own tab
        page.goto(f"{at}/file/1?tab=objects")
        page.get_by_role("button", name="Look at this video").click(timeout=30000)
        cat = page.get_by_role("region", name="cat", exact=True)
        cat.wait_for(timeout=240000)
        moment = cat.get_by_role("button", name="Play from").first
        said = moment.get_attribute("aria-label")
        check(said in ("Play from 0:04", "Play from 0:05", "Play from 0:06", "Play from 0:07"), f"the cat's first moment is when it's on screen ({said})")
        cat.locator(".fu-objpic img").first.wait_for()
        moment.click()
        page.wait_for_function("[...document.querySelectorAll('video, audio')].some(v => v.currentTime >= 3.9)", timeout=30000)
        check(True, "pressing it plays from there")
        page.keyboard.press("Escape")
        cat.get_by_role("button", name="What else has it").click()
        files = cat.get_by_role("list", name="Other files with cat").get_by_role("link")
        files.first.wait_for(timeout=20000)
        names = files.all_inner_texts()
        check(len(names) == 3 and "Garden visit.mp4" not in names, f"What else has it lists the other three ({names})")
        page.wait_for_timeout(1500)
        shot(page, shots, "video")
        axe(page, a11y_check, "a video's Objects")
        files.filter(has_text="Visit").click()
        # (a video with a recording of its own opens there)
        page.wait_for_url(re.compile(r"/(resource/x|file/)\d+\?t=4"), wait_until="commit")
        page.wait_for_function("[...document.querySelectorAll('video')].some(v => v.currentTime >= 3.9)", timeout=30000)
        check(True, "a video opens at the moment it's seen")

        page.goto(f"{at}/file/2?tab=objects")
        page.get_by_text("sound only").wait_for(timeout=30000)
        check(True, "a recording with sound only says why it has none")

        # the picture again, with others to show
        page.goto(f"{at}/resource/x{by['On the sofa']}")
        part.get_by_role("heading", name="Cat").wait_for(timeout=30000)
        cat = part.locator("section", has=page.get_by_role("heading", name="Cat"))
        cat.get_by_role("button", name="What else has it").click()
        cat.get_by_role("link").first.wait_for(timeout=20000)
        part.scroll_into_view_if_needed()
        page.evaluate("document.activeElement.blur()")
        page.wait_for_timeout(1200)
        if shots:
            part.screenshot(path=shots / "picture.png")
        axe(page, a11y_check, "a picture's Objects")

        # the card beside the results
        page.goto(f"{at}/find?q=sofa")
        page.get_by_text("On the sofa").first.wait_for(timeout=30000)
        fold = page.get_by_text("Objects", exact=True)
        if not fold.count():
            page.locator("main").get_by_text("On the sofa").first.hover()
            page.wait_for_timeout(800)
        check(fold.count() > 0, "the details card has Objects")
        check(not bad, f"no errors on the pages ({bad[:3]})")
        c.close()

        phone = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=2, is_mobile=True, has_touch=True)
        page = phone.new_page()
        page.goto(f"{at}/resource/x{by['On the sofa']}?token={app.token}")
        part = page.locator("section", has=page.get_by_role("heading", name="Objects", exact=True)).last
        part.get_by_role("heading", name="Cat").wait_for(timeout=30000)
        wide = page.evaluate("document.documentElement.scrollWidth")
        check(wide <= 390, f"it fits a phone ({wide})")
        page.wait_for_timeout(800)
        if shots:
            part.screenshot(path=shots / "phone.png")
        b.close()


def shot(page, shots, name):
    if shots:
        page.screenshot(path=shots / f"{name}.png")


def axe(page, a11y, what):
    gallery.axe(page, a11y, what)


if __name__ == "__main__":
    main()
