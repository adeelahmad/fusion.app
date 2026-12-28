"""Cameras, microphones and screens at once (ADR-158) end to end, with the real app (rust/app/target/release/fusion) on a
copy of the fixture's home. The devices are ffmpeg's own test pictures and tones, named in recorder.json, so nothing
of this computer's is opened:

- before: nothing is recorded, nothing is on, and a request that came through the tunnel can't start anything;
- in a browser: Capture > Cameras and screens, tick two cameras, a screen, two microphones and the computer's sound,
  see their pictures and levels, save them as a set, Record; the bar is on every other page; one device stops by
  itself and only its track ends; Pause, Go on, Stop and save;
- the file: one ordinary MP4 in <home>/added with every track named. Its library row and four lines of text are put
  in by hand (no speech models here); the notes on how it was made are then kept with it; its page shows the pictures side by side, one alone, and one microphone alone, in step with the player.

Run after `npm --prefix web run build` and `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/recorder_e2e.py [--shots FOLDER]
Its work is PARITY_FIXTURES/recorder-e2e, removed at the end unless KEEP=1."""
import importlib.util
import json
import os
import shutil
import signal
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("capture_e2e", HERE / "capture_e2e.py")
C = importlib.util.module_from_spec(spec)
spec.loader.exec_module(C)
C.WORK = C.FIXTURES / "recorder-e2e"
check, until = C.check, C.until
CHROME = os.environ.get("CHROME") or next((str(p) for p in Path("/opt/pw-browsers").glob("chromium-*/chrome-linux*/chrome")), None)
CALL = C.WORK / "call.wav"
SHOTS = Path(sys.argv[sys.argv.index("--shots") + 1]) if "--shots" in sys.argv else None


def made():
    def tone(hz, first):
        # (4 seconds near, 4 seconds far, each in turn: two people taking turns)
        return (f"lavfi:aevalsrc='sin(2*PI*{hz}*t)*(0.03+0.4*{'lt' if first else 'gte'}(mod(t,8),4))':s=48000:n=256,arealtime")
    return [
        dict(id="own:front", kind="camera", name="Front camera", size=[1280, 720], input="lavfi:testsrc2=s=1280x720:r=30,realtime"),
        dict(id="own:desk", kind="camera", name="Desk camera", size=[1280, 720], input="lavfi:smptehdbars=s=1280x720:r=30,realtime"),
        dict(id="own:screen", kind="screen", name="Main screen", size=[1920, 1080], input="lavfi:testsrc=s=1920x1080:r=15,realtime"),
        dict(id="own:sara", kind="microphone", name="Sara's microphone", input=tone(330, True)),
        dict(id="own:omar", kind="microphone", name="Omar's microphone", input=tone(550, False)),
        # (it ends after 12 seconds, and can't be opened again while its file is away: an unplugged device)
        dict(id="own:call", kind="sound", name="The computer's sound", input=f"lavfi:amovie={CALL},arealtime"),
    ]


