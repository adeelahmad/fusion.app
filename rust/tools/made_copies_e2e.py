"""Copies made from a recording (ADR-166), end to end with the real app on a copy of the fixture's home: a video made
here with ffmpeg and catalogued with a short transcript (an email address said in it), then, over the API, each of the
workflows "Make a copy" runs, with the choices made for that run alone: subtitles drawn in and as a track, faces and
private words hidden, split into parts, smaller, only its sound; its quiet parts; the copies listed, served with
ranges, deleted (and made again). With Playwright, the recording's page: the menu, the dialog, the Copies panel, a copy
played and deleted, no errors.

A face is only followed for real when E2E_FACE names a picture with one (this repository has none): it's moved across
the video, and must not be found again in the copy. The words on the screen are read with the OCR models, fetched on
first use: with E2E_OCR=1. "Follow what I press" needs E2E_THING, a cut-out picture of a thing (a PNG you can see
through round it, taller than wide), and FUSION_MEDIAPIPE_DIR: it's pressed in one picture and followed across the video.

Run after `npm --prefix web run build` and `cargo build --release` in rust/app:
    python3 rust/tools/made_copies_e2e.py
Its work is rust/app/target/made-copies-e2e, removed at the end unless KEEP=1."""
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import time
import urllib.request
from pathlib import Path

os.environ.setdefault("VIDEO_E2E_WORK", str(Path(__file__).resolve().parents[2] / "rust/app/target/made-copies-e2e"))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import video_e2e as v  # noqa: E402  (its app, fixtures and checks; the work folder is set above)

WORK, ROOT, check = v.WORK, v.ROOT, v.check
CHROME = os.environ.get("CHROME") or next((c for c in ("/opt/pw-browsers/chromium", "/usr/bin/chromium") if os.path.exists(c)), None)
FACE = os.environ.get("E2E_FACE")
THING = os.environ.get("E2E_THING")
OCR = os.environ.get("E2E_OCR") == "1"
v.LINES[:] = [
    (0.5, 3.0, "S1", "Hello and welcome, everyone."),
    (3.5, 6.5, "S2", "Write to amina.khan@example.com about it"),
    (7.0, 9.5, "S1", "The budget is next."),
]


def film(path):
    """Twelve seconds, 640x360: a moving pattern, then two seconds of black with no sound; the face, if there is one,
    walks across it, and an address stays written on it."""
    look = "[0:v][1:v]concat=n=2:v=1:a=0[a]"
    inputs = ["-f", "lavfi", "-i", "gradients=size=640x360:rate=15:duration=10:speed=0.05:seed=4", "-f", "lavfi", "-i",
              "color=c=black:size=640x360:rate=15:duration=2", "-f", "lavfi", "-i", "sine=frequency=330:duration=10"]
    last = "a"
    if FACE:
        inputs += ["-loop", "1", "-t", "10", "-i", FACE]
        look += f";[3:v]scale=200:-1[f];[{last}][f]overlay=x=40+t*30:y=60:eof_action=pass:enable='lt(t,10)'[b]"
        last = "b"
    elif THING:
        inputs += ["-loop", "1", "-t", "10", "-i", THING]
        look += f";[3:v]scale=-1:220[f];[{last}][f]overlay=x=40+t*30:y=60:eof_action=pass:enable='lt(t,10)'[b]"
        last = "b"
    if OCR:
        look += (f";[{last}]drawtext=text='sara.malik@example.com':x=20:y=310:fontsize=30:fontcolor=white:box=1:"
                 "boxcolor=black:enable='between(t,2,8)',drawtext=text='Team meeting':x=400:y=20:fontsize=30:"
                 "fontcolor=white:box=1:boxcolor=black[c]")
        last = "c"
    v.ffmpeg(*inputs, "-filter_complex", look + ";[2:a]apad=whole_dur=12[s]", "-map", f"[{last}]", "-map", "[s]",
             "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20", "-c:a", "aac", "-metadata", "title=Secret", str(path))


def post(app, path, body, method="POST"):
    req = urllib.request.Request(f"http://127.0.0.1:{app.port}{path}", method=method, data=json.dumps(body).encode(),
                                 headers={"Authorization": f"Bearer {app.token}", "X-Fusion": "1", "Content-Type": "application/json"})
    try:
        with v.OPEN.open(req, timeout=60) as r:
            return r.status, json.loads(r.read())
    except urllib.error.HTTPError as e:
        return e.code, v.jload(e.read())


