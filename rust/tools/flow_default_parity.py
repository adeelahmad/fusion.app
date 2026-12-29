"""The default flow is today's pipeline, unchanged (Fusion plan P4; research/fusion-plan-2026-12-02.md §8).

Real recordings go through the real watcher and batch twice, each time in a fresh home with the same files: once with
Fusion's flow runner off (flows.json "enabled": false), once with it on, showing the built-in flow `transcription` and
running a live flow of the user's own beside the watcher (meta.probe, meta.fs and files.inspect on every recording as
it is catalogued and as it is transcribed). Both must leave the same .txt, .srt and .dialog.txt beside the recordings,
the same markers, and the same catalogue rows: media (but the file system's times), results (but timings and run ids),
segments, turns, speakers and voices (their voiceprints too). Times are left out: the file system's (ctime, birthtime),
when rows were made or changed, timings. With the runner on it also checks that the built-in flow
is shown read-only with the watcher's numbers, that the engine never ran the pipeline by itself, and that the live
flow did its work on every recording.

Recordings: the fixture's (a 105 s WAV and a 3 s MP3, music to the speech check), ones ffmpeg makes (a two-voice
dialog with flite, a talk with a picture in an MP4, a tone with silence), and whisper.cpp's jfk.wav when it is on this
machine; --with FILE adds any other (the 30-minute rec.m4a, say). Models: ggml-tiny (--model, or FLOW_PARITY_MODEL),
CAM++ from the user's cache when it's there, inaVAMOS linked from the Hugging Face cache when it's there (else each
home fetches them).

Run after `cargo build --release` in rust/app:
    python3.11 -I rust/tools/flow_default_parity.py
Its work is rust/app/target/flow-default-parity (or FLOW_PARITY_WORK), removed at the end unless KEEP=1; never /tmp.
"""
import argparse
import hashlib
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
FIXTURE_MEDIA = ROOT / "rust/fixture/media"
WORK = Path(os.environ.get("FLOW_PARITY_WORK") or ROOT / "rust/app/target/flow-default-parity")
OPEN = urllib.request.build_opener(urllib.request.ProxyHandler({}))
HOME = Path.home()
FAILS = []
PASSED = []


def built(release):
    """The app as built: fusion (ADR-026), else pytts (a build from before the rename)."""
    for name in ("fusion", "pytts"):
        if (release / name).is_file():
            return release / name
    return release / "fusion"


RUST = built(ROOT / "rust/app/target/release")


def check(ok, what):
    (PASSED if ok else FAILS).append(what)
    print(("ok    " if ok else "FAIL  ") + what)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def first(*paths):
    for p in paths:
        if p and Path(p).is_file():
            return Path(p)
    return None


# ------------------------------------------------------------------------------------------------ the recordings
def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-v", "error", "-y", *args], check=True)


def make_media(src, extra):
    """The recordings both homes get: copied with their times, made once (so both get the same bytes)."""
    src.mkdir(parents=True)
    for name in ("2024-05-20 Call from Lahore.wav", "2024-07-01 Launch jingle.mp3"):
        shutil.copy2(FIXTURE_MEDIA / name, src / name)
    say = [("slt", "Good morning everyone. Today we talk about the budget for the new school building in Lahore."),
           ("kal", "Thank you. I think the budget is too small, and we need more money for the roof and the windows."),
           ("slt", "I agree. Let us meet again next week and decide who writes to the builder."),
           ("kal", "Fine. I will call him on Monday and send everyone the numbers.")]
    inputs = []
    for voice, text in say:
        inputs += ["-f", "lavfi", "-i", f"flite=text='{text}':voice={voice}"]
    joined = "".join(f"[{i}:a]" for i in range(len(say)))
    ffmpeg(*inputs, "-filter_complex", f"{joined}concat=n={len(say)}:v=0:a=1,aresample=16000", "-ac", "1",
           "-fflags", "+bitexact", str(src / "2026-12-02 Dialog.wav"))
    ffmpeg("-f", "lavfi", "-i", "testsrc=size=320x240:rate=10:duration=9", "-f", "lavfi", "-i",
           "flite=text='This short video shows the test pattern while I read out the plan for the garden.':voice=rms",
           "-filter_complex", "[1:a]apad=whole_dur=9,aresample=44100[a]", "-map", "0:v", "-map", "[a]",
           "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p", "-c:a", "aac", "-t", "9",
           "-fflags", "+bitexact", "-map_metadata", "-1", str(src / "2026-12-02 Talk.mp4"))
    ffmpeg("-f", "lavfi", "-i", "sine=frequency=330:duration=4", "-f", "lavfi", "-i", "anullsrc=r=16000:cl=mono",
           "-filter_complex", "[0:a]aresample=16000[s];[s][1:a]concat=n=2:v=0:a=1,atrim=duration=8", "-ac", "1",
           "-fflags", "+bitexact", str(src / "2026-12-02 Tone.wav"))
    jfk = first(*extra.get("jfk", []))
    if jfk:
        shutil.copy2(jfk, src / "jfk.wav")
    for f in extra.get("with", []):
        shutil.copy2(f, src / Path(f).name)
    # the same times on both sides (the batch dates recordings by them)
    stamp = 1733100000
    for f in sorted(src.iterdir()):
        os.utime(f, (stamp, stamp))
        stamp += 60
    return sorted(p.name for p in src.iterdir())


