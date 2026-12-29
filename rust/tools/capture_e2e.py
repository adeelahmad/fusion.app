"""Screen capture and video keyframes end to end (unit SC, ADR-045) with the real app (rust/app/target/release/fusion)
on a copy of the fixture's home. The screen is ffmpeg's test picture (capture.json's `source`), so no display or
permission is needed:

- before: capture is off (GET /api/capture), nothing is recorded, no capture folder;
- started (POST /api/capture/start): files of a few seconds are recorded into <home>/capture/screen/<day>/ and handed
  on: without sound (this test picture, or the microphone off) each is catalogued as a video resource at once
  (resource.added; with sound it goes to the watcher to be transcribed, as any recording), and the built-in flow
  `video-frames` keeps its keyframes (GET /api/resources/x<id>/frames: JPEGs, in time order, served);
- paused: nothing new is recorded until resumed; stopped: capture.json says off and recording ends;
- a person's frames: the fixture's budget meeting given keyframes by hand (a derivative row at a spoken line's time)
  answers GET /api/resources/frames?person=Ali.

Run after `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/capture_e2e.py
Its work is CAPTURE_E2E_WORK, else PARITY_FIXTURES/capture-e2e (PARITY_FIXTURES defaults to $HOME/scratch/fixtures),
removed at the end unless KEEP=1."""
import json
import os
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RELEASE = ROOT / "rust/app/target/release"
RUST = RELEASE / "fusion" if (RELEASE / "fusion").is_file() else RELEASE / "pytts"
FIXTURES = Path(os.environ.get("PARITY_FIXTURES") or Path.home() / "scratch/fixtures")
WORK = Path(os.environ.get("CAPTURE_E2E_WORK") or FIXTURES / "capture-e2e")
OPEN = urllib.request.build_opener(urllib.request.ProxyHandler({}))
FAILS, PASSED = [], []


def check(ok, what):
    (PASSED if ok else FAILS).append(what)
    print(("ok   " if ok else "FAIL ") + what, flush=True)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def http(method, url, body=None, headers=None, raw=False):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(url, data=data, method=method, headers={**(headers or {}), "Content-Type": "application/json"})
    try:
        with OPEN.open(req, timeout=60) as r:
            b = r.read()
            return r.status, (b if raw else b.decode("utf-8", "replace"))
    except urllib.error.HTTPError as e:
        b = e.read()
        return e.code, (b if raw else b.decode("utf-8", "replace"))


def until(what, get, ok, seconds=120, every=0.5):
    end = time.time() + seconds
    last = None
    while time.time() < end:
        last = get()
        if ok(last):
            return last
        time.sleep(every)
    print(f"     (waited {seconds}s for {what}; last: {str(last)[:400]})")
    return last


class App:
    def __init__(self, env, home):
        self.env, self.home, self.port, self.proc, self.token = env, home, free_port(), None, ""

    def start(self):
        self.log = self.home.parent / "app.log"
        out = open(self.log, "a")
        self.proc = subprocess.Popen([str(RUST), "api", "--port", str(self.port)], env=self.env, cwd=str(self.home.parent),
                                     stdout=out, stderr=subprocess.STDOUT)
        tok = self.home / "web.token"
        for _ in range(300):
            time.sleep(0.1)
            if tok.is_file():
                self.token = tok.read_text().strip()
                try:  # (the token is there a moment before anything listens)
                    if self.api("GET", "/api/info")[0] == 200:
                        return
                except urllib.error.URLError:
                    pass
        raise SystemExit(f"the app didn't start: see {self.log}")

    def headers(self):
        return {"Authorization": f"Bearer {self.token}", "X-Fusion": "1"}

    def api(self, method, path, body=None):
        status, text = http(method, f"http://127.0.0.1:{self.port}{path}", body, self.headers())
        try:
            return status, json.loads(text) if text else None
        except ValueError:
            return status, text

    def raw(self, path):
        return http("GET", f"http://127.0.0.1:{self.port}{path}", None, self.headers(), raw=True)

    def stop(self):
        if self.proc and self.proc.poll() is None:
            self.proc.send_signal(signal.SIGINT)
            try:
                self.proc.wait(timeout=60)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()


