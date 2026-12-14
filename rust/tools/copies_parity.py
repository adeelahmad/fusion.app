"""The proof for three additions, Python's and the Rust front door's answers side by side on the same
catalogue (each in its own copy): a collection's copies (GET /api/collections/{id}/duplicates), what was
done before transcribing (POST /api/files/prep) and the listening copies /media/{id} plays (a heavy WAV: the
original first while its copy is made, then the copy; a format the browser can't play: the copy at once;
?original=1: the original). Status, content type and bytes must be the same.

    cd rust/app && CARGO_TARGET_DIR=target cargo build --release
    python3.11 -I rust/tools/copies_parity.py
"""

import hashlib
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def built(release):
    """The app as built: fusion (ADR-026), else pytts (a build from before the rename). It's run as `pytts`
    (argv[0]), so its help and errors name the program as the original's do."""
    for name in ("fusion", "pytts"):
        if (release / name).is_file():
            return release / name
    return release / "fusion"


RUST = built(ROOT / "rust" / "app" / "target" / "release")
WORK = Path(tempfile.mkdtemp(prefix="copies-parity-"))
PORTS = {"python": 18981, "rust": 18982}
FAILS = []


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", *args], check=True)


def make_home(which: str) -> Path:
    home = WORK / which / "home"
    shutil.copytree(ROOT / "rust" / "fixture" / "home", home)
    for name in ("pytts.db-shm", "pytts.db-wal"):
        (home / name).unlink(missing_ok=True)
    media = WORK / which / "media"
    media.mkdir(parents=True)
    ffmpeg("-f", "lavfi", "-i", "sine=frequency=440:duration=8:sample_rate=48000", "-ac", "2", "-c:a", "pcm_s16le",
           str(media / "heavy.wav"))
    ffmpeg("-f", "lavfi", "-i", "sine=frequency=330:duration=5", "-c:a", "pcm_s16be", str(media / "odd.aiff"))
    con = sqlite3.connect(str(home / "pytts.db"))
    key1 = con.execute("SELECT content_key FROM media WHERE id = 1").fetchone()[0]
    con.execute("UPDATE media SET content_key = ? WHERE id = 2", (key1,))
    con.execute("UPDATE media SET audio_key = 'sound-a' WHERE id IN (3, 4)")
    con.execute("UPDATE media SET audio_key = 'sound-b' WHERE id IN (2, 5)")
    con.execute("UPDATE results SET restore = ?, quality = ? WHERE media_id = 1",
                (json.dumps({"steps": ["dehum", "gtcrn"], "sample_rate": 16000}),
                 json.dumps({"snr_db": 12.3, "hum_hz": 50, "hum_db": 14.2, "rms_dbfs": -20.1})))
    con.execute("UPDATE results SET reused_from = 1 WHERE media_id = 2")
    con.execute("UPDATE results SET reused_parts = ? WHERE media_id = 3",
                (json.dumps([{"media_id": 4, "name": "x", "start": 1.5, "end": 9.25, "at": 0, "lines": 3},
                             {"media_id": 4, "start": 20}]),))
    con.execute("UPDATE results SET edited = 1700000000.0, restore = 'not json' WHERE media_id = 4")
    for name, ext, rate in (("heavy.wav", "wav", 1536000), ("odd.aiff", "aiff", None)):
        p = media / name
        st = p.stat()
        con.execute("INSERT INTO media(path, name, ext, dir, size, mtime_ns, duration, bit_rate, has_video) "
                    "VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0)",
                    (str(p), name, ext, str(media), st.st_size, 1700000000123456789, 8.0, rate))
    con.commit()
    con.close()
    return home


def env_for(home: Path) -> dict:
    e = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_", "WFT_"))}
    e.update(PYTTS_FRONT_DOOR="0", FUSION_BUILTIN_AI="0", PYTTS_HOME=str(home), PYTTS_RCLONE=str(ROOT / "tests" / "bin" / "rclone"), PYTHONPATH=str(ROOT),
             PYTTS_PYTHON=sys.executable, LANG="C.UTF-8", TZ="UTC")
    e["PATH"] = f"{ROOT / 'tests' / 'bin'}:{e.get('PATH', '')}"
    return e


def start(which: str, home: Path):
    port = PORTS[which]
    cmd = ([sys.executable, "-P", "-m", "pytts", "api", "--port", str(port)] if which == "python"
           else ["pytts", "api", "--port", str(port)])
    log = open(WORK / f"{which}.log", "w")
    p = subprocess.Popen(cmd, executable=None if which == "python" else str(RUST), env=env_for(home), cwd=str(WORK),
                         stdout=log, stderr=subprocess.STDOUT)
    token = None
    for _ in range(300):
        time.sleep(0.1)
        tf = home / "web.token"
        if tf.is_file():
            token = tf.read_text().strip()
            try:
                call(which, "GET", "/api/info", token=token)
                return p, token
            except OSError:
                continue
    raise SystemExit(f"{which} didn't start: {(WORK / f'{which}.log').read_text()[-2000:]}")


