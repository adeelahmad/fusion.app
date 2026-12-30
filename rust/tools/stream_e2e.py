"""Long videos in pieces (HLS, ADR-212), end to end with the real app and a real browser, on a copy of the fixture's
home. Invented data only: FFmpeg's test picture and a tone, half an hour long, as an MKV no browser plays and as an MP4
every browser plays but too heavy for a weak connection.

- the lists: every quality no bigger than the video, every piece, and the pieces themselves; what isn't there is a 404;
- on the computer itself: the MKV plays with its picture within seconds and jumps to its 25th minute, and no copy of it
  is written; the MP4 plays as it is;
- from another device, over a connection of 1.2 Mbit/s (a small proxy here slows it): the MP4 plays in pieces, in a
  quality the connection carries, and goes on without stopping;
- a file that isn't a recording plays the same way;
- by a link: a visitor's page has no script and plays it by the browser's own player (Chrome, Safari);
- in the iPhone app, but for the screen (its own code, `try_phone`, with FFmpeg as the system's player): the app gives
  the player an address on the phone itself, every piece comes by a locked call, and a weak connection is noticed.

Run after `npm --prefix web run build`, `cargo build --release` in rust/app and `cargo build --release --example
try_phone` in rust/phone (with rust/app/target as CARGO_TARGET_DIR):
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/stream_e2e.py
Its work is STREAM_E2E_WORK, else PARITY_FIXTURES/stream-e2e, removed at the end unless KEEP=1. SHOTS=<folder> keeps
pictures of the pages."""
import http.client
import json
import os
import re
import shutil
import socket
import sqlite3
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
import phone_e2e as phones  # noqa: E402  (the phone app's code, and whoever carries its calls)

base.WORK = Path(os.environ.get("STREAM_E2E_WORK") or base.FIXTURES / "stream-e2e")
check, until = base.check, base.until
SHOTS = os.environ.get("SHOTS")
MINUTES = 30
SLOW = 1_200_000 / 8  # bytes a second


def film(out, *codecs):
    """Half an hour, quickly: twenty seconds made, then repeated as they are."""
    one = out.with_name("one" + out.suffix)
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=25:duration=20",
                    "-f", "lavfi", "-i", "sine=f=330:d=20", *codecs, "-t", "20", str(one)], check=True)
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-stream_loop", str(MINUTES * 3 - 1), "-i", str(one), "-c", "copy",
                    str(out)], check=True)
    one.unlink()


def catalogued(home, path):
    st = path.stat()
    con = sqlite3.connect(home / "pytts.db")
    with con:
        mid = con.execute("INSERT INTO media(path, name, ext, dir, size, mtime_ns, duration, has_video) "
                          "VALUES (?, ?, ?, ?, ?, ?, ?, 1)", (str(path), path.name, path.suffix[1:], str(path.parent),
                                                              st.st_size, st.st_mtime_ns, MINUTES * 60.0)).lastrowid
    con.close()
    return mid


class Slow(BaseHTTPRequestHandler):
    """Fusion as another device reaches it: another name, and a weak connection for what plays."""
    protocol_version = "HTTP/1.1"
    to = 0
    asked = []
    line = threading.Lock()

    def do_GET(self):
        self.asked.append(self.path)
        c = http.client.HTTPConnection("127.0.0.1", self.to, timeout=90)
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        keep = {k: v for k, v in self.headers.items() if k.lower() not in ("host", "connection", "origin", "referer", "accept-encoding")}
        c.request(self.command, self.path, body, {**keep, "Host": f"127.0.0.1:{self.to}"})
        r = c.getresponse()
        self.send_response(r.status)
        for k, v in r.getheaders():
            if k.lower() not in ("transfer-encoding", "connection"):
                self.send_header(k, v)
        self.send_header("Connection", "close")
        self.end_headers()
        self.close_connection = True
        media = self.path.startswith("/media/")
        try:
            while b := r.read1(16384):
                if media:
                    with self.line:  # (one line for everything that plays)
                        time.sleep(len(b) / SLOW)
                self.wfile.write(b)
        except OSError:
            pass
        c.close()

    do_POST = do_PUT = do_GET

    def log_message(self, *a):
        pass