FONT = Path("/usr/share/fonts/truetype/crosextra/Carlito-Regular.ttf" if sys.platform != "darwin" else
            "/System/Library/Fonts/Supplemental/Arial.ttf")


def make_home():
    home = WORK / "home"
    shutil.copytree(ROOT / "rust/fixture/home", home, ignore=shutil.ignore_patterns("logs", "web.token", "*-wal", "*-shm"))
    media = WORK / "media"
    media.mkdir()
    for f in (ROOT / "rust/fixture/media").iterdir():
        if f.suffix in (".wav", ".mp3"):
            shutil.copy(f, media / f.name)
    con = sqlite3.connect(home / "pytts.db")
    with con:
        for mid, path in con.execute("SELECT id, path FROM media").fetchall():
            con.execute("UPDATE media SET path = ?, dir = ? WHERE id = ?", (str(media / Path(path).name), str(media), mid))
    con.close()
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
    tmp = os.environ.get("TMPDIR") or str(Path.home() / "scratch/tmp")
    env.update(PYTTS_HOME=str(home), PYTTS_CACHE=str(WORK / "cache"), HOME=str(WORK), TZ="UTC", LANG="C.UTF-8",
               NO_PROXY="127.0.0.1,localhost", TMPDIR=tmp, TMP=tmp, TEMP=tmp, FUSION_SETTINGS_STORE="file",
               FUSION_SECRET_STORE="file", FUSION_MODEL_DOWNLOAD="0")
    # the OCR models (fusion-vision's pinned ONNX files) copied in when FUSION_TEST_OCRS_DIR has them; never downloaded
    ocrs = os.environ.get("FUSION_TEST_OCRS_DIR")
    if ocrs and FONT.is_file():
        (home / "models/ocrs").mkdir(parents=True)
        for name in ("text-detection.onnx", "text-recognition.onnx"):
            shutil.copy(Path(ocrs) / name, home / "models/ocrs" / name)
    return home, env


