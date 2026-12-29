"""Video on a recording's page (2026-12-02), end to end with the real app (rust/app/target/release/fusion) on a copy of
the fixture's home. Four tiny videos are made with ffmpeg (lavfi testsrc and sine) and catalogued beside the fixture's
recordings with a short transcript each: an MP4 the browser plays as it is, an MKV and an AVI that need the watching
copy, and a damaged file whose copy can't be made; and two on a remote (the repo's fake rclone, its serve http). Over
the API: ranged requests on the original, the copy made in the background (making, then ready; a failure said, and
again=1 trying again), the captions read as WebVTT, the poster a JPEG, the guard, the sound without video=1 as it was,
and the remote ones streamed (ranges) or copied from there. Then, with Playwright (python3's), the pages in headless
Chrome: a <video> that plays (its time moves) with its captions track, the transcript seeking it and the line
playing marked, the picture in a corner elsewhere while it plays on (closed: the sound goes on), back on its page,
"Preparing video…" while a copy is made, a video played from search results as sound only, one media element all
along, and no errors on the pages.

Run after `npm --prefix web run build` and `cargo build --release` in rust/app:
    python3 rust/tools/video_e2e.py
Its work (the home, the videos, screenshots) is rust/app/target/video-e2e (or VIDEO_E2E_WORK), removed at the end
unless KEEP=1."""
import json
import os
import re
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
CHROME = os.environ.get("CHROME") or ("/usr/bin/google-chrome" if sys.platform != "darwin" else
                                       "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")


def built(release):
    """The app as built: fusion (ADR-026), else pytts (a build from before the rename)."""
    for name in ("fusion", "pytts"):
        if (release / name).is_file():
            return release / name
    return release / "fusion"


RUST = built(ROOT / "rust/app/target/release")
WORK = Path(os.environ.get("VIDEO_E2E_WORK") or ROOT / "rust/app/target/video-e2e")
OPEN = urllib.request.build_opener(urllib.request.ProxyHandler({}))
FAILS = []
PASSED = []

# a transcript: (from, to, speaker, text); S1 is a named voice, S2 isn't
LINES = [
    (0.0, 3.5, "S1", "Hello and welcome to the recording."),
    (4.0, 7.5, "S2", "Tom & Jerry <say> a --> b"),
    (8.0, 11.5, "S1", "Clicking this line moves the picture."),
    (12.0, 15.5, "S2", "Still talking while you look elsewhere."),
]
NAMES = {"S1": "Video Host"}


def check(ok, what):
    print(("PASS " if ok else "FAIL ") + what, flush=True)
    (PASSED if ok else FAILS).append(what)
    return ok


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def fetch(url, method="GET", headers=None, timeout=60):
    """(status, headers with lower-case names, body bytes)."""
    req = urllib.request.Request(url, method=method, headers=dict(headers or {}))
    try:
        with OPEN.open(req, timeout=timeout) as r:
            return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()
    except (urllib.error.URLError, ConnectionError) as e:
        return 0, {}, str(e).encode()


def jload(body):
    try:
        return json.loads(body)
    except ValueError:
        return {}


def wait(what, ok, seconds=60, every=0.25):
    end = time.time() + seconds
    while time.time() < end:
        v = ok()
        if v:
            return v
        time.sleep(every)
    check(False, f"{what} (waited {seconds}s)")
    return None


def until(what, get, ok, seconds=60):
    """The first answer of get() that ok() takes, asked every quarter second (None: it never came)."""
    end = time.time() + seconds
    while time.time() < end:
        v = get()
        if ok(v):
            return v
        time.sleep(0.25)
    check(False, f"{what} (waited {seconds}s)")
    return None


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-v", "error", "-y", *args], check=True)


def probe(path):
    out = subprocess.run(["ffprobe", "-v", "error", "-print_format", "json", "-show_format", "-show_streams", str(path)],
                         capture_output=True, check=False)
    return json.loads(out.stdout) if out.returncode == 0 and out.stdout else None