# ------------------------------------------------------------------------------------------------ a home
def seed_cache(cache):
    """The models the batch would fetch, linked in from where they already are (read only)."""
    hub = HOME / ".cache/huggingface/hub"
    for repo in ("ssl-vad-music2vec", "ssl-music-detection-music2vec"):
        snaps = hub / f"models--ina-foss--{repo}" / "snapshots"
        if not snaps.is_dir():
            continue
        for f in snaps.rglob("*"):
            if f.is_file():
                dest = cache / "inavamos" / f"models--ina-foss--{repo}" / "snapshots" / f.relative_to(snaps)
                dest.parent.mkdir(parents=True, exist_ok=True)
                try:
                    os.link(f.resolve(), dest)
                except OSError:
                    shutil.copy(f.resolve(), dest)


LOOK = {
    "format": 1, "id": "look", "title": "Look at each recording", "enabled": True,
    "triggers": ["media.added", "media.transcribed"],
    "takes": {"op": "kind", "any": ["audio", "video"]},
    "nodes": [{"id": "probe", "step": "meta.probe"}, {"id": "fs", "step": "meta.fs"},
              {"id": "inspect", "step": "files.inspect"}],
}


def make_home(side, src, model, voice_model):
    base = WORK / side
    home, media, cache = base / "home", base / "media", base / "cache"
    for d in (home, cache, base / "tmp"):
        d.mkdir(parents=True)
    shutil.copytree(src, media, copy_function=shutil.copy2)
    seed_cache(cache)
    lines = [
        f"model: {json.dumps(str(model))}",
        "translate: false",
        f"watch_dirs: [{json.dumps(str(media))}]",
        "watch_on_start: true",
        "watch_interval: 1",
        "watch_settle: 1",
        "graph_auto: false",
        'graph_dbpedia: "off"',
        "retry_failed: false",
        "search_engine: sqlite",
    ]
    if voice_model:
        lines.append(f"voice_model: {json.dumps(str(voice_model))}")
    (home / "config.yml").write_text("\n".join(lines) + "\n")
    (home / "web.token").write_text("tok\n")
    if side == "off":
        (home / "flows.json").write_text('{"enabled": false}\n')
    else:
        (home / "flows").mkdir()
        (home / "flows" / "look.json").write_text(json.dumps(LOOK, indent=2))
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
    env.update(PYTTS_HOME=str(home), PYTTS_CACHE=str(cache), TMPDIR=str(base / "tmp"), TZ="UTC", LANG="C.UTF-8",
               NO_PROXY="127.0.0.1,localhost", HF_HUB_OFFLINE="1")
    return home, media, env


class App:
    def __init__(self, env, log):
        self.env, self.port, self.proc, self.log = env, free_port(), None, log

    def start(self):
        with open(self.log, "a") as log:
            self.proc = subprocess.Popen([str(RUST), "api", "--port", str(self.port)], env=self.env,
                                         cwd=str(self.log.parent), stdout=log, stderr=subprocess.STDOUT)
        for _ in range(300):
            time.sleep(0.1)
            if self.get("/api/info")[0] == 200:
                return
        raise SystemExit(f"the app didn't start: see {self.log}")

    def get(self, path, method="GET", body=None):
        req = urllib.request.Request(f"http://127.0.0.1:{self.port}{path}", method=method,
                                     headers={"Authorization": "Bearer tok", "X-Fusion": "1",
                                              "Content-Type": "application/json"},
                                     data=None if body is None else json.dumps(body).encode())
        try:
            with OPEN.open(req, timeout=60) as r:
                return r.status, json.loads(r.read() or b"null")
        except urllib.error.HTTPError as e:
            return e.code, None
        except (urllib.error.URLError, ConnectionError, TimeoutError, json.JSONDecodeError):
            return 0, None

    def stop(self):
        self.proc.send_signal(signal.SIGINT)
        try:
            self.proc.wait(timeout=120)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()


def results(home):
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    try:
        return con.execute("SELECT COUNT(*) FROM results WHERE kind IS NOT NULL").fetchone()[0]
    except sqlite3.Error:
        return 0
    finally:
        con.close()