def run(app, flow, mid, params=None, seconds=180):
    """A workflow run over the recording to its end: (its state, its items)."""
    s, d = post(app, f"/api/flows/{flow}/runs", {"scope": {"by": "ids", "ids": [f"m{mid}"]}, "params": params or {}})
    if s != 200 or "run" not in d:
        check(False, f"{flow} started ({s} {d})")
        return "failed", []
    at = f"/api/flows/runs/{d['run']}"
    end = v.until(f"{flow} ends", lambda: v.jload(app.get(at)[2]).get("run") or {},
                  lambda r: r.get("state") in ("done", "failed", "cancelled"), seconds) or {}
    items = v.jload(app.get(at + "/items")[2]).get("items", [])
    bad = [i["error"] for i in items if i.get("error")]
    check(end.get("state") == "done" and not bad, f"{flow} {params or ''} made it ({end.get('state')} {bad})")
    if not end:
        print("  ", json.dumps(v.jload(app.get(at)[2]).get("run")), json.dumps(items), json.dumps(v.jload(app.get("/api/flows/runs")[2]))[:3000])
    return end.get("state"), items


def copies(app, mid, kind):
    d = v.jload(app.get(f"/api/resources/m{mid}/derivatives?kind={kind}")[2])
    return d.get("derivatives", [])


def saved(app, d, name):
    status, h, body = app.get(d["url"])
    out = WORK / name
    out.write_bytes(body)
    check(status == 200 and len(body) == d["size"] and h.get("content-type") == d["mime"], f"{name} is served ({status}, {d['mime']})")
    return out


def picture(path, t):
    o = subprocess.run(["ffmpeg", "-v", "error", "-ss", str(t), "-i", str(path), "-frames:v", "1", "-pix_fmt", "rgb24",
                        "-f", "rawvideo", "-"], capture_output=True, check=True)
    return o.stdout


def loud(path, a, long):
    o = subprocess.run(["ffmpeg", "-hide_banner", "-ss", str(a), "-t", str(long), "-i", str(path), "-vn", "-af",
                        "volumedetect", "-f", "null", "-"], capture_output=True, text=True, check=True)
    return float(o.stderr.split("mean_volume:")[1].split()[0])


def apart(a, b, box):
    """The mean difference of two pictures inside a box."""
    x, y, w, h = box
    n = s = 0
    for r in range(y, y + h):
        i = (r * 640 + x) * 3
        s += sum(abs(p - q) for p, q in zip(a[i:i + w * 3], b[i:i + w * 3]))
        n += w * 3
    return s / n


def length(path):
    return float(v.probe(path)["format"]["duration"])


def pressed_part(app, mid, src):
    """The thing is pressed once, three seconds in, and followed before and after."""
    marks = [{"t": 3.0, "places": [[200 / 640, 170 / 360, True]]}]
    for how in ("blur", "black"):
        run(app, "video-spotlight", mid, {"spotlight": {"marks": marks, "how": how}}, 600)
        made = saved(app, copies(app, mid, "spotlight")[0], f"spotlight-{how}.mp4")
        for t in (1.0, 3.0, 8.0):
            a, b = picture(src, t), picture(made, t)
            on = apart(a, b, (int(40 + t * 30) + 45, 130, 50, 70))
            off = apart(a, b, (560, 20, 60, 60))
            print(f"  {how} at {t}: {on:.1f} on it, {off:.1f} off it")
            check(on > off * 2 if how == "blur" else on * 4 < off, f"{how} is on the thing at {t} s ({on:.1f}, {off:.1f} off it)")