def make_media(media):
    """The videos (a few seconds each, small): what the browser plays, what it doesn't, and a damaged one."""
    media.mkdir(parents=True)
    src = ["-f", "lavfi", "-i", "testsrc=size=320x240:rate=10:duration={d}", "-f", "lavfi",
           "-i", "sine=frequency=330:duration={d}", "-shortest"]
    lavfi = lambda d: [a.replace("{d}", str(d)) for a in src]
    mp4 = media / "2026-12-01 Video call.mp4"
    ffmpeg(*lavfi(20), "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "35", "-c:a", "aac", "-b:a", "48k",
           "-movflags", "+faststart", str(mp4))
    mkv = media / "2026-12-01 Screen recording.mkv"
    ffmpeg(*lavfi(8), "-c:v", "mpeg4", "-q:v", "8", "-c:a", "libmp3lame", "-b:a", "48k", str(mkv))
    avi = media / "2026-12-01 Old camera.avi"
    ffmpeg(*lavfi(8), "-c:v", "mpeg4", "-q:v", "8", "-c:a", "libmp3lame", "-b:a", "48k", str(avi))
    bad = media / "2026-12-01 Damaged.mkv"
    bad.write_bytes(b"\x1aE\xdf\xa3" + os.urandom(20000))  # (an EBML start, then noise)
    return mp4, mkv, avi, bad


def catalogue(con, path, duration=None):
    """A recording as a transcription run leaves it: media (with ffprobe's JSON), its result, lines, speakers, turns."""
    info = probe(path)
    st = path.stat()
    fmt = (info or {}).get("format") or {}
    streams = (info or {}).get("streams") or []
    sound = next((s for s in streams if s.get("codec_type") == "audio"), {})
    now = time.time()
    cur = con.execute(
        "INSERT INTO media(path, name, ext, dir, size, mtime_ns, ctime_ns, duration, format_name, codec, sample_rate, "
        "channels, bit_rate, has_video, probe, first_seen, updated, dated) "
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?, ?, ?)",
        (str(path), path.name, path.suffix.lower().lstrip("."), str(path.parent), st.st_size, st.st_mtime_ns,
         st.st_ctime_ns, duration or float(fmt.get("duration") or 0) or None, fmt.get("format_name"),
         sound.get("codec_name"), int(sound.get("sample_rate") or 0) or None, str(sound.get("channels") or "") or None,
         int(fmt.get("bit_rate") or 0) or None, json.dumps(info) if info else None, now, now, now - 86400))
    mid = cur.lastrowid
    con.execute("INSERT INTO results(media_id, kind, status, language, model, updated) VALUES (?, 'ok', 'ok', 'en', "
                "'ggml-tiny.bin', ?)", (mid, now))
    length = duration or float(fmt.get("duration") or 0) or 999
    lines = [line for line in LINES if line[1] <= length]  # (what fits in it)
    for i, (t0, t1, who, text) in enumerate(lines):
        con.execute("INSERT INTO segments(media_id, idx, t0, t1, speaker, language, text) VALUES (?, ?, ?, ?, ?, 'en', ?)",
                    (mid, i, t0, t1, who, text))
        con.execute("INSERT INTO turns(media_id, label, t0, t1) VALUES (?, ?, ?, ?)", (mid, who, t0, t1))
    for label in sorted({w for _, _, w, _ in lines}):
        voice = None
        if label in NAMES:
            con.execute("INSERT OR IGNORE INTO voices(name, auto, created, updated) VALUES (?, 0, ?, ?)",
                        (NAMES[label], now, now))
            voice = con.execute("SELECT id FROM voices WHERE name = ?", (NAMES[label],)).fetchone()[0]
        said = [line for line in lines if line[2] == label]
        con.execute("INSERT INTO speakers(media_id, label, seconds, turns, voice_id) VALUES (?, ?, ?, ?, ?)",
                    (mid, label, sum(t1 - t0 for t0, t1, _, _ in said), len(said), voice))
    return mid


class App:
    def __init__(self, env):
        self.env, self.port, self.proc, self.token = env, free_port(), None, ""

    def start(self):
        with open(WORK / "app.log", "a") as log:  # (the app has its own copy of the file)
            self.proc = subprocess.Popen([str(RUST), "api", "--port", str(self.port)], env=self.env, cwd=str(WORK),
                                         stdout=log, stderr=subprocess.STDOUT)
        tok = WORK / "home" / "web.token"
        for _ in range(300):
            time.sleep(0.1)
            if tok.is_file():
                self.token = tok.read_text().strip()
                if self.get("/api/info")[0] == 200:
                    return
        raise SystemExit("the app didn't start: see app.log")

    def get(self, path, headers=None, method="GET", signed=True):
        h = {"Authorization": f"Bearer {self.token}", "X-Pytts": "1"} if signed else {}
        h.update(headers or {})
        return fetch(f"http://127.0.0.1:{self.port}{path}", method, h)

    def status(self, mid, **q):
        query = "&".join(f"{k}={v}" for k, v in q.items())
        return jload(self.get(f"/api/files/{mid}/video{'?' + query if query else ''}")[2])

    def stop(self):
        self.proc.send_signal(signal.SIGINT)
        try:
            self.proc.wait(timeout=60)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()