def main():
    if not RUST.is_file():
        raise SystemExit(f"build the app first: {RUST}")
    if WORK.exists():
        shutil.rmtree(WORK)
    WORK.mkdir(parents=True)
    home, env = make_home()
    app = App(env, home)
    app.start()
    try:
        st, c = app.api("GET", "/api/capture")
        check(st == 200 and c["settings"]["on"] is False and c["status"]["state"] == "off", "capture is off until started")
        check(not (home / "capture").exists(), "nothing recorded before it's started")
        st, f = app.api("GET", "/api/flows/video-frames")
        check(st == 200 and f["flow"]["triggers"] == ["media.added", "resource.added", "manual"], "the built-in flow video-frames is there")

        reading = (home / "models/ocrs").is_dir()
        source = "lavfi:testsrc2=size=640x360:rate=2"
        if reading:
            source = (f"lavfi:color=c=white:size=640x360:rate=2,drawtext=fontfile={FONT}:text='Quarterly budget review'"
                      ":fontsize=40:fontcolor=black:x=40:y=60")
        st, c = app.api("POST", "/api/capture/start", {"segment_min": 0.1, "fps": 2, "source": source})
        check(st == 200 and c["settings"]["on"] is True, "started")
        c = until("recording", lambda: app.api("GET", "/api/capture")[1], lambda c: c["status"]["state"] == "recording", 30)
        check(c["status"]["state"] == "recording", "recording")
        files = until("two files", lambda: sorted((home / "capture/screen").rglob("screen-*.mkv")), lambda fs: len(fs) >= 2, 60)
        check(len(files) >= 2, f"files of a few seconds in the capture folder ({len(files)})")

        def recorded():
            con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
            try:
                return con.execute("SELECT id, path, kind FROM resources WHERE path LIKE ? ORDER BY id",
                                   (f"%{os.sep}capture{os.sep}screen{os.sep}%",)).fetchall()
            except sqlite3.OperationalError:
                return []
            finally:
                con.close()
        rows = until("the files catalogued", recorded, lambda r: len(r) >= 1, 60)
        check(len(rows) >= 1 and all(r[2] == "video" for r in rows), f"each silent file catalogued as a video ({len(rows)})")
        if rows:
            rid = rows[0][0]

            def frames():
                st, v = app.api("GET", f"/api/resources/x{rid}/frames")
                return v if st == 200 else {"frames": [], "said": v}
            v = until("keyframes", frames, lambda v: len(v.get("frames", [])) >= 1, 120)
            fr = v.get("frames", [])
            check(len(fr) >= 1, f"video-frames kept its keyframes ({len(fr)})")
            if fr:
                times = [x["t0"] for x in fr]
                check(times == sorted(times), "in time order")
                st, body = app.raw(fr[0]["url"])
                check(st == 200 and body[:2] == b"\xff\xd8", "a keyframe is served as a JPEG")
            st, runs = app.api("GET", "/api/flows/runs?flow=video-frames")
            check(st == 200, "the flow's runs are listed")
            if reading:
                # the text on the screen, read from the keyframes, is searchable at the frame's time
                def found():
                    st, v = app.api("GET", "/api/resources/search?q=budget")
                    return [h for h in (v.get("hits", v.get("results", [])) if st == 200 else [])
                            if h.get("text_kind") == "ocr"]
                hits = until("the screen's text", found, lambda h: len(h) >= 1, 180)
                check(len(hits) >= 1 and hits[0].get("t0") is not None, f"OCR on keyframes: 'budget' found on screen ({len(hits)})")
                con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
                n = con.execute("SELECT COUNT(*) FROM derivatives o JOIN derivatives f ON f.id = o.parent_id "
                                "WHERE o.kind = 'ocr' AND f.kind = 'keyframe' AND o.resource_id = f.resource_id").fetchone()[0]
                con.close()
                check(n >= 1, f"each frame's OCR is kept under its keyframe ({n})")
            else:
                print("skip OCR: FUSION_TEST_OCRS_DIR or the font isn't here")

        st, c = app.api("POST", "/api/capture/pause", {})
        c = until("paused", lambda: app.api("GET", "/api/capture")[1], lambda c: c["status"]["state"] == "paused", 30)
        check(c["status"]["state"] == "paused" and c["status"]["until"] is None, "paused until resumed")
        n = len(list((home / "capture/screen").rglob("screen-*.mkv")))
        time.sleep(8)
        check(len(list((home / "capture/screen").rglob("screen-*.mkv"))) == n, "nothing new while paused")
        app.api("POST", "/api/capture/resume")
        c = until("recording again", lambda: app.api("GET", "/api/capture")[1], lambda c: c["status"]["state"] == "recording", 30)
        check(c["status"]["state"] == "recording", "resumed")
        st, c = app.api("POST", "/api/capture/stop")
        c = until("off", lambda: app.api("GET", "/api/capture")[1], lambda c: c["status"]["state"] == "off", 30)
        check(c["status"]["state"] == "off" and json.loads((home / "capture.json").read_text())["on"] is False, "stopped, and saved off")
        st, _ = app.api("PUT", "/api/capture", {"fps": 0})
        check(st == 400, "bad settings refused")

        # a person's frames: keyframes put on the budget meeting (recording 2) at Ali's and Unknown 1's lines
        con = sqlite3.connect(home / "pytts.db")
        with con:
            con.execute("INSERT OR IGNORE INTO resources(uid, kind, origin, media_id, first_seen, updated) "
                        "VALUES ('e2e-m2', 'audio', 'found', 2, 0, 0)")
            rid = con.execute("SELECT id FROM resources WHERE media_id = 2").fetchone()[0]
            for t in (1.0, 4.0):
                con.execute("INSERT INTO derivatives(resource_id, kind, key, producer, t0, mime, created) "
                            "VALUES (?, 'keyframe', ?, 'video.keyframes@1', ?, 'image/jpeg', 0)", (rid, f"t={t:010.3f}", t))
        con.close()
        st, v = app.api("GET", "/api/resources/frames?person=Ali")
        check(st == 200 and [x["key"] for x in v.get("frames", [])] == ["t=000001.000"] and bool(v["frames"][0]["line"]),
              "a person's frames: what was on screen while Ali spoke")
    finally:
        app.stop()
    print(f"\n{len(PASSED)} passed, {len(FAILS)} failed")
    if FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