def wait_done(app, home, n, limit):
    """Until every recording has its result and the watcher has nothing queued, settling or running (twice in a
    row)."""
    calm, end = 0, time.time() + limit
    while time.time() < end:
        time.sleep(2)
        status, w = app.get("/api/watch")
        st = (w or {}).get("status") or {}
        idle = status == 200 and not st.get("queued") and not st.get("running") and not st.get("settling")
        calm = calm + 1 if idle and results(home) >= n else 0
        if calm >= 2:
            return True
    return False


# ------------------------------------------------------------------------------------------------ what's compared
def norm(v, base):
    """Paths of this side's folders as <side>; whatever JSON a column holds, read and written back the same way."""
    if isinstance(v, bytes):
        return "sha256:" + hashlib.sha256(v).hexdigest()
    if isinstance(v, str):
        text = v.replace(str(base), "<side>")
        try:
            doc = json.loads(text)
            if isinstance(doc, (dict, list)):
                return json.dumps(doc, sort_keys=True)
        except ValueError:
            pass
        return text
    return v


def rows(con, sql, base, drop=()):
    cur = con.execute(sql)
    names = [d[0] for d in cur.description]
    out = []
    for r in cur.fetchall():
        out.append({k: norm(v, base) for k, v in zip(names, r) if k not in drop})
    return out


MEDIA_TIMES = ("id", "ctime_ns", "birthtime", "first_seen", "updated")


def snapshot(home, media):
    base = home.parent
    files = {}
    for f in sorted(media.iterdir()):
        if ".transcription" in f.name:
            files[f.name] = hashlib.sha256(f.read_bytes()).hexdigest() if f.suffix in (".txt", ".srt", ".json") \
                else "marker"
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    try:
        cat = {
            "media": rows(con, "SELECT * FROM media ORDER BY name", base, MEDIA_TIMES),
            "results": rows(con, "SELECT m.name, r.* FROM results r JOIN media m ON m.id = r.media_id ORDER BY m.name",
                            base, ("media_id", "run_id", "timings", "updated", "edited", "outputs_at", "names_at")),
            "segments": rows(con, "SELECT m.name, s.idx, s.t0, s.t1, s.speaker, s.language, s.text, s.translation "
                                  "FROM segments s JOIN media m ON m.id = s.media_id ORDER BY m.name, s.idx", base),
            "turns": rows(con, "SELECT m.name, t.label, t.t0, t.t1 FROM turns t JOIN media m ON m.id = t.media_id "
                               "ORDER BY m.name, t.t0, t.label", base),
            "speakers": rows(con, "SELECT m.name, s.label, s.seconds, s.turns, s.centroid, s.model, s.grouped, "
                                  "v.name AS voice FROM speakers s JOIN media m ON m.id = s.media_id "
                                  "LEFT JOIN voices v ON v.id = s.voice_id ORDER BY m.name, s.label", base),
            "voices": rows(con, "SELECT name, centroid, model, auto FROM voices ORDER BY name", base),
            "windows": rows(con, "SELECT m.name, s.label, w.t0, w.t1, w.emb FROM windows w JOIN speakers s "
                                 "ON s.id = w.speaker_id JOIN media m ON m.id = s.media_id "
                                 "ORDER BY m.name, s.label, w.t0", base),
        }
    finally:
        con.close()
    return files, cat


def differ(a, b):
    """The first difference between two lists of rows, said briefly."""
    if len(a) != len(b):
        return f"{len(a)} rows against {len(b)}"
    for i, (x, y) in enumerate(zip(a, b)):
        if x != y:
            keys = [k for k in x if x.get(k) != y.get(k)]
            return f"row {i}: {', '.join(f'{k}: {str(x.get(k))[:80]!r} / {str(y.get(k))[:80]!r}' for k in keys)}"
    return ""


# ------------------------------------------------------------------------------------------------ the runs
def run_side(side, src, names, model, voice_model, limit):
    home, media, env = make_home(side, src, model, voice_model)
    app = App(env, WORK / side / "app.log")
    t0 = time.time()
    app.start()
    try:
        done = wait_done(app, home, len(names), limit)
        check(done, f"{side}: the watcher transcribed all {len(names)} recordings ({time.time() - t0:.0f} s)")
        if side == "on":
            flows_on(app, home, names)
        else:
            status, said = app.get("/api/flows/steps")
            check(status == 503, f"off: the runner isn't running (GET /api/flows/steps: {status})")
            check(not (home / "flows.db").exists(), "off: no flows.db made")
    finally:
        app.stop()
    log = (WORK / side / "app.log").read_text(errors="replace")
    check("panicked" not in log, f"{side}: the app didn't panic")
    return snapshot(home, media)