TIMING = re.compile(r"^(\d{2,}):([0-5]\d):([0-5]\d)\.(\d{3}) --> (\d{2,}):([0-5]\d):([0-5]\d)\.(\d{3})$")


def parse_vtt(text):
    """WebVTT's cues as (start, end, text), by its rules: the WEBVTT line, blocks apart by blank lines, a cue's timing
    line HH:MM:SS.mmm --> HH:MM:SS.mmm with the end after the start, then its text (no "-->", no blank line, & < >
    only as character references or tags). ValueError when it isn't."""
    if not text.startswith("WEBVTT\n"):
        raise ValueError("no WEBVTT line")
    cues = []
    for block in text.split("\n\n")[1:]:
        if not block.strip():
            continue
        lines = block.strip("\n").split("\n")
        m = TIMING.match(lines[0])
        if not m:
            raise ValueError(f"not a timing line: {lines[0]!r}")
        g = [int(x) for x in m.groups()]
        start = g[0] * 3600 + g[1] * 60 + g[2] + g[3] / 1000
        end = g[4] * 3600 + g[5] * 60 + g[6] + g[7] / 1000
        if end <= start:
            raise ValueError(f"ends before it starts: {lines[0]!r}")
        body = "\n".join(lines[1:])
        if not body or "-->" in body:
            raise ValueError(f"a cue's text: {body!r}")
        if re.search(r"&(?!amp;|lt;|gt;)", body) or re.sub(r"</?[a-z][^<>]*>", "", body).count("<") or \
                re.sub(r"</?[a-z][^<>]*>", "", body).count(">"):
            raise ValueError(f"unescaped text: {body!r}")
        cues.append((start, end, body))
    return cues


def boxes(path):
    """The top-level MP4 boxes, in order."""
    data, out, at = Path(path).read_bytes(), [], 0
    while at + 8 <= len(data):
        size = int.from_bytes(data[at:at + 4], "big")
        out.append(data[at + 4:at + 8].decode("latin-1"))
        if size < 8:
            break
        at += size
    return out