def api_part(app, mid, src):
    if THING and not FACE:
        pressed_part(app, mid, src)
    run(app, "video-subtitles", mid, {"subtitles": {"size": "large", "names": True}})
    d = copies(app, mid, "subtitled,subtitles")
    check(sorted(x["kind"] for x in d) == ["subtitled", "subtitles"], "the video with subtitles and its .srt")
    made = saved(app, next(x for x in d if x["kind"] == "subtitled"), "subtitled.mp4")
    low = (60, 290, 520, 60)
    on, off = apart(picture(src, 1.5), picture(made, 1.5), low), apart(picture(src, 6.8), picture(made, 6.8), low)
    check(on > off * 3 and on > 8, f"words over the picture while they're said ({on:.1f}, {off:.1f} between lines)")
    words = saved(app, next(x for x in d if x["kind"] == "subtitles"), "subtitled.srt").read_text()
    check("Video Host: Hello and welcome, everyone." in words, "the .srt has the lines, with who speaks")
    run(app, "video-subtitles", mid, {"subtitles": {"how": "track"}})
    made = saved(app, copies(app, mid, "subtitled")[0], "track.mp4")
    kinds = [s["codec_type"] for s in v.probe(made)["streams"]]
    check(kinds == ["video", "audio", "subtitle"], f"as a track: {kinds}")

    run(app, "video-script-subtitles", mid, {"match": {"text": "HELLO, and welcome everyone!\nNobody ever says these words here."},
                                             "subtitles": {"how": "track"}})
    d = next(x for x in copies(app, mid, "subtitles"))
    words = saved(app, d, "script.srt").read_text()
    check("HELLO, and welcome everyone!" in words and "Nobody" not in words, f"your own text, timed by what is said ({words[:60]!r})")
    run(app, "loudness", mid)
    d = v.jload(app.get(f"/api/resources/m{mid}")[2])
    volume = next((f["data"]["loudness"] for f in d.get("facts", []) if "loudness" in f["data"]), {})
    check(-60 < (volume.get("lufs") or 0) < -5, f"how loud it is ({volume})")

    s, d = post(app, "/api/flows/video-blur/runs", {"scope": {"by": "ids", "ids": [f"m{mid}"]}, "params": {"nope": {}}})
    check(s != 200 or "problems" in d or "error" in d, f"a setting for a node that isn't there is refused ({s} {str(d)[:90]})")
    t0 = time.time()
    run(app, "video-blur", mid, {"blur": {"text": "private" if OCR else "none", "faces": bool(FACE)}}, 600)
    d = copies(app, mid, "redacted")
    made = saved(app, d[0], "redacted.mp4")
    print(f"  blurred 12 s in {time.time() - t0:.1f} s: {d[0]['data']}")
    check(d[0]["data"]["silenced"] == 1 and loud(made, 5.0, 0.8) < -60 < loud(made, 1.0, 1.0), "the address said is silenced, the rest isn't")
    check("Secret" not in json.dumps(v.probe(made)), "the original's metadata isn't in it")
    if FACE:
        for t in (0.2, 3.0, 5.1, 9.5):
            box = (int(40 + t * 30) + 60, 80, 80, 80)
            check(apart(picture(src, t), picture(made, t), box) > 12, f"the face is hidden at {t} s ({apart(picture(src, t), picture(made, t), box):.1f})")
    if OCR:
        box = (30, 312, 300, 26)
        for t in (2.1, 5.0, 7.9):
            check(apart(picture(src, t), picture(made, t), box) > 15, f"the address on the screen is hidden at {t} s ({apart(picture(src, t), picture(made, t), box):.1f})")
        check(apart(picture(src, 5), picture(made, 5), (400, 20, 170, 30)) < 6, "the words that aren't private stay")

    run(app, "split-recording", mid, {"where": {"minutes": 600, "break_minutes": 0.005}})
    d = sorted(copies(app, mid, "part"), key=lambda x: x["key"])
    check(len(d) == 3 and all(x["data"]["title"] for x in d), f"split at each pause: {[x['data'].get('title') for x in d]}")
    run(app, "cut-by-words", mid, {"cut": {"lines": [[3.5, 6.5]]}})
    d = copies(app, mid, "cut")
    made = saved(app, d[0], "cut.mp4")
    check(abs(length(made) - 8.5) < 0.2 and abs(d[0]["data"]["seconds"] - 8.5) < 0.1, f"a line left out, with its picture and the pause after it ({length(made)} s)")
    check(apart(picture(src, 8), picture(made, 4.5), (100, 100, 300, 150)) < 8, "the sound and the picture after the cut are the ones that followed")
    run(app, "cut-by-words", mid, {"cut": {"lines": [[7, 9.5]], "keep": "these"}})
    check(len(copies(app, mid, "cut")) == 2, "another choice of lines is another copy")
    run(app, "video-convert", mid, {"convert": {"size": "480", "max_mb": 1}})
    made = saved(app, copies(app, mid, "converted")[0], "small.mp4")
    check(made.stat().st_size < 1_000_000 and abs(length(made) - 12) < 0.3, f"under 1 MB ({made.stat().st_size})")
    run(app, "video-convert", mid, {"convert": {"keep": "sound"}})
    made = saved(app, copies(app, mid, "sound")[0], "sound.m4a")
    check([s["codec_type"] for s in v.probe(made)["streams"]] == ["audio"], "only its sound")
    run(app, "video-larger", mid, {"larger": {"scale": 2}})
    made = saved(app, copies(app, mid, "enlarged")[0], "larger.mp4")
    big = next(s for s in v.probe(made)["streams"] if s["codec_type"] == "video")
    check((big["width"], big["height"]) == (1280, 720) and abs(length(made) - 12) < 0.3, f"twice as large ({big['width']} by {big['height']})")
    check(big.get("color_space") == "smpte170m", f"it says what its colours mean, so they don't shift ({big.get('color_space')})")
    run(app, "video-quiet-parts", mid, {"cues": {"silent_s": 1}})
    d = v.jload(app.get(f"/api/resources/m{mid}")[2])
    cues = next((f["data"]["cues"] for f in d.get("facts", []) if "cues" in f["data"]), {})
    check(abs(cues.get("black_s", 0) - 2) < 0.4 and abs(cues.get("silent_s", 0) - 2) < 0.4, f"the black and silent end is found ({cues})")

    # a range of a copy, then the copy deleted and made again
    d = copies(app, mid, "converted")[0]
    status, h, body = app.get(d["url"], {"Range": "bytes=0-31"})
    check(status == 206 and body[4:8] == b"ftyp", f"a copy plays with ranges ({status})")
    s, gone = post(app, f"/api/resources/m{mid}/derivatives/{d['id']}", {}, "DELETE")
    check(s == 200 and gone["bytes"] == d["size"] and not copies(app, mid, "converted"), f"deleted, {gone.get('bytes')} bytes freed")
    run(app, "video-convert", mid, {"convert": {"size": "480", "max_mb": 1}})
    check(len(copies(app, mid, "converted")) == 1, "asked for again, it's made again")
    check(src.stat().st_size == ORIGINAL, "the original is as it was")