def flows_on(app, home, names):
    status, listed = app.get("/api/flows")
    flows = {f["id"]: f for f in (listed or {}).get("flows", [])}
    t = flows.get("transcription") or {}
    check(status == 200 and t.get("builtin") and t.get("read_only") and t.get("runs_by") == "watcher"
          and not t.get("problems"), "on: the built-in flow is shown, read-only, run by the watcher")
    live = t.get("live") or {}
    check(live.get("watching") is True and "transcribe" in (live.get("nodes") or {}),
          f"on: the built-in flow carries the watcher's numbers ({json.dumps(live.get('nodes', {}).get('transcribe'))[:120]})")
    check((flows.get("look") or {}).get("loaded") is True, "on: the live flow of one's own is running")
    # the live flow did its work on every recording (its own runs, beside the watcher's)
    want = len(names)
    con_ok = False
    end = time.time() + 120
    while time.time() < end and not con_ok:
        con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
        try:
            n = {p: con.execute("SELECT COUNT(DISTINCT resource_id) FROM resource_facts WHERE producer = ?",
                                (p,)).fetchone()[0] for p in ("meta.probe@1", "meta.fs@1", "files.inspect@1")}
        except sqlite3.Error:
            n = {}
        finally:
            con.close()
        con_ok = all(v >= want for v in n.values()) and len(n) == 3
        if not con_ok:
            time.sleep(1)
    check(con_ok, f"on: the live flow probed, looked at and inspected all {want} recordings ({n})")
    status, runs = app.get("/api/flows/runs?flow=look&limit=10")
    triggers = sorted({r["trigger"] for r in (runs or {}).get("runs", [])})
    check(triggers == ["media.added", "media.transcribed"], f"on: its live runs: {triggers}")
    status, runs = app.get("/api/flows/runs?flow=transcription")
    check(status == 200 and not (runs or {}).get("runs"), "on: the engine never ran the pipeline by itself")
    status, _ = app.get("/api/flows/transcription", method="PUT", body={"nodes": []})
    check(status == 403, f"on: the built-in flow refuses a change ({status})")
    check((home / "flows.db").is_file(), "on: flows.db in the home")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--model", default=os.environ.get("FLOW_PARITY_MODEL") or "")
    ap.add_argument("--with", dest="more", action="append", default=[], help="another recording to add")
    ap.add_argument("--limit", type=float, default=1800, help="seconds each side may take")
    a = ap.parse_args()
    model = first(a.model, ROOT / "whisper.cpp/models/ggml-tiny.bin", HOME / ".config/fusion/models/ggml-tiny.bin",
                  HOME / ".config/pytts/models/ggml-tiny.bin", "/home/claude/scratch/models/whisper/ggml-tiny.bin")
    if not model:
        raise SystemExit("no whisper model: give --model PATH (ggml-tiny is enough)")
    if not RUST.is_file():
        raise SystemExit(f"build the app first: {RUST}")
    voice_model = first(HOME / ".config/fusion/cache/models/wespeaker_en_voxceleb_CAM++.onnx",
                        HOME / ".config/pytts/cache/models/wespeaker_en_voxceleb_CAM++.onnx")
    jfk = [ROOT / "whisper.cpp/samples/jfk.wav", "/home/claude/scratch/wcli/src/samples/jfk.wav",
           "/home/claude/scratch/e2e/py/jfk.wav"]
    if WORK.exists():
        shutil.rmtree(WORK)
    WORK.mkdir(parents=True)
    try:
        names = make_media(WORK / "src", {"jfk": jfk, "with": a.more})
        print(f"recordings: {', '.join(names)}; model {model}")
        off_files, off_cat = run_side("off", WORK / "src", names, model, voice_model, a.limit)
        on_files, on_cat = run_side("on", WORK / "src", names, model, voice_model, a.limit)
        check(off_files == on_files, f"the outputs beside the recordings are the same ({len(off_files)} files)"
              + ("" if off_files == on_files else f": {sorted(set(off_files.items()) ^ set(on_files.items()))[:6]}"))
        texts = [k for k in off_files if k.endswith((".txt", ".srt"))]
        check(len(texts) >= 3, f"transcripts were written ({len(texts)}: {', '.join(texts)[:200]})")
        for table in off_cat:
            why = differ(off_cat[table], on_cat[table])
            check(not why, f"{table}: the same ({len(off_cat[table])} rows)" + (f": {why}" if why else ""))
        check(any(r["kind"] == "ok" for r in off_cat["results"]), "some recordings were transcribed (kind ok)")
        check(len(off_cat["segments"]) > 0 and len(off_cat["voices"]) > 0, "there are lines and voices to compare")
    finally:
        if os.environ.get("KEEP") != "1":
            shutil.rmtree(WORK, ignore_errors=True)
    print(f"\n{len(PASSED)} passed, {len(FAILS)} failed" + (": " + "; ".join(FAILS) if FAILS else ""))
    sys.exit(1 if FAILS else 0)


if __name__ == "__main__":
    main()