def call(which: str, method: str, path: str, body=None, token=""):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(f"http://127.0.0.1:{PORTS[which]}{path}", data=data, method=method,
                                 headers={"Authorization": f"Bearer {token}", "X-Pytts": "1",
                                          **({"Content-Type": "application/json"} if data else {})})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, r.headers.get("content-type"), r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type"), e.read()


NOW = re.compile(r"\b1(7[5-9]|8\d)\d{7}\.\d+\b")  # created, updated, at, seen_at: when it ran


def shown(answer):
    status, ctype, body = answer
    if ctype and "json" in ctype:
        return status, ctype, NOW.sub("0", body.decode())  # the bytes, not just what they parse to (0 vs 0.0)
    return status, ctype, f"{len(body)} bytes, sha1 {hashlib.sha1(body).hexdigest()[:12]}"


def compare(what, a, b):
    a, b = shown(a), shown(b)
    if a == b:
        print(f"same   {what}" + (f"  {json.dumps(a, default=str)[:400]}" if os.environ.get("SHOW") else ""))
        return
    FAILS.append(what)
    print(f"DIFFER {what}\n  python {json.dumps(a, default=str)[:1500]}\n  rust   {json.dumps(b, default=str)[:1500]}")


def main():
    homes = {w: make_home(w) for w in PORTS}
    procs = {}
    try:
        tokens = {}
        for w in PORTS:
            procs[w], tokens[w] = start(w, homes[w])

        def both(what, method, path, body=None, wait=0.0):
            ans = {w: call(w, method, path, body, tokens[w]) for w in PORTS}
            compare(what, ans["python"], ans["rust"])
            if wait:
                time.sleep(wait)
            return ans

        made = both("a collection of everything", "POST", "/api/collections",
                    {"name": "Everything", "ids": [1, 2, 3, 4, 5, 6, 7, 8]})
        cid = json.loads(made["python"][2])["id"]
        both("its copies", "GET", f"/api/collections/{cid}/duplicates")
        both("copies of a collection by name", "GET", "/api/collections/everything/duplicates")
        both("copies of no collection", "GET", "/api/collections/999/duplicates")
        empty = both("an empty collection", "POST", "/api/collections", {"name": "Nothing"})
        both("an empty collection's copies", "GET", f"/api/collections/{json.loads(empty['python'][2])['id']}/duplicates")
        both("one taken out", "POST", f"/api/collections/{cid}/items", {"action": "remove", "ids": [2]})
        both("its copies after", "GET", f"/api/collections/{cid}/duplicates")
        for label, body in (("prep of six and a missing one", {"ids": [6, 5, 4, 3, 2, 1, 99, 3]}),
                            ("prep of none", {"ids": []}), ("prep without ids", {}), ("prep of null", {"ids": None}),
                            ("prep of text ids", {"ids": ["1", " 3 "]}), ("prep of a float", {"ids": [2.9]}),
                            ("prep of a string", {"ids": "13"}), ("prep of a number", {"ids": 5}),
                            ("prep of bad text", {"ids": ["x"]})):
            both(label, "POST", "/api/files/prep", body)
        both("the WAV of 256 kbps plays as it is", "GET", "/media/1")
        both("the heavy WAV plays as it is the first time", "GET", "/media/7", wait=3.0)
        both("then its copy", "GET", "/media/7")
        both("the original when asked", "GET", "/media/7?original=1")
        both("a format the browser can't play: its copy at once", "GET", "/media/8")
        both("clean voices asked for: being made", "GET", "/api/files/1/clean")
        for _ in range(60):
            time.sleep(0.5)
            if all(json.loads(call(w, "GET", "/api/files/1/clean", None, tokens[w])[2])["ready"] for w in PORTS):
                break
        both("clean voices ready", "GET", "/api/files/1/clean")
        both("the clean copy plays", "GET", "/media/1?clean=1")
        both("clean voices of a heavy one (from its listening copy)", "GET", "/api/files/7/clean", wait=3.0)
        both("its clean copy", "GET", "/media/7?clean=1")
        both("clean, but the original asked for", "GET", "/media/7?clean=1&original=1")
        both("clean voices of no recording", "GET", "/api/files/999/clean")
        both("clean not ready yet: what plays", "GET", "/media/3?clean=1")
        for w in PORTS:
            copies = sorted(p.name for p in (homes[w] / "cache" / "web" / "media").glob("*.m4a"))
            print(f"       {w}'s copies: {copies}")
    finally:
        for p in procs.values():
            p.terminate()
        for p in procs.values():
            try:
                p.wait(20)
            except subprocess.TimeoutExpired:
                p.kill()
    if FAILS:
        print(f"\n{len(FAILS)} differ: {FAILS}")
        sys.exit(1)
    print("\nall the same")
    shutil.rmtree(WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
