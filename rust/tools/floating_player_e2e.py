"""The floating player and the media keys, end to end with the real app on a copy of the fixture's home. Invented data
only: the fixture's launch planning made into a video, and a sound and a video nobody transcribed.

- on a recording's page its own player shows; scrolled out of sight, the floating one does, the picture in it;
- on another page it plays on; it's dragged, sent to the next corner, moved with the arrow keys, made small, and is
  there again after a reload;
- a plain sound and a plain video play in the same player, on their pages and after leaving them;
- what the page tells the system: the title, playing or paused, the position; and what each media key does, Next and
  Previous through the list it was played from;
- where there's a session bus and a display (Linux; run it under xvfb-run), the system's own media controls (MPRIS,
  what a desktop's media keys call) see the title and pause, play and skip it for real.

Run after `npm --prefix web run build` and `cargo build --release` in rust/app, with a Python that has Playwright:
    TMPDIR=$HOME/scratch/tmp xvfb-run -a python3 -I rust/tools/floating_player_e2e.py
SHOTS=<folder> keeps pictures of it. Its work is PARITY_FIXTURES/floating-e2e, removed at the end unless KEEP=1."""
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
import player_e2e as player  # noqa: E402  (the recording as a video)

base.WORK = base.FIXTURES / "floating-e2e"
check, until = base.check, base.until
SHOTS = os.environ.get("SHOTS")

# what the page tells the system, and the handlers it gives it, kept to look at and to press
SPY = """(() => {
  const s = navigator.mediaSession, keep = window.__keys = {on: {}, at: null};
  const set = s.setActionHandler.bind(s), pos = s.setPositionState.bind(s);
  s.setActionHandler = (a, f) => { keep.on[a] = f; set(a, f); };
  s.setPositionState = p => { keep.at = p || null; pos(p); };
})()"""
STATE = """() => { const v = document.querySelector('video.fu-video'), s = navigator.mediaSession; return {
  time: v?.currentTime ?? -1, paused: v?.paused ?? true, src: v?.getAttribute('src') || '', width: v?.videoWidth || 0,
  where: v?.parentElement?.className || '', controls: !!v?.controls, title: s.metadata?.title || '', state: s.playbackState,
  keys: Object.keys(window.__keys.on).filter(k => window.__keys.on[k]), at: window.__keys.at}; }"""


def plain_files(home, work):
    """A sound and a video that aren't recordings in the catalogue: their resources, by name."""
    sound, video = work / "media" / "Rain on the roof.mp3", work / "media" / "Garden tour.mp4"
    ff = ["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i"]
    subprocess.run([*ff, "sine=frequency=330:duration=90", str(sound)], check=True)
    subprocess.run([*ff, "testsrc2=size=640x360:rate=10:duration=90", "-f", "lavfi", "-i", "sine=frequency=440:duration=90",
                    "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-movflags", "+faststart", str(video)], check=True)
    con = sqlite3.connect(home / "pytts.db")
    out = {}
    with con:
        for f, kind, mime in ((sound, "audio", "audio/mpeg"), (video, "video", "video/mp4")):
            out[kind] = con.execute("INSERT INTO resources(uid, kind, origin, path, name, title, ext, mime, size, first_seen, updated) "
                                    "VALUES (?, ?, 'found', ?, ?, ?, ?, ?, ?, 0, 0)",
                                    (f"e2e-{kind}-plain", kind, str(f), f.name, f.stem, f.suffix[1:], mime, f.stat().st_size)).lastrowid
    con.close()
    return out


def system_bus():
    """A session bus of its own, for the system's media controls (None where there's none, or no display)."""
    if not (shutil.which("dbus-daemon") and shutil.which("dbus-send") and os.environ.get("DISPLAY")):
        return None, None
    proc = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address"], stdout=subprocess.PIPE, text=True)
    return proc, proc.stdout.readline().strip()