def api_part(app, home, mp4, mkv, bad, ids):
    data = mp4.read_bytes()
    size = len(data)
    # the guard: as GET /api/files/{id}/clean's, signed in only
    for path in (f"/api/files/{ids['mp4']}/video", f"/api/files/{ids['mp4']}/captions.vtt",
                 f"/api/files/{ids['mp4']}/poster.jpg", f"/media/{ids['mp4']}?video=1"):
        check(app.get(path, signed=False)[0] == 401, f"{path} needs signing in (401)")
    status, h, _ = app.get(f"/api/files/{ids['mp4']}/video", method="POST")
    check(status == 405 and "GET" in h.get("allow", ""), f"POST on the status route: 405, Allow {h.get('allow')}")

    # the MP4 plays as it is: the original, with ranges
    s = app.status(ids["mp4"], peek=1)
    check(s.get("video") is True and s.get("plays") == "original" and s.get("ready") is True,
          f"the MP4's screen plays the original ({s})")
    status, h, body = app.get(f"/media/{ids['mp4']}?video=1", {"Range": "bytes=0-99"})
    check(status == 206 and h.get("content-range") == f"bytes 0-99/{size}" and body == data[:100]
          and h.get("content-type") == "video/mp4", f"a range of the original: 206, {h.get('content-range')}")
    status, h, body = app.get(f"/media/{ids['mp4']}?video=1", {"Range": f"bytes={size - 50}-"})
    check(status == 206 and body == data[-50:], f"its last 50 bytes: {status} {h.get('content-range')}")
    status, h, body = app.get(f"/media/{ids['mp4']}?video=1", {"Range": "bytes=1000-1999"})
    check(status == 206 and body == data[1000:2000] and h.get("content-length") == "1000", "a range in the middle")
    status, h, body = app.get(f"/media/{ids['mp4']}?video=1")
    check(status == 200 and body == data and h.get("accept-ranges") == "bytes", "the whole original, Accept-Ranges")
    status, h, _ = app.get(f"/media/{ids['mp4']}?video=1", {"Range": f"bytes={size + 10}-"})
    check(status == 416, f"a range past its end: 416 ({status})")

    # the MKV needs a copy: peek=1 only says; the copy made in the background, its status ready
    s = app.status(ids["mkv"], peek=1)
    check(s.get("plays") == "copy" and s.get("ready") is False and s.get("making") is False,
          f"the MKV's screen plays a copy, not made by looking ({s})")
    status, _, body = app.get(f"/media/{ids['mkv']}?video=1")
    check(status == 503, f"its picture asked for before it's made: 503 ({status} {body[:100]!r})")
    seen = []

    def ready():
        s = app.status(ids["mkv"])
        seen.append(s)
        return s if s.get("ready") or s.get("error") else None
    s = wait("the MKV's copy", ready, 120) or {}
    check(s.get("ready") is True and s.get("plays") == "copy" and s.get("error") is None,
          f"the copy's status flipped to ready ({s}; {len(seen)} looks)")
    check(any(x.get("making") for x in seen[:-1]) or len(seen) == 1, "it said it was making it meanwhile")
    con = sqlite3.connect(home / "pytts.db")
    stamp = con.execute("SELECT mtime_ns FROM media WHERE id = ?", (ids["mkv"],)).fetchone()[0]
    con.close()
    copy = home / "cache" / "web" / "media" / f"{ids['mkv']}-{stamp}.mp4"
    info = probe(copy) or {}
    kinds = {s.get("codec_type"): s for s in info.get("streams", [])}
    check(copy.is_file() and kinds.get("video", {}).get("codec_name") == "h264"
          and kinds.get("audio", {}).get("codec_name") == "aac", f"the copy is H.264 and AAC ({copy.name})")
    check(kinds.get("video", {}).get("height", 9999) <= 720, f"at most 720p ({kinds.get('video', {}).get('height')})")
    order = boxes(copy)
    check("moov" in order and "mdat" in order and order.index("moov") < order.index("mdat"),
          f"its index before its data (+faststart): {order}")
    status, h, body = app.get(f"/media/{ids['mkv']}?video=1", {"Range": "bytes=0-31"})
    check(status == 206 and body[4:8] == b"ftyp" and h.get("content-type") == "video/mp4",
          f"the copy plays with ranges ({status} {h.get('content-range')})")
    s = app.status(ids["mkv"], peek=1)
    check(s.get("ready") is True, "asked again (peek=1): ready")

    # a damaged file: its copy fails, the status says why; again=1 tries again
    s = until("the damaged file's copy fails", lambda: app.status(ids["bad"]), lambda x: x.get("error"), 120)
    check(bool(s) and s.get("ready") is False and "can't make the video" in (s.get("error") or ""),
          f"a copy that can't be made says why ({(s or {}).get('error', '')[:80]!r})")
    s = app.status(ids["bad"])
    check(s.get("error") and not s.get("making"), "asked again without again=1: the failure stands, not tried again")
    s = app.status(ids["bad"], again=1)
    check(s.get("making") is True and s.get("error") is None, f"again=1 tries again ({s})")
    wait("... and it fails again", lambda: app.status(ids["bad"]).get("error"), 120)
    status, _, body = app.get(f"/media/{ids['bad']}?video=1")
    check(status == 500 and b"can't make the video" in body, f"its picture: 500 with why ({status})")
    status, _, body = app.get(f"/api/files/{ids['bad']}/poster.jpg")
    check(status == 404 and jload(body).get("error", "").startswith("no poster"), f"its poster: a clean 404 ({body[:80]!r})")

    # captions: WebVTT of the transcript, speakers named as the page names them
    status, h, body = app.get(f"/api/files/{ids['mp4']}/captions.vtt")
    text = body.decode("utf-8", "replace")
    try:
        cues = parse_vtt(text)
    except ValueError as e:
        cues = []
        check(False, f"the captions parse as WebVTT: {e}")
    check(status == 200 and h.get("content-type", "").startswith("text/vtt"), f"captions: 200 {h.get('content-type')}")
    check(len(cues) == len(LINES), f"one cue a line ({len(cues)})")
    if len(cues) == len(LINES):
        check(cues[0] == (0.0, 3.5, "<v Video Host>Hello and welcome to the recording."), f"a named voice: {cues[0]}")
        check(cues[1][2] == "<v S2>Tom &amp; Jerry &lt;say&gt; a --&gt; b", f"an unnamed one, escaped: {cues[1][2]!r}")
        check("\n00:00:12.000 --> 00:00:15.500\n" in text, "times as HH:MM:SS.mmm")
    vtt = WORK / "captions.vtt"
    vtt.write_bytes(body)
    srt = subprocess.run(["ffmpeg", "-v", "error", "-i", str(vtt), "-f", "srt", "-"], capture_output=True, text=True,
                         check=False)
    timings = re.findall(r"^\d{2}:\d{2}:\d{2},\d{3} --> \d{2}:\d{2}:\d{2},\d{3}$", srt.stdout, re.MULTILINE)
    check(srt.returncode == 0 and len(timings) == len(LINES) and "\nTom & Jerry <say> a --> b\n" in srt.stdout,
          f"ffmpeg reads the captions as WebVTT too ({len(timings)} cues, the escaped line read back as said)")
    check(app.get("/api/files/999999/captions.vtt")[0] == 404, "captions of no such recording: 404")

    # the poster: a JPEG, at most 720p; none for a recording without a picture
    status, h, body = app.get(f"/api/files/{ids['mp4']}/poster.jpg")
    check(status == 200 and h.get("content-type") == "image/jpeg" and body[:3] == b"\xff\xd8\xff",
          f"the poster is a JPEG ({status} {h.get('content-type')} {len(body)} bytes)")
    jpg = WORK / "poster.jpg"
    jpg.write_bytes(body)
    pic = next(iter((probe(jpg) or {}).get("streams", [])), {})
    check(0 < pic.get("height", 0) <= 720 and 0 < pic.get("width", 0) <= 1280, f"its size {pic.get('width')}x{pic.get('height')}")
    status, h, body = app.get(f"/api/files/{ids['mkv']}/poster.jpg")
    check(status == 200 and body[:3] == b"\xff\xd8\xff", "the MKV's poster too")
    status, h, body = app.get("/api/files/1/poster.jpg")
    check(status == 404 and h.get("content-type", "").startswith("application/json") and jload(body).get("error"),
          f"no picture, no poster: a clean 404 ({jload(body)})")
    s = app.status(1)
    check(s.get("video") is False and s.get("plays") is None, f"a recording without a picture has no screen ({s})")

    # without video=1, the sound as it was: the listening copies (audio only)
    status, h, body = app.get(f"/media/{ids['mkv']}")
    check(status == 200 and h.get("content-type") == "audio/mp4", f"the MKV's sound: its listening copy ({h.get('content-type')})")
    tmp = WORK / "sound.m4a"
    tmp.write_bytes(body)
    check([s.get("codec_type") for s in (probe(tmp) or {}).get("streams", [])] == ["audio"], "... sound only")
    status, h, _ = app.get(f"/media/{ids['mp4']}", {"Range": "bytes=0-9"})
    check(status == 206, f"the MP4's sound plays at once (the original while its listening copy is made: {h.get('content-type')})")
    m4a = wait("the MP4's listening copy", lambda: app.get(f"/media/{ids['mp4']}")[1].get("content-type") == "audio/mp4", 60)
    check(bool(m4a), "then its listening copy (audio/mp4), as before")
    check(app.get(f"/media/{ids['mp4']}?video=1")[1].get("content-type") == "video/mp4", "... while video=1 is still the picture")