NOW = """() => { let v = document.querySelector('video.fu-video, video');
  return {t: v.currentTime, wide: v.videoWidth, high: v.videoHeight, paused: v.paused, long: v.duration}; }"""


def plays(page, what, least=1.0, seconds=25, frm=0.0):
    began = time.time()
    v = until(what, lambda: page.evaluate(NOW), lambda v: v["t"] > frm + least and v["wide"] > 0, seconds, 0.1)
    check(v["t"] > frm + least and v["wide"] > 0, f"{what} ({time.time() - began:.1f} s to {v['t']:.1f}, {v['wide']}x{v['high']})")
    return v


def shot(page, name):
    if SHOTS:
        Path(SHOTS).mkdir(parents=True, exist_ok=True)
        page.screenshot(path=str(Path(SHOTS) / f"{name}.png"))


def browser(app, env, mkv, mp4, plain, link):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(base.WORK), stdout=open(base.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    Slow.to = port
    proxy = ThreadingHTTPServer(("127.0.0.1", 0), Slow)
    threading.Thread(target=proxy.serve_forever, daemon=True).start()
    site, away = f"http://127.0.0.1:{port}", f"http://fusion.test:{proxy.server_port}"
    chrome = next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium",
                               "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)

    def answers():
        try:
            return base.http("GET", site + "/")[0]
        except OSError:
            return None
    try:
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=[
                "--no-sandbox", "--disable-gpu", "--no-proxy-server", "--host-resolver-rules=MAP fusion.test 127.0.0.1"])
            page = b.new_page(viewport={"width": 1440, "height": 900})
            errors, asked = [], []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.on("request", lambda r: asked.append(r.url))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")

            page.goto(f"{site}/file/{mkv}", wait_until="networkidle")
            page.get_by_role("button", name="Play the video").click()
            v = plays(page, "on this computer, a video no browser plays has its picture", 1, 15)
            check(abs(v["long"] - MINUTES * 60) < 1, f"its whole length is known at once ({v['long']:.0f} s)")
            shot(page, "1-mkv")
            page.evaluate("document.querySelector('video.fu-video').currentTime = 1500")
            plays(page, "and it jumps to its 25th minute", 1, 15, 1500)
            check(page.get_by_text("Preparing video").count() == 0, "nothing is prepared first")

            del asked[:]
            page.goto(f"{site}/file/{mp4}", wait_until="networkidle")
            page.get_by_role("button", name="Play the video").click()
            plays(page, "one it does play")
            check(any("video=1" in u for u in asked) and not any("/stream/" in u for u in asked), "plays as it is")

            page.goto(f"{site}/resource/x{plain}", wait_until="networkidle")
            page.get_by_role("button", name=re.compile("^Play ")).first.click()
            plays(page, "a file nobody transcribed, in a format no browser plays", 1, 15)

            far = b.new_page(viewport={"width": 1440, "height": 900})
            far.on("pageerror", lambda e: errors.append(str(e)))
            far.goto(f"{away}/?token={app.token}", wait_until="networkidle")
            far.goto(f"{away}/file/{mp4}", wait_until="networkidle")
            del Slow.asked[:]
            far.get_by_role("button", name="Play the video").click()
            plays(far, "from another device, a heavy video on a weak connection", 1, 25)
            far.wait_for_timeout(4000)  # (it finds what the connection carries)
            a, began = far.evaluate(NOW), time.time()
            far.wait_for_timeout(15000)
            z = far.evaluate(NOW)
            went, took = z["t"] - a["t"], time.time() - began
            check(went > took * 0.93, f"goes on without stopping ({went:.1f} s of it in {took:.1f} s)")
            check(0 < z["high"] <= 480, f"in a quality the connection carries ({z['wide']}x{z['high']})")
            check(not any("video=1" in u for u in Slow.asked), "without asking for the original")
            shot(far, "2-far")
            far.close()

            guest = b.new_context(java_script_enabled=True, viewport={"width": 900, "height": 700}).new_page()
            guest.goto(f"http://127.0.0.1:{app.port}/s/{link}")
            check(guest.locator("script").count() == 0, "a visitor's page has no script")
            guest.evaluate("document.querySelector('video').muted = true; void document.querySelector('video').play()")
            plays(guest, "and plays the video no browser plays", 1, 20)
            shot(guest, "3-link")
            check(not errors, f"no errors on the pages ({errors[:4]})")
            b.close()
    finally:
        proxy.shutdown()
        web.terminate()
        web.wait(timeout=30)