def page_part(app, env, mid):
    from playwright.sync_api import sync_playwright
    port = v.free_port()
    web = subprocess.Popen([str(v.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"],
                           env=env, cwd=str(WORK), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    base = f"http://127.0.0.1:{port}"
    try:
        v.wait("the web app answers", lambda: v.fetch(base + "/")[0] == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1500, "height": 1000}, device_scale_factor=2)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{base}/file/{mid}?token={app.token}", wait_until="networkidle")
            page.get_by_role("button", name="Make a copy").click()
            items = page.get_by_role("menuitem").all_inner_texts()
            check(len(items) == 8, f"the menu: {items}")
            page.screenshot(path=str(SHOTS / "menu.png"))
            page.get_by_role("menuitem", name="With faces and private text blurred").click()
            page.locator("[role=dialog]:not([data-exiting])").last.wait_for()
            page.wait_for_timeout(500)
            page.screenshot(path=str(SHOTS / "blur.png"))
            page.get_by_role("button", name="Cancel").click()
            if THING and not FACE:
                page.get_by_role("button", name="Make a copy").click()
                page.get_by_role("menuitem", name="With something blurred").click()
                shown = page.get_by_label("The video to press on")
                shown.wait_for()
                page.wait_for_function("document.querySelector('video[aria-label=\"The video to press on\"]').readyState > 1")
                make = page.get_by_role("button", name="Create", exact=True)
                check(make.is_disabled(), "nothing to make before something is pressed")
                box = shown.bounding_box()
                page.mouse.click(box["x"] + box["width"] * 110 / 640, box["y"] + box["height"] * 170 / 360)
                page.get_by_text("Thing 1, at").wait_for(timeout=5000)
                page.wait_for_timeout(400)
                page.screenshot(path=str(SHOTS / "press.png"))
                make.click()
                page.get_by_text("The copy is ready").wait_for(timeout=300000)
                made = saved(app, copies(app, mid, "spotlight")[0], "spotlight-page.mp4")
                src = next(WORK.glob("*Team meeting.mp4"))
                x = int(40 + 5 * 30) + 45
                check(apart(picture(src, 5), picture(made, 5), (x, 130, 50, 70)) > 5, "what was pressed on the page is blurred in the copy")
            page.get_by_role("button", name="Make a copy").click()
            page.get_by_role("menuitem", name="Without some of its words").click()
            make = page.get_by_role("button", name="Create", exact=True)
            check(make.is_disabled(), "nothing to cut before a line is picked")
            page.get_by_role("row", name="The budget is next.").click()
            page.get_by_text("1 line left out").wait_for(timeout=5000)
            page.get_by_text("Shorten long silences").click()
            page.wait_for_timeout(400)
            page.screenshot(path=str(SHOTS / "cut.png"))
            make.click()
            page.get_by_text("The copy is ready").wait_for(timeout=60000)
            d = copies(app, mid, "cut")
            check(len(d) == 3, "the lines picked on the page are cut")
            page.get_by_text("The copy is ready").wait_for(state="detached", timeout=20000)
            page.get_by_role("button", name="Make a copy").click()
            page.get_by_role("menuitem", name="With subtitles").click()
            page.get_by_text("Say who is speaking").click()
            page.wait_for_timeout(300)
            page.screenshot(path=str(SHOTS / "subtitles.png"))
            page.get_by_role("button", name="Create", exact=True).click()
            page.get_by_text("The copy is ready").wait_for(timeout=60000)
            card = page.get_by_role("region", name="With subtitles")
            card.wait_for(timeout=10000)
            card.get_by_role("button", name="Play").click()
            page.wait_for_timeout(2000)
            check(page.evaluate("[...document.querySelectorAll('video')].some(v => v.src.includes('/derivatives/') && v.currentTime > 0.3)"), "the copy plays on the page")
            card.scroll_into_view_if_needed()
            page.screenshot(path=str(SHOTS / "copies.png"))
            card.get_by_role("button", name="Delete").click()
            page.get_by_role("alertdialog").get_by_role("button", name="Delete").click()
            page.get_by_text("freed").wait_for(timeout=10000)
            page.wait_for_timeout(500)
            check(card.count() == 0, "deleted on the page")
            card = page.get_by_role("region", name="Enlarged")
            card.get_by_role("button", name="Compare").click()
            page.wait_for_timeout(1500)
            card.get_by_role("button", name="Play both").click()
            page.wait_for_timeout(2500)
            at = page.evaluate("[...document.querySelectorAll('video[aria-label]')].filter(v => ['Before', 'After'].includes(v.ariaLabel)).map(v => v.currentTime)")
            check(len(at) == 2 and at[1] > 0.5 and abs(at[0] - at[1]) < 0.3, f"before and after play together ({at})")
            card.get_by_role("button", name="Pause").click()
            card.scroll_into_view_if_needed()
            page.screenshot(path=str(SHOTS / "compare.png"))
            # the player's bar on another page: the sound's shape under its slider
            page.goto(f"{base}/file/{mid}?token={app.token}", wait_until="networkidle")
            page.get_by_role("button", name="Play", exact=True).first.click()
            page.wait_for_timeout(1200)
            page.evaluate("history.pushState({}, '', '/browse'); dispatchEvent(new PopStateEvent('popstate'))")
            bar = page.get_by_role("region", name="Player")
            bar.wait_for(timeout=10000)
            page.locator(".fu-pwave[data-shown]").wait_for(timeout=10000)
            before = page.locator("audio").evaluate_all("a => a.length")
            box = bar.get_by_role("slider", name="Position").bounding_box()
            page.mouse.click(box["x"] + box["width"] * 0.6, box["y"] + box["height"] / 2)
            page.wait_for_timeout(600)
            at = float(bar.get_by_role("slider", name="Position").input_value())
            check(6 <= at <= 9, f"a click on the waveform goes there ({at} s, {before} audio)")
            page.screenshot(path=str(SHOTS / "miniplayer.png"))
            check(not errors, f"no errors on the page ({errors})")
            b.close()
    finally:
        web.terminate()
        web.wait()


ORIGINAL = 0
SHOTS = Path(os.environ.get("SHOTS") or WORK)


def main():
    global ORIGINAL
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    SHOTS.mkdir(parents=True, exist_ok=True)
    home = WORK / "home"
    shutil.copytree(ROOT / "rust/fixture/home", home, ignore=shutil.ignore_patterns("logs", "web.token"))
    src = WORK / "2026-12-27 Team meeting.mp4"
    film(src)
    ORIGINAL = src.stat().st_size
    con = sqlite3.connect(home / "pytts.db")
    with con:
        mid = v.catalogue(con, src)
    con.close()
    env = {k: x for k, x in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
    env.update(PYTTS_HOME=str(home), TZ="UTC", LANG="C.UTF-8", NO_PROXY="127.0.0.1,localhost")
    app = v.App(env)
    app.start()
    try:
        api_part(app, mid, src)
        page_part(app, env, mid)
    finally:
        app.stop()
        check("panicked" not in (WORK / "app.log").read_text(errors="replace"), "the app didn't panic")
        if os.environ.get("KEEP") != "1":
            shutil.rmtree(WORK, ignore_errors=True)
    print(f"\n{len(v.PASSED)} passed, {len(v.FAILS)} failed" + (": " + "; ".join(v.FAILS) if v.FAILS else ""))
    sys.exit(1 if v.FAILS else 0)


if __name__ == "__main__":
    main()