def remote_part(app, ids, rmp4):
    """Recordings on a remote (not on this machine): streamed through rclone serve (the repo's fake rclone)."""
    data = rmp4.read_bytes()
    s = app.status(ids["rmp4"])
    check(s.get("plays") == "original" and s.get("ready") is True, f"a remote MP4: the original ({s})")
    status, h, body = app.get(f"/media/{ids['rmp4']}?video=1", {"Range": "bytes=100-199"})
    check(status == 206 and body == data[100:200] and h.get("content-range") == f"bytes 100-199/{len(data)}",
          f"... streamed from the remote, with ranges ({status} {h.get('content-range')})")
    status, h, body = app.get(f"/api/files/{ids['rmp4']}/poster.jpg")
    check(status == 200 and body[:3] == b"\xff\xd8\xff", f"its poster, read from the remote ({status})")
    s = until("a remote MKV's copy", lambda: app.status(ids["rmkv"]), lambda x: x.get("ready") or x.get("error"), 120)
    check(bool(s) and s.get("ready") is True and s.get("plays") == "copy",
          f"a remote MKV: its copy made from the remote ({s})")
    status, h, body = app.get(f"/media/{ids['rmkv']}?video=1", {"Range": "bytes=0-31"})
    check(status == 206 and body[4:8] == b"ftyp", f"... and played from here ({status})")


JS_WATCH = """() => {
  window.__srcs = []; window.__notes = []; window.__videos = 0;
  const v = document.querySelector('video');
  v.addEventListener('loadstart', () => window.__srcs.push(v.getAttribute('src')));
  new MutationObserver(() => {
    window.__videos = Math.max(window.__videos, document.querySelectorAll('video, audio').length);
    const n = document.querySelector('.fu-screen-note');
    if (n && window.__notes[window.__notes.length - 1] !== n.textContent) window.__notes.push(n.textContent);
  }).observe(document.body, {subtree: true, childList: true, characterData: true});
}"""