def main():
    if not C.RUST.is_file():
        raise SystemExit(f"build the app first: {C.RUST}")
    if C.WORK.exists():
        shutil.rmtree(C.WORK)
    C.WORK.mkdir(parents=True)
    home, env = C.make_home()
    subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "sine=440:d=12:r=48000", str(CALL)], check=True)
    (home / "recorder.json").write_text(json.dumps({"sources": made()}))
    app = C.App(env, home)
    app.start()
    base = f"http://127.0.0.1:{app.port}"
    try:
        st, s = app.api("GET", "/api/recorder")
        check(st == 200 and s["state"] == "off" and not s["looks"] and s["here"] is True, "nothing is on before anyone presses")
        for path, body in (("/api/recorder/start", {"set": {"name": "", "sources": made()}}), ("/api/recorder/look", {"sources": made()})):
            st, _ = C.http("POST", base + path, body, {**app.headers(), "X-Fusion-Via": "tunnel"})
            check(st in (400, 401, 403), f"{path} through the tunnel is refused ({st})")
        port = C.free_port()
        web = subprocess.Popen([str(C.RUST), "ui", "--port", str(port), "--api", base], env=env, cwd=str(C.WORK),
                               stdout=open(C.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
        try:
            page = f"http://127.0.0.1:{port}"
            until("the web app answers", lambda: answers(page), bool, 30)
            browse(app, page, base, home)
        finally:
            web.send_signal(signal.SIGINT)
            web.wait(timeout=30)
    finally:
        app.stop()
    print(f"{len(C.PASSED)} ok, {len(C.FAILS)} failed")
    for f in C.FAILS:
        print("  FAIL", f)
    if not os.environ.get("KEEP") and not C.FAILS:
        shutil.rmtree(C.WORK)
    return 1 if C.FAILS else 0


def catalogue(home, file):
    """What transcribing it would leave (there are no speech models here): its row, and four lines by two speakers."""
    st, now = file.stat(), time.time()
    con = sqlite3.connect(home / "pytts.db", timeout=30)
    with con:
        mid = con.execute("INSERT INTO media(path, name, ext, dir, size, mtime_ns, ctime_ns, duration, format_name, codec, has_video, "
                          "first_seen, updated, dated) VALUES (?, ?, 'mp4', ?, ?, ?, ?, 18, 'mov,mp4,m4a', 'aac', 1, ?, ?, ?)",
                          (str(file), file.name, str(file.parent), st.st_size, st.st_mtime_ns, st.st_ctime_ns, now, now, now)).lastrowid
        con.execute("INSERT INTO results(media_id, kind, status, language, model, updated) VALUES (?, 'ok', 'ok', 'en', 'ggml-tiny.bin', ?)", (mid, now))
        for i, (t0, t1, who, text) in enumerate([(0.5, 3.3, "A", "Shall we start with the budget?"), (4.7, 7.3, "B", "Yes, I have the numbers here."),
                                                 (8.7, 11.3, "A", "Then the venue."), (12.7, 14.5, "B", "It's booked.")]):
            con.execute("INSERT INTO segments(media_id, idx, t0, t1, speaker, language, text) VALUES (?, ?, ?, ?, ?, 'en', ?)", (mid, i, t0, t1, who, text))
            con.execute("INSERT INTO turns(media_id, label, t0, t1) VALUES (?, ?, ?, ?)", (mid, who, t0, t1))
        for who in "AB":
            con.execute("INSERT INTO speakers(media_id, label, seconds, turns) VALUES (?, ?, 5, 2)", (mid, who))
    con.close()
    return mid


def answers(url):
    try:
        return C.http("GET", url + "/")[0] == 200
    except OSError:
        return False


def browse(app, base, api, home):
    from playwright.sync_api import sync_playwright
    errors = []

    def shot(page, name):
        if SHOTS:
            SHOTS.mkdir(parents=True, exist_ok=True)
            page.screenshot(path=str(SHOTS / f"{name}.png"))
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=CHROME, args=["--no-sandbox", "--no-proxy-server", "--autoplay-policy=no-user-gesture-required"])
        ctx = b.new_context(viewport={"width": 1440, "height": 1000}, device_scale_factor=2 if SHOTS else 1)
        page = ctx.new_page()
        page.set_default_timeout(15000)
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.goto(f"{base}/?token={app.token}", wait_until="networkidle")
        page.goto(f"{base}/capture")
        page.get_by_role("button", name="Cameras and screens Several at once").click()
        page.get_by_role("heading", name="Cameras and screens").wait_for()
        page.get_by_role("button", name="Front camera").wait_for()
        time.sleep(1)
        check(not app.api("GET", "/api/recorder")[1]["looks"], "opening the page turns nothing on")
        for s in made():
            page.get_by_role("button", name=s["name"], exact=True).click()
        live = until("live pictures and levels", lambda: app.api("GET", "/api/recorder")[1]["looks"],
                     lambda l: len(l) == 6 and all(x["pictures"] > 1 for x in l if x["kind"] in ("camera", "screen"))
                     and all(x["level"] > 0 for x in l if x["kind"] == "microphone"), 30)
        check(len(live) == 6, "all six are shown live")
        page.get_by_text("This computer", exact=False).last.wait_for(timeout=30000)
        check(page.locator(".fu-recpic img").count() == 3, "three live pictures on the page")
        page.get_by_role("button", name="Save these as a set").click()
        page.get_by_label("Name of the set").fill("Meeting")
        page.get_by_role("button", name="Save", exact=True).click()
        page.get_by_role("group", name="Your sets").get_by_role("button", name="Meeting", exact=True).wait_for()
        page.get_by_label("Who agreed? (optional)").fill("Sara, Omar")
        time.sleep(2)
        shot(page, "panel")
        page.get_by_role("button", name="Record", exact=True).click()
        r = until("recording", lambda: app.api("GET", "/api/recorder")[1], lambda s: s["state"] == "recording", 20)
        check(r["state"] == "recording" and len(r["tracks"]) == 6, "one press starts all six")
        away = CALL.rename(C.WORK / "away.wav")
        time.sleep(3)
        shot(page, "recording")
        page.goto(f"{base}/people")
        bar = page.get_by_role("region", name="Recording cameras and screens")
        bar.wait_for()
        check(bar.get_by_text("Recording", exact=True).count() == 1, "the bar says so on another page")
        shot(page, "bar")
        r = until("the one that stops", lambda: app.api("GET", "/api/recorder")[1], lambda s: any(t["lost"] for t in s["tracks"]), 20)
        check([t["id"] for t in r["tracks"] if t["lost"]] == ["own:call"] and r["state"] == "recording", "one device gone: the others go on, and it's said")
        bar.get_by_role("button", name="Show").click()
        time.sleep(1.5)
        shot(page, "unplugged")
        away.rename(CALL)
        r = until("it's back", lambda: app.api("GET", "/api/recorder")[1], lambda s: not any(t["lost"] for t in s["tracks"]), 20)
        check(not any(t["lost"] for t in r["tracks"]), "plugged in again, it's recorded again")
        now = page.get_by_role("region", name="Recording now")
        now.get_by_role("button", name="Pause").click()
        r = until("paused", lambda: app.api("GET", "/api/recorder")[1], lambda s: s["state"] == "paused", 10)
        check(r["state"] == "paused", "paused")
        st, _ = C.http("POST", api + "/api/recorder/resume", {}, {**app.headers(), "X-Fusion-Via": "tunnel"})
        check(st in (400, 401, 403), "going on is refused from elsewhere")
        time.sleep(2)
        page.get_by_role("button", name="Go on").click()
        until("recording", lambda: app.api("GET", "/api/recorder")[1], lambda s: s["state"] == "recording", 15)
        time.sleep(4)
        page.get_by_role("button", name="Stop and save").click()
        s = until("saved", lambda: app.api("GET", "/api/recorder")[1], lambda s: s["state"] == "off" and s["said"], 90)
        said = s["said"] or {}
        check(bool(said.get("saved")), f"saved: {said}")
        file = Path(said.get("path") or "/none")
        check(file.is_file() and file.parent == home / "added" and file.name.startswith("Meeting 20") and file.suffix == ".mp4", f"one file in added ({file.name})")
        page.get_by_text("Saved “", exact=False).wait_for()

        mid = catalogue(home, file) if file.is_file() else None
        if mid:
            tracks = app.api("GET", f"/api/files/{mid}/tracks")[1]["tracks"]
            names = [t["name"] for t in tracks]
            check(sorted(names) == sorted(["Everything"] + [x["name"] for x in made()]), f"every track is named ({names})")

            def notes():
                st, v = app.api("GET", f"/api/resources/m{mid}/metadata")
                return v["facts"].get("recorded") or {} if st == 200 else {}
            n = until("its notes", notes, bool, 30)
            check(n.get("how") == "camera" and n.get("agreed") == ["Sara", "Omar"]
                  and sorted(g["why"] for g in n.get("gaps", [])) == ["interrupted", "paused"], f"who agreed and what was missed are kept with it ({n})")
            page.goto(f"{base}/file/{mid}")
            box = page.get_by_role("region", name="Tracks")
            box.wait_for(timeout=30000)
            until("the other pictures", lambda: page.locator(".fu-trackpic video").count(), lambda c: c == 2, 30)
            page.get_by_role("button", name="Play the video").click()
            page.wait_for_timeout(5000)
            at = page.evaluate("""() => ({main: document.querySelector('video.fu-video').currentTime,
                rest: [...document.querySelectorAll('.fu-trackpic video')].map(v => v.currentTime)})""")
            check(at["main"] > 1 and len(at["rest"]) == 2 and all(abs(x - at["main"]) < 0.3 for x in at["rest"]), f"the pictures play in step ({at})")
            page.get_by_role("button", name="Who spoke at which microphone?").click()
            page.get_by_role("list", name="Who spoke at which microphone").wait_for()
            mics = {m["name"]: [x["speaker"] for x in m["speakers"]] for m in app.api("GET", f"/api/files/{mid}/voices-by-microphone")[1]["microphones"]}
            check(mics == {"Sara's microphone": ["A"], "Omar's microphone": ["B"]}, f"each speaker is put at their microphone ({mics})")
            page.locator(".fu-tracks").scroll_into_view_if_needed()
            shot(page, "tracks")
            page.get_by_role("group", name="Sound", exact=True).get_by_role("button", name="Sara's microphone").click()
            page.wait_for_timeout(3000)
            at = page.evaluate("""() => { let m = document.querySelector('video.fu-video'), o = document.querySelector('.fu-tracks > video');
                return {main: m.currentTime, muted: m.muted, one: o && o.currentTime, playing: o && !o.paused}; }""")
            check(at["muted"] and at["playing"] and abs(at["one"] - at["main"]) < 0.3, f"one microphone alone, in step ({at})")
            page.get_by_role("group", name="Sound", exact=True).get_by_role("button", name="Everything").click()
            check(page.evaluate("() => document.querySelector('video.fu-video').muted") is False, "everything is heard again")
            page.get_by_role("group", name="Picture", exact=True).get_by_role("button", name="Desk camera").click()
            page.wait_for_timeout(1500)
            check(page.locator(".fu-trackpic video").count() == 1 and not page.locator(".fu-screen").is_visible(), "one picture alone")
            shot(page, "one-picture")
        page.goto(f"{base}/capture/record")
        page.get_by_role("button", name="Meeting", exact=True).wait_for()
        time.sleep(1)
        check(not app.api("GET", "/api/recorder")[1]["looks"], "coming back turns nothing on")
        b.close()
    check(not errors, f"no errors on the pages {errors[:3]}")


if __name__ == "__main__":
    sys.exit(main())