class Weak(phones.Between):
    """The same connection for a phone: what Fusion answers comes at SLOW."""
    line = threading.Lock()

    def carry(self, a):
        b = socket.create_connection(("127.0.0.1", self.port))

        def one(x, y, slow):
            try:
                while d := x.recv(16384):
                    if slow:
                        with self.line:
                            time.sleep(len(d) / SLOW)
                    else:
                        self.asked.append(d)
                    y.sendall(d)
                y.shutdown(socket.SHUT_WR)
            except OSError:
                pass
        threading.Thread(target=one, args=(a, b, False), daemon=True).start()
        one(b, a, True)


def seen(at, seconds, start=0):
    """What a player gets from there: how many pictures, and how big."""
    r = subprocess.run(["ffmpeg", "-hide_banner", "-nostdin", *(["-ss", str(start)] if start else []), "-i", at, "-map", "0:v:0",
                        "-t", str(seconds), "-f", "null", "-"], capture_output=True, text=True, timeout=120)
    n = re.findall(r"frame=\s*(\d+)", r.stderr)
    size = re.search(r"Output #0.*?Video:.*?(\d{3,4}x\d{3,4})", r.stderr, re.S)
    long = re.search(r"Duration: (\d+):(\d+):(\d+)", r.stderr)
    return int(n[-1]) if n else 0, size and size[1], long and int(long[1]) * 3600 + int(long[2]) * 60 + int(long[3]), r.stderr[-300:]