STATE = """() => {
  const all = document.querySelectorAll('video, audio');
  const v = all[0];
  if (!v) return {count: 0};
  const t = v.textTracks[0];
  const where = v.parentElement ? (v.parentElement.className || v.parentElement.tagName) : null;
  return {count: all.length, time: v.currentTime, paused: v.paused, width: v.videoWidth, src: v.getAttribute('src'),
    where, hidden: !!(v.parentElement && v.parentElement.hidden), mode: t ? t.mode : null,
    cues: t && t.cues ? t.cues.length : 0, poster: v.getAttribute('poster'),
    cue1: t && t.cues && t.cues.length > 1 ? t.cues[1].getCueAsHTML().textContent : null,
    tracks: v.querySelectorAll('track[kind=captions]').length};
}"""


def page_part(app, env, ids):
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        print("SKIP the pages: no Playwright for this Python")
        return
    port = free_port()
    with open(WORK / "ui.log", "a") as log:
        web = subprocess.Popen([str(RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"],
                               env=env, cwd=str(WORK), stdout=log, stderr=subprocess.STDOUT)
    shots = WORK / "shots"
    shots.mkdir(exist_ok=True)
    base = f"http://127.0.0.1:{port}"
    try:
        wait("the web app answers", lambda: fetch(f"{base}/")[0] == 200)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=CHROME,
                                  args=["--no-sandbox", "--disable-gpu", "--no-proxy-server",
                                        "--autoplay-policy=no-user-gesture-required"])
            page = b.new_page(viewport={"width": 1500, "height": 1000})
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{base}/?token={app.token}", wait_until="networkidle")
            st = lambda: page.evaluate(STATE)

            # the MP4's page: its screen with the poster, then the picture playing in it
            page.goto(f"{base}/file/{ids['mp4']}", wait_until="networkidle")
            play = page.get_by_role("button", name="Play the video")
            check(wait("the screen", lambda: play.count() > 0, 30) is not None, "the video's page has a screen (16:9)")
            box = page.locator(".fu-screen").bounding_box() or {}
            check(abs(box.get("width", 0) / max(box.get("height", 1), 1) - 16 / 9) < 0.02,
                  f"... 16:9 ({box.get('width')}x{box.get('height')}), above the transcript")
            above = page.evaluate("""() => {
              const s = document.querySelector('.fu-screen'), t = document.querySelector('section[aria-label=Transcript]');
              return !!(s && t && (s.compareDocumentPosition(t) & Node.DOCUMENT_POSITION_FOLLOWING));
            }""")
            check(above, "the screen comes before the transcript")
            check(wait("the poster", lambda: page.evaluate(
                "() => { const i = document.querySelector('.fu-screen-poster img'); return i && i.complete && i.naturalWidth > 0; }"), 30)
                  is not None, "its poster shows before it plays")
            check(st()["count"] == 1, "one media element (made once, out of sight)")
            page.evaluate(JS_WATCH)
            play.click()
            s = until("the video playing on the screen", st,
                      lambda x: x.get("where") == "fu-screen-slot" and x.get("time", 0) > 1.0 and x.get("width", 0) > 0,
                      30) or {}
            check(bool(s) and not s.get("paused") and "video=1" in (s.get("src") or ""),
                  f"a <video> playing in the screen: time {s.get('time')}, {s.get('width')} wide, {s.get('src')}")
            page.wait_for_timeout(700)
            check(st().get("time", 0) > s.get("time", 0), "its time moves")
            srcs = page.evaluate("() => window.__srcs")
            check(srcs[:1] == [f"/media/{ids['mp4']}?video=1"], f"the original from the start, asked once before ({srcs})")
            s = until("its captions", st, lambda x: x.get("cues") == len(LINES), 20) or {}
            check(s.get("tracks") == 1 and s.get("mode") == "showing", f"a captions track, showing ({s.get('tracks')}, {s.get('mode')})")
            check(s.get("cue1") == "Tom & Jerry <say> a --> b", f"its cues read as written ({s.get('cue1')!r})")
            check((s.get("poster") or "").endswith(f"/api/files/{ids['mp4']}/poster.jpg"), "the poster on the video")
            cc = page.get_by_role("button", name="Captions")
            cc.click()
            check(wait("CC off", lambda: st().get("mode") == "hidden", 5) is not None, "CC turns the captions off")
            cc.click()
            check(wait("CC on", lambda: st().get("mode") == "showing", 5) is not None, "... and on")
            page.screenshot(path=str(shots / "screen-playing.png"))
            # fullscreen: the browser's own controls there, none back on the page
            page.get_by_role("button", name="Fullscreen").click()
            full = wait("fullscreen", lambda: page.evaluate(
                "() => { const v = document.querySelector('video'); return document.fullscreenElement === v && v.controls; }"), 10)
            check(full is not None, "Fullscreen: the video fills the screen, with the browser's controls")
            page.evaluate("() => document.exitFullscreen()")
            back = wait("out of fullscreen", lambda: page.evaluate(
                "() => !document.fullscreenElement && !document.querySelector('video').controls"), 10)
            check(back is not None and st().get("where") == "fu-screen-slot", "... and back on the page's screen")
            # Voice boost through the same element (createMediaElementSource): it plays on
            page.get_by_role("button", name=re.compile(r"^Voice boost")).first.click()
            page.get_by_role("menuitemradio", name=re.compile(r"^Boost")).click()
            t0 = st().get("time", 0)
            page.wait_for_timeout(1000)
            s = st()
            check(not s.get("paused") and s.get("time", 0) > t0 + 0.5
                  and page.get_by_role("button", name="Voice boost: Boost").count() > 0,
                  f"Voice boost on the video: it plays on through the boost ({t0:.2f} -> {s.get('time', 0):.2f})")

            # the transcript seeks it, and the line playing is marked
            page.locator('span[data-idx="2"]').click()
            s = until("the seek", st, lambda x: 8.0 <= x.get("time", 0) < 10.5, 10) or {}
            check(bool(s), f"clicking a line seeks the video ({s.get('time')})")
            marked = wait("the line marked", lambda: page.evaluate("""() => {
              const bg = i => getComputedStyle(document.querySelector(`span[data-idx="${i}"]`)).backgroundColor;
              const clear = c => c === 'rgba(0, 0, 0, 0)' || c === 'transparent';
              return !clear(bg(2)) && clear(bg(0)) && clear(bg(1));
            }"""), 10)
            check(marked is not None, "the line playing is marked, the others aren't")
            check(not st().get("paused"), "it plays on")
            page.locator('span[data-idx="0"]').click()  # (back to the start: time to look around)
            wait("back to the start", lambda: st().get("time", 99) < 2.5, 10)

            # elsewhere: the picture in a corner, playing on
            page.get_by_role("link", name="Library").first.click()
            s = until("the corner", st, lambda x: x.get("where") == "fu-corner-slot", 15) or {}
            check(bool(s), f"elsewhere, the picture is in a corner ({s.get('where')}, {page.url})")
            t0 = st().get("time", 0)
            page.wait_for_timeout(1200)
            s = st()
            check(not s.get("paused") and s.get("time", 0) > t0 + 0.5, f"... and plays on ({t0:.2f} -> {s.get('time', 0):.2f})")
            check(page.locator(".fu-player").count() == 1, "the floating player's controls too")
            page.screenshot(path=str(shots / "corner.png"))
            page.get_by_role("button", name="Close the picture (the sound goes on)").click()
            s = until("the corner closed", st, lambda x: x.get("hidden"), 5) or {}
            t0 = s.get("time", 0)
            page.wait_for_timeout(1000)
            s = st()
            check(page.locator(".fu-corner").count() == 0 and s.get("hidden") and not s.get("paused") and s.get("time", 0) > t0 + 0.4,
                  f"closed: the picture goes, the sound goes on ({s.get('time', 0):.2f})")
            # back to the recording from the bar: the screen again, still playing
            page.locator(".fu-player .fu-ptitle").click()
            s = until("back on its page", st, lambda x: x.get("where") == "fu-screen-slot", 15) or {}
            t0 = s.get("time", 0)
            page.wait_for_timeout(800)
            check(bool(s) and not st().get("paused") and st().get("time", 0) > t0, "back on its page: on its screen, playing on")
            # (back to the corner, then open the recording from it)
            page.get_by_role("link", name="Library").first.click()
            wait("the corner again", lambda: st().get("where") == "fu-corner-slot", 15)
            page.get_by_role("button", name=re.compile(r"^Back to ")).click()
            check(wait("opened from the corner", lambda: page.url.split("?")[0].endswith(f"/file/{ids['mp4']}")
                       and st().get("where") == "fu-screen-slot", 15) is not None, "clicking the corner goes back to the recording")
            check(page.evaluate("() => window.__videos") <= 1 and st()["count"] == 1, "one media element all along")

            # an AVI: the sound while its copy is made, "Preparing video…", then the picture
            page.goto(f"{base}/file/{ids['avi']}", wait_until="domcontentloaded")
            play = page.get_by_role("button", name="Play the video")
            wait("the AVI's screen", lambda: play.count() > 0, 30)
            page.evaluate(JS_WATCH)
            play.click()
            s = until("the AVI's picture", st,
                      lambda x: "video=1" in (x.get("src") or "") and x.get("width", 0) > 0 and x.get("time", 0) > 0.3,
                      90) or {}
            check(bool(s), f"the AVI plays its copy on the screen ({s.get('src')})")
            srcs, notes = page.evaluate("() => window.__srcs"), page.evaluate("() => window.__notes")
            check(srcs[:1] == [f"/media/{ids['avi']}"], f"the sound played first, as before ({srcs})")
            check(any(n.startswith("Preparing video…") for n in notes), f"... saying \"Preparing video…\" ({notes[:3]})")
            page.screenshot(path=str(shots / "copy-playing.png"))

            # from search results: the sound only, as before; its page shows the picture
            page.goto(f"{base}/search?q=Jerry", wait_until="domcontentloaded")
            button = page.locator('button[aria-label^="Play 2026-12-01 Video call.mp4 from"]')
            check(wait("the search result", lambda: button.count() > 0, 30) is not None, "the MP4 is found by its words")
            button.first.click()
            s = until("played from the results", st,
                      lambda x: x.get("src") == f"/media/{ids['mp4']}" and x.get("time", 0) > 0.3, 30) or {}
            check(bool(s) and s.get("hidden") and page.locator(".fu-corner").count() == 0,
                  f"played from search results: the sound, as before, no picture ({s.get('src')}, {s.get('where')})")
            page.locator(".fu-player .fu-ptitle").click()
            s = until("its picture on its page", st,
                      lambda x: x.get("where") == "fu-screen-slot" and "video=1" in (x.get("src") or "")
                      and x.get("width", 0) > 0, 30) or {}
            check(bool(s) and not st().get("paused"), "opening its page shows its picture, playing on from there")
            check(st()["count"] == 1, "still one media element")
            check(not errors, f"no errors on the pages ({errors[:3]})")
            b.close()
    finally:
        web.send_signal(signal.SIGINT)
        try:
            web.wait(timeout=30)
        except subprocess.TimeoutExpired:
            web.kill()


def main():
    if not RUST.is_file():
        raise SystemExit(f"build the app first: {RUST}")
    for tool in ("ffmpeg", "ffprobe"):
        if not shutil.which(tool):
            raise SystemExit(f"{tool} is needed")
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    home = WORK / "home"
    shutil.copytree(ROOT / "rust/fixture/home", home, ignore=shutil.ignore_patterns("logs", "web.token"))
    mp4, mkv, avi, bad = make_media(WORK / "media")
    con = sqlite3.connect(home / "pytts.db")
    with con:
        ids = {"mp4": catalogue(con, mp4), "mkv": catalogue(con, mkv), "avi": catalogue(con, avi),
               "bad": catalogue(con, bad, duration=8.0)}
        # two on a remote (an rclone remote of the local disk, through the fake rclone): not here, there
        remote = WORK / "remote"
        remote.mkdir()
        (home / "rclone.conf").write_text(json.dumps({"vids": {"type": "local"}}))
        for key, src in (("rmp4", mp4), ("rmkv", mkv)):
            there = remote / src.name.replace("2026-12-01 ", "2026-12-01 Remote ")
            shutil.copy(src, there)
            ids[key] = catalogue(con, there)
            con.execute("UPDATE media SET path = ?, dir = ?, remote = ? WHERE id = ?",
                        (str(WORK / "gone" / there.name), str(WORK / "gone"), f"vids:{there}", ids[key]))
    con.close()
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
    env.update(PYTTS_HOME=str(home), TZ="UTC", LANG="C.UTF-8", NO_PROXY="127.0.0.1,localhost",
               PYTTS_RCLONE=str(ROOT / "tests/bin/rclone"))
    app = App(env)
    app.start()
    try:
        api_part(app, home, mp4, mkv, bad, ids)
        remote_part(app, ids, WORK / "remote" / mp4.name.replace("2026-12-01 ", "2026-12-01 Remote "))
        page_part(app, env, ids)
    finally:
        app.get("/api/storage/cache/clear", method="POST")  # (which stops the rclone serve it started)
        app.stop()
        left = subprocess.run(["pgrep", "-f", str(home / "rclone.conf")], capture_output=True, text=True,
                              check=False).stdout.split()
        check(not left, f"no rclone serve left running ({left})")
        for pid in left:  # (started by this run's app)
            os.kill(int(pid), signal.SIGTERM)
        log = (WORK / "app.log").read_text(errors="replace") if (WORK / "app.log").is_file() else ""
        check("panicked" not in log, "the app didn't panic")
        if os.environ.get("KEEP") != "1":
            shutil.rmtree(WORK, ignore_errors=True)
    print(f"\n{len(PASSED)} passed, {len(FAILS)} failed" + (": " + "; ".join(FAILS) if FAILS else ""))
    sys.exit(1 if FAILS else 0)


if __name__ == "__main__":
    main()