def dbus(address, *args):
    r = subprocess.run(["dbus-send", f"--bus={address}", "--print-reply", *args], capture_output=True, text=True, timeout=10)
    return r.stdout if r.returncode == 0 else r.stderr


def browser(app, env, work, plain):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(work), stdout=open(work / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium",
                               "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)
    bus, address = system_bus()

    def up():
        try:
            return base.http("GET", site + "/")[0]
        except OSError:
            return None
    try:
        until("the web app answers", up, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, headless=address is None,
                                  env={**os.environ, **({"DBUS_SESSION_BUS_ADDRESS": address} if address else {})},
                                  args=["--no-sandbox", "--disable-gpu", "--no-proxy-server", "--autoplay-policy=no-user-gesture-required"],
                                  ignore_default_args=["--mute-audio"])
            ctx = b.new_context(viewport={"width": 1360, "height": 860}, device_scale_factor=2 if SHOTS else 1)
            ctx.add_init_script(SPY)
            page = ctx.new_page()
            page.set_default_timeout(15000)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            st = lambda: page.evaluate(STATE)  # noqa: E731
            floating = page.locator(".fu-floating")

            def wait(what, look, seconds=15):
                end = time.time() + seconds
                while time.time() < end:
                    if look():
                        return check(True, what)
                    page.wait_for_timeout(100)
                shot("failed")
                return check(False, f"{what} ({st()})")

            def shot(name):
                if SHOTS:
                    Path(SHOTS).mkdir(parents=True, exist_ok=True)
                    page.screenshot(path=str(Path(SHOTS) / f"{name}.png"))

            def axed(what):
                axe = Path(__file__).resolve().parents[2] / "web/node_modules/axe-core/axe.min.js"
                if axe.is_file():
                    page.evaluate(axe.read_text())
                    bad = page.evaluate("async () => (await axe.run('.fu-floating')).violations.map(v => v.id + ': ' + v.nodes[0].html.slice(0, 120))")
                    check(not bad, f"{what} is accessible ({bad})")

            def key(action, **details):
                page.evaluate("([a, d]) => window.__keys.on[a]({action: a, ...d})", [action, details])

            def plays_on(what):
                a = st()["time"]
                page.wait_for_timeout(700)
                s = st()
                check(not s["paused"] and s["time"] > a + 0.3, f"{what} ({a:.1f} -> {s['time']:.1f})")

            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            # on its own page
            page.goto(f"{site}/file/1")
            page.get_by_role("button", name="Play the video").click()
            wait("the video plays on its page's screen", lambda: st()["where"] == "fu-screen-slot" and st()["width"] and st()["time"] > 0.3)
            check(floating.count() == 0, "nothing floats while its own player is in sight")
            page.evaluate("window.scrollTo(0, document.documentElement.scrollHeight)")
            wait("scrolled away, the player floats with the picture", lambda: floating.count() == 1 and st()["where"] == "fu-corner-slot")
            plays_on("it plays on")
            shot("1-scrolled")
            page.evaluate("window.scrollTo(0, 0)")
            wait("scrolled back, the picture is in the page", lambda: floating.count() == 0 and st()["where"] == "fu-screen-slot")

            # what the system hears
            s = st()
            check(s["title"].endswith("Launch planning") and s["state"] == "playing", f"the system gets its title ({s['title']}, {s['state']})")
            check(s["at"] and s["at"]["duration"] > 60, f"... and its length ({s['at']})")
            key("pause")
            wait("the pause key pauses", lambda: st()["paused"] and st()["state"] == "paused")
            key("play")
            wait("the play key plays on", lambda: not st()["paused"] and st()["state"] == "playing")
            key("seekto", seekTime=40)
            wait("a place picked in Now Playing", lambda: 39.9 <= st()["time"] < 43 and st()["at"]["position"] >= 39.9)
            key("nexttrack")
            wait("with nothing next, Next skips 30 seconds", lambda: 69.5 <= st()["time"] < 74)
            key("previoustrack")
            wait("... and Previous goes 15 back", lambda: 54 <= st()["time"] < 60)

            if address:
                names = dbus(address, "--dest=org.freedesktop.DBus", "/", "org.freedesktop.DBus.ListNames")
                who = re.search(r'"(org\.mpris\.MediaPlayer2\.[^"]+)"', names)
                check(bool(who), "the system's media controls list it")
                if who:
                    to = [f"--dest={who.group(1)}", "/org/mpris/MediaPlayer2"]
                    told = dbus(address, *to, "org.freedesktop.DBus.Properties.Get", "string:org.mpris.MediaPlayer2.Player", "string:Metadata")
                    check("Launch planning" in told, "... by its title")
                    dbus(address, *to, "org.mpris.MediaPlayer2.Player.PlayPause")
                    wait("the system's play/pause key pauses it", lambda: st()["paused"])
                    # (the key does what the system's own idea of it asks for, which follows a moment later)
                    wait("... and the system says so", lambda: "Paused" in dbus(
                        address, *to, "org.freedesktop.DBus.Properties.Get", "string:org.mpris.MediaPlayer2.Player", "string:PlaybackStatus"))
                    dbus(address, *to, "org.mpris.MediaPlayer2.Player.PlayPause")
                    wait("... and plays it", lambda: not st()["paused"])
                    t = st()["time"]
                    dbus(address, *to, "org.mpris.MediaPlayer2.Player.Previous")
                    wait("the system's Previous key", lambda: st()["time"] < t - 10)
            else:
                print("     (no display or session bus: the system's own media controls aren't tried)")

            # elsewhere
            page.get_by_role("link", name="Library").first.click()
            wait("on another page it floats", lambda: floating.count() == 1 and st()["where"] == "fu-corner-slot")
            plays_on("playing on")
            shot("2-library")
            axed("the floating player")
            at = floating.bounding_box()
            check(at["x"] + at["width"] > 1300 and at["y"] + at["height"] > 800, f"bottom right to begin with ({at})")
            page.mouse.move(at["x"] + 200, at["y"] + 100)  # (by its picture)
            page.mouse.down()
            page.mouse.move(at["x"] + 100, at["y"] - 100, steps=5)
            page.mouse.move(at["x"] - 100, at["y"] - 160, steps=5)
            page.mouse.up()
            page.wait_for_timeout(200)
            now = floating.bounding_box()
            check(abs(now["x"] - (at["x"] - 300)) < 4 and abs(now["y"] - (at["y"] - 260)) < 4 and "/resources" in page.url,
                  f"dragged where it's wanted, and not opened ({now}, {page.url})")
            shot("3-dragged")
            page.mouse.move(now["x"] + 200, now["y"] + 100)
            page.mouse.down()
            page.mouse.move(3000, 3000, steps=4)
            page.mouse.up()
            now = floating.bounding_box()
            check(now["x"] + now["width"] <= 1360 and now["y"] + now["height"] <= 860, f"it can't be dragged out of the window ({now})")
            grip = page.get_by_role("button", name=re.compile("^Move the player"))
            corners = []
            for _ in range(4):
                grip.click()
                page.wait_for_timeout(80)
                c = floating.bounding_box()
                corners.append((round(c["x"]), round(c["y"])))
            check(len(set(corners)) == 4, f"its handle goes round the corners ({corners})")
            grip.press("ArrowUp")
            page.wait_for_timeout(80)
            check(round(floating.bounding_box()["y"]) == corners[-1][1] - 24, "the arrow keys move it")
            page.get_by_role("button", name="Make the player small").click()
            check(floating.get_by_role("slider").count() == 0, "small: the slider goes")
            shot("4-small")
            axed("the small one")
            kept = floating.bounding_box()
            page.get_by_role("button", name="Close the picture (the sound goes on)").click()
            wait("the picture closed, the sound goes on", lambda: page.locator(".fu-corner").count() == 0 and not st()["paused"])
            page.get_by_role("button", name="Stop and close the player").click()
            wait("closed: the system hears of nothing playing", lambda: floating.count() == 0 and st()["state"] == "none" and not st()["title"])

            # the list it was played from
            page.goto(f"{site}/resources?tab=all")
            rows = page.locator(".fu-rowplay")
            wait("recordings to play in the library", lambda: rows.count() >= 2)
            rows.first.click()
            wait("one plays, the player where and how it was left", lambda: floating.count() == 1 and not st()["paused"])
            check(abs(floating.bounding_box()["x"] - kept["x"]) < 3 and floating.get_by_role("slider").count() == 0, "(kept)")
            page.get_by_role("button", name="Show all of the player").click()
            first = st()["title"]
            wait("Next in the list is there", lambda: page.get_by_role("button", name="Next in the list").count() == 1)
            page.get_by_role("link", name="Home", exact=True).first.click()
            key("nexttrack")
            wait("the Next key plays the next in that list, from any page", lambda: st()["title"] not in ("", first) and st()["time"] > 0.2 and not st()["paused"])
            shot("5-next")
            key("previoustrack")
            wait("Previous goes back to the first", lambda: st()["title"] == first and not st()["paused"])

            # files nobody transcribed
            page.goto(f"{site}/resource/x{plain['audio']}")
            page.get_by_role("button", name="Play Rain on the roof").click()
            wait("a plain sound plays", lambda: st()["time"] > 0.3 and st()["title"] == "Rain on the roof")
            check(floating.count() == 0, "(its own player is in sight)")
            shot("6-plain-sound")
            page.get_by_role("link", name="Library").first.click()
            wait("and floats elsewhere", lambda: floating.count() == 1)
            plays_on("playing on")
            page.locator(".fu-ptitle").click()
            wait("its title goes back to its page", lambda: page.url.endswith(f"/resource/x{plain['audio']}") and floating.count() == 0)
            page.goto(f"{site}/resource/x{plain['video']}")
            page.get_by_role("button", name="Play Garden tour").click()
            wait("a plain video plays on its page, with the browser's controls", lambda: st()["where"] == "fu-screen-slot" and st()["width"] and st()["controls"])
            shot("7-plain-video")
            page.get_by_role("link", name="Library").first.click()
            wait("and floats elsewhere, without them", lambda: st()["where"] == "fu-corner-slot" and not st()["controls"])
            plays_on("playing on")

            # a phone
            page.set_viewport_size({"width": 390, "height": 800})
            page.wait_for_timeout(400)
            c, tabs = floating.bounding_box(), page.locator(".fu-tabbar").bounding_box()
            check(c["x"] >= 0 and c["x"] + c["width"] <= 390 and c["y"] + c["height"] <= tabs["y"], f"on a phone, over the tabs ({c})")
            check(page.evaluate("document.documentElement.scrollWidth") <= 390, "nothing hangs over the side")
            shot("8-phone")
            check(not errors, f"no errors on the pages ({errors[:4]})")
            b.close()
    finally:
        web.terminate()
        web.wait(timeout=30)
        if bus:
            bus.terminate()


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    app = base.App(env, home)
    app.start()  # (the catalogue brought up to this build: resources)
    app.stop()
    video = player.make_video(home, base.WORK)
    con = sqlite3.connect(home / "pytts.db")
    with con:
        st = os.stat(video)
        con.execute("UPDATE media SET path = ?, name = ?, ext = 'mp4', has_video = 1, size = ?, mtime_ns = ? WHERE id = 1",
                    (str(video), video.name, st.st_size, st.st_mtime_ns))
    con.close()
    plain = plain_files(home, base.WORK)
    app = base.App(env, home)
    app.start()
    try:
        browser(app, env, base.WORK, plain)
    finally:
        app.stop()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        raise SystemExit(f"see {app.log}")
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