class InTheApp:
    """A video the app plays, until it's closed."""

    def __init__(self, port, *words):
        self.p = subprocess.Popen([str(phones.PHONE), str(base.WORK / "phone"), f"127.0.0.1:{port}", "play", *words],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.is_ = json.loads(self.p.stdout.readline())

    def close(self):
        self.p.stdin.close()
        out = self.p.stdout.read()
        self.p.wait(timeout=30)
        return json.loads(out or "null")


def in_the_app(app, mkv, mp4, plain):
    """The iPhone app's own way to them, its calls carried by somebody between."""
    app.api("PUT", "/api/mesh", {"enabled": True})
    st, a = until("the mesh", lambda: app.api("POST", "/api/phones/pair", {}), lambda r: r[0] == 200, 20)
    phones.phone(app, "pair", a["pairing"]["url"])
    st, a = app.api("GET", "/api/phones")
    app.api("PATCH", f"/api/phones/{a['phones'][0]['id']}", {"library": True})
    phones.phone(app, "sync")
    port = phones.between(app).s.getsockname()[1]

    v = InTheApp(port, f"m{mkv}", "hear")
    check(v.is_["call"] == f"sound?id={mkv}" and v.is_["watch"] and not v.is_["film"], f"to hear, only the sound ({v.is_})")
    v.close()
    t = time.time()
    v = InTheApp(port, f"m{mkv}", "watch")
    check(v.is_["pieces"] and v.is_["film"] and v.is_["at"].startswith("http://127.0.0.1:"), f"to watch, in pieces ({v.is_['call']})")
    n, size, long, why = seen(v.is_["at"], 4)
    check(n >= 100 and long == MINUTES * 60, f"a video iPhones don't know has its picture, its whole length known ({n} pictures of {size}, {long} s, in {time.time() - t:.1f} s) {'' if n else why}")
    n, size, _, why = seen(v.is_["at"], 4, 1500)
    check(n >= 100, f"and it jumps to its 25th minute ({n} pictures) {'' if n else why}")
    st, _ = base.http("GET", re.sub(r"/[0-9a-f]{32}/", "/" + "0" * 32 + "/", v.is_["at"]))[:2]
    check(st == 404, f"another app on the phone that doesn't know its name finds nothing ({st})")
    v.close()
    st, s = app.api("GET", f"/api/files/{mkv}/video?peek=1")
    check(not s["making"] and not s["ready"], "no copy was begun")
    phones.nothing_read(app, "harbour", "mpegurl")
    v = InTheApp(port, f"x{plain}", "watch")
    n, _, _, why = seen(v.is_["at"], 2)
    check(v.is_["call"] == f"pieces?id=x{plain}" and n >= 50, f"a file nobody transcribed plays too ({n} pictures) {'' if n else why}")
    v.close()

    weak = Weak(app.port)
    v = InTheApp(weak.s.getsockname()[1], f"m{mp4}", "watch")
    check(v.is_["pieces"], "a heavy one comes in pieces though iPhones play it")
    at = v.is_["at"].replace("index.m3u8", "240.m3u8")
    n, size, _, why = seen(at, 18)
    carries = v.close()["carries"]
    check(n >= 450 and 300_000 < carries < 1_300_000, f"the app knows what a weak connection carries ({carries / 1e6:.2f} Mbit/s of 1.2) {'' if n else why}")


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    media = base.WORK / "media"
    film(media / "Harbour walk.mkv", "-c:v", "mpeg4", "-q:v", "6", "-c:a", "mp2")
    film(media / "Harbour walk.mp4", "-c:v", "libx264", "-preset", "ultrafast", "-b:v", "5M", "-c:a", "aac")
    shutil.copy(media / "Harbour walk.mkv", media / "Spare tape.mkv")
    app = base.App(env, home)
    app.start()  # (the catalogue brought up to this build)
    app.stop()
    mkv, mp4 = catalogued(home, media / "Harbour walk.mkv"), catalogued(home, media / "Harbour walk.mp4")
    con = sqlite3.connect(home / "pytts.db")
    with con:
        plain = con.execute("INSERT INTO resources(uid, kind, origin, path, name, mime, first_seen, updated) VALUES "
                            "('e2e-plain', 'video', 'found', ?, 'Spare tape.mkv', 'video/x-matroska', 0, 0)",
                            (str(media / "Spare tape.mkv"),)).lastrowid
    con.close()
    app = base.App(env, home)
    app.start()
    try:
        st, v = app.api("GET", f"/api/files/{mkv}/video?stream=1")
        check(v["stream"] == f"/media/{mkv}/stream/index.m3u8" and not v["ready"] and not v["making"],
              f"it plays in pieces, and no copy is begun ({v})")
        at = f"/media/{mkv}/stream"
        st, q = app.raw(f"{at}/index.m3u8")
        q = q.decode()
        check(st == 200 and re.findall(r"RESOLUTION=(\S+?),", q) == ["854x480", "426x240", "1280x720"] or "852x480" in q,
              f"the qualities, none bigger than the video ({re.findall(r'RESOLUTION=([0-9x]+)', q)})")
        st, one = app.raw(f"{at}/480.m3u8")
        check(one.count(b"#EXTINF:") == MINUTES * 10 and b"#EXT-X-ENDLIST" in one, f"every piece is listed ({one.count(b'#EXTINF:')})")
        t = time.time()
        st, ts = app.raw(f"{at}/480-200.ts")
        check(st == 200 and ts[:1] == b"G" and len(ts) % 188 == 0, f"a piece from its middle ({len(ts)} bytes in {time.time() - t:.2f} s)")
        for bad in ("1080.m3u8", "480-300.ts", "x.ts"):
            check(app.raw(f"{at}/{bad}")[0] == 404, f"{bad} isn't there")
        st, r = app.raw(f"/api/resources/x{plain}/stream/index.m3u8")
        check(st == 200 and b"480.m3u8" in r, "a file that isn't a recording has them too")
        shared = base.WORK / "shared"  # (a folder of Fusion's, for documents alone: nothing is transcribed)
        shared.mkdir()
        os.link(media / "Harbour walk.mkv", shared / "Harbour walk.mkv")
        app.api("POST", "/api/watch", {"path": str(shared), "options": {"kinds": ["document"]}})
        st, v = app.api("POST", "/api/files/share", {"path": str(shared / "Harbour walk.mkv"), "days": 1})
        check(st == 200, f"shared by a link ({st} {v})")
        in_the_app(app, mkv, mp4, plain)
        browser(app, env, mkv, mp4, plain, v["made"]["id"])
        left = [p for p in (base.WORK / "cache").rglob("*") if p.suffix in (".mp4", ".ts")]
        check(not left, f"nothing of them was written to the disk ({left})")
        busy = subprocess.run(["pgrep", "-c", "-f", "mpegts pipe:1"], capture_output=True, text=True).stdout.strip()
        check(int(busy or 0) <= 3, f"few are being made at once ({busy})")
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
