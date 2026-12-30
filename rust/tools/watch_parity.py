"""Unit 6's watcher, proved: rust/watch against pytts/watch.py, the same steps on both.

Each scenario builds the same folders (and catalogue) for each side in turn, drives pytts's Watcher in
process and rust/watch's through examples/watch_probe a step at a time (scans, one-pass runs with a fake
pytts run, stopping, pausing and killing runs, the queue's controls, remote folders over the fake rclone,
claims with another node about), and compares every step's answer, the events and messages, the run logs
and what the catalogue, the mirror and the remote hold afterwards (times of now and pids aside).

Two differences are meant, and checked as such: a run log's first line names the product (Fusion, once pytts:
ADR-094), and a status also counts the other kinds of file a folder has (`left_kinds`, which the original lacks).

    cd rust/watch && CARGO_TARGET_DIR=../app/target cargo build --release --features python-original --example watch_probe
    python3.11 -I rust/tools/watch_parity.py
"""

import asyncio
import json
import os
import re
import shutil
import sqlite3
import stat
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PROBE = ROOT / "rust" / "app" / "target" / "release" / "examples" / "watch_probe"
FAKE_RUN = Path(__file__).resolve().parent / "fake_watch_run.py"
RCLONE = ROOT / "tests" / "bin" / "rclone"
WORK = Path(tempfile.mkdtemp(prefix="watch-parity-"))
HOME = WORK / "home"
os.environ["PYTTS_HOME"] = str(HOME)
os.environ["PYTTS_RCLONE"] = str(RCLONE)
os.environ.pop("PYTTS_CONFIG", None)
os.environ["PYTTS_PYTHON"] = sys.executable  # the runs' interpreter on the Rust side, through the transition
os.environ["PYTTS_RUN_WITH"] = "python"  # (the Rust watcher runs its own binary otherwise: same flags, compared here)
RCLONE.chmod(RCLONE.stat().st_mode | stat.S_IEXEC)
sys.path[:0] = [str(ROOT), str(ROOT / "tests")]
START = time.time()
T0 = 1700000000.25  # old recordings' time: the same on both sides
RUNNER = [sys.executable, "-I", str(FAKE_RUN)]

import pytts.settings as S  # noqa: E402
from pytts import nodes as N, peer as P, storage as ST  # noqa: E402
from pytts.store import Store  # noqa: E402
from pytts.watch import Watcher  # noqa: E402

FAILS = []


# --------------------------------------------------------------------------- the two sides
class PySide:
    name = "python"

    async def start(self, conf):
        cfg = S.load(conf["flags"], None)[0]
        self.events, self.logs = [], []
        self.w = Watcher(cfg, conf["dirs"], log=self.logs.append, on_event=self.events.append, use_db=conf["use_db"])
        runner = conf.get("runner")
        if runner:
            self.w.command = lambda list_file, known_only=False, prep=(): runner + [list_file, "--known" if known_only else "--all",
                                                                                *prep]
        self.bg = None

    async def step(self, st):
        try:
            return {"ok": json.loads(json.dumps(await self._step(st), default=str))}
        except Exception as e:
            return {"error": f"{type(e).__name__}: {e}"}

    async def _step(self, st):
        w, do, files = self.w, st["do"], st.get("files") or []
        if do == "scan":
            return await w.scan()
        if do == "status":
            return w.status()
        if do == "folders":
            return await w.folders()
        if do == "once":
            return await w.run_forever(once=True)
        if do == "start_once":
            self.bg = asyncio.ensure_future(w.run_forever(once=True))
            return None
        if do == "join":
            if self.bg is not None:
                await self.bg
            self.bg = None
            return None
        if do == "wait_event":
            for _ in range(400):
                if sum(1 for e in self.events if e.get("type") == st["type"]) >= st.get("n", 1):
                    break
                await asyncio.sleep(0.05)
            return None
        if do == "sleep":
            await asyncio.sleep(st["s"])
            return None
        if do == "events":
            out, self.events[:] = list(self.events), []
            return out
        if do == "logs":
            out, self.logs[:] = list(self.logs), []
            return out
        if do in ("stop_run", "kill_run", "stop"):
            return await getattr(w, do)()
        if do == "drain_run":
            return await w.drain_run(st.get("then_pause", True))
        if do in ("suspend_run", "resume_run"):
            return getattr(w, do)()
        if do in ("pause", "resume"):
            return getattr(w, do)()
        if do == "queue_add":
            w.queue += files
            return None
        if do == "list_now":
            w.list_now = True
            return None
        if do == "inline":
            w.inline_lists = st["on"]
            return None
        if do == "wait_listings":
            for r in list(w.remote_state.values()):
                if r.get("task") is not None:
                    await r["task"]
            return None
        if do == "fail_next":
            w.fetch_failures[st["file"]]["next"] = 0
            return None
        if do == "retry":
            return w.retry(files)
        if do == "skip":
            return w.skip(files)
        if do == "reorder":
            return w.reorder(files)
        if do == "fetch":
            return list(await w.fetch_remote(files))
        if do == "runs":
            w.in_run = set(files)
            return await w._runs(files)
        if do == "run":
            return await w.run_batch(files, st.get("known_only", False))
        if do == "command":
            return Watcher.command(w, st["list"], st.get("known", False), st.get("prep", ()))
        if do == "room":
            return w.room(st.get("pending", 0))
        if do == "load":
            return dict(N.LOAD)
        if do == "me":
            return w.me()
        if do == "done":
            return w.done(Path(st["path"]))
        if do == "file_log":
            return w.file_logs.get(st["file"])
        if do == "series":
            return [w.series, w.last_series]
        raise ValueError(f"unknown step {do}")

    async def close(self):
        pass


class RustSide:
    name = "rust"

    async def start(self, conf):
        self.proc = await asyncio.create_subprocess_exec(str(PROBE), stdin=asyncio.subprocess.PIPE,
                                                         stdout=asyncio.subprocess.PIPE, limit=1 << 24)
        self.proc.stdin.write((json.dumps({**conf, "home": str(HOME)}) + "\n").encode())
        await self.proc.stdin.drain()

    async def step(self, st):
        self.proc.stdin.write((json.dumps(st) + "\n").encode())
        await self.proc.stdin.drain()
        line = await asyncio.wait_for(self.proc.stdout.readline(), 120)
        if not line:
            return {"error": "probe: no answer (it ended)"}
        return json.loads(line)

    async def close(self):
        self.proc.stdin.close()
        await self.proc.wait()


# --------------------------------------------------------------------------- what's compared
def norm(v, key=None):
    if key == "pid" and isinstance(v, int):
        return "PID"
    if key in ("left", "seconds") and isinstance(v, (int, float)) and not isinstance(v, bool):
        return "N"
    if isinstance(v, float) and START - 7200 < v < time.time() + 3 * 86400:  # (a claim's end: a day from now)
        return "NOW"
    if isinstance(v, int) and not isinstance(v, bool) and (START - 7200) * 1e9 < v < (time.time() + 7200) * 1e9:
        return "NOW_NS"
    if isinstance(v, list):
        return [norm(x) for x in v]
    if isinstance(v, dict):
        return {k: norm(x, k) for k, x in v.items()}
    if isinstance(v, str):
        v = re.sub(r"watch-\d{8}-\d{6}-(\d+)\.log", r"watch-T-\1.log", v)
        v = re.sub(r"pytts_watch_[^/\s'\"]+\.txt", "LIST", v)
        v = re.sub(r"^\d\d:\d\d:\d\d ", "", v)
        v = v.replace(sys.executable, "PYTHON")
        return v
    return v


def run_logs():
    out = {}
    folder = HOME / "logs" / "runs"
    for p in sorted(folder.glob("watch-*.log")) if folder.exists() else []:
        lines = []
        for line in p.read_text(encoding="utf-8", errors="replace").splitlines():
            line = re.sub(r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d ", "", line)
            line = re.sub(r"^Fusion (?=[\d.]+: transcribing )", "pytts ", line)  # (the product's name: ADR-094)
            line = re.sub(r"pid \d+", "pid N", line)
            line = re.sub(r"after \d+h\d\dm\d\ds", "after T", line)
            lines.append(norm(line))
        out[norm(p.name)] = lines
    return out


def tree(root):
    if not root.exists():
        return []
    return sorted(f"{p.relative_to(root).as_posix()} {p.stat().st_size}" for p in root.rglob("*") if p.is_file())


def catalogue(db):
    if not db or not Path(db).exists():
        return {}
    c = sqlite3.connect(db)
    out = {}
    for t, cols in (("watches", "*"), ("node_sends", "*"), ("node_claims", "*"), ("media", "id, path, remote")):
        try:
            cur = c.execute(f"SELECT {cols} FROM {t} ORDER BY rowid")
        except sqlite3.OperationalError:
            continue
        names = [d[0] for d in cur.description]
        out[t] = [norm(dict(zip(names, r))) for r in cur]
    c.close()
    return out


def compare(what, a, b):
    if a == b:
        print(f"same   {what}")
        return
    FAILS.append(what)
    print(f"DIFFER {what}")
    show_diff(a, b, what)


def show_diff(a, b, path, shown=None):
    shown = shown if shown is not None else [0]
    if shown[0] > 12:
        return
    if isinstance(a, dict) and isinstance(b, dict):
        for k in list(dict.fromkeys(list(a) + list(b))):
            if a.get(k, "<absent>") != b.get(k, "<absent>"):
                show_diff(a.get(k, "<absent>"), b.get(k, "<absent>"), f"{path}.{k}", shown)
        if list(a) != list(b) and set(a) == set(b):
            print(f"  {path}: key order\n    python {list(a)}\n    rust   {list(b)}")
            shown[0] += 1
        return
    if isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        for i, (x, y) in enumerate(zip(a, b)):
            if x != y:
                show_diff(x, y, f"{path}[{i}]", shown)
        return
    shown[0] += 1
    print(f"  {path}:\n    python {json.dumps(a, ensure_ascii=False)[:700]}\n    rust   {json.dumps(b, ensure_ascii=False)[:700]}")


# --------------------------------------------------------------------------- the scenarios
def write(p, n, t=T0):
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(b"\0" * n)
    if t is not None:
        os.utime(p, (t, t))


def fresh(*paths):
    for p in paths:
        if Path(p).is_dir():
            shutil.rmtree(p)
        elif Path(p).exists():
            Path(p).unlink()
    for p in ("logs/runs", "remote_cache"):
        if (HOME / p).exists():
            shutil.rmtree(HOME / p)


async def make_catalogue(db, rows):
    store = await Store(str(db)).open()
    try:
        await rows(store)
        await store.db.commit()
    finally:
        await store.close()


async def play(conf, steps, setup, after):
    """The steps on each side in turn: what each answered, and the state after."""
    got = {}
    for side in (PySide(), RustSide()):
        await setup()
        await side.start(conf)
        answers = []
        for st in steps:
            if callable(st):
                await st()
                continue
            answers.append({"step": st, **(await side.step(st))})
        answers.append({"step": "events", **(await side.step({"do": "events"}))})
        answers.append({"step": "logs", **(await side.step({"do": "logs"}))})
        await side.close()
        got[side.name] = {"answers": [norm(a) for a in answers], "after": await after()}
    return got


def report(name, got, left=None):
    """`left`: the other kinds of file Fusion's status should count, by folder (the original never did)."""
    py, rs = got["python"], got["rust"]
    (WORK / f"answers-{name.replace(' ', '-')}.json").write_text(json.dumps(got, indent=1, ensure_ascii=False))
    for a in py["answers"]:  # (the same error on both sides is the same, but worth seeing)
        if "error" in a:
            print(f"  note: {a['step'] if isinstance(a['step'], str) else a['step']['do']} answered {a['error']!r}")
    for i, (a, b) in enumerate(zip(py["answers"], rs["answers"])):
        step = a["step"] if isinstance(a["step"], str) else a["step"]["do"]
        if step == "status" and isinstance(b.get("ok"), dict):
            compare(f"{name} {i:02d} other kinds left", left, b["ok"].pop("left_kinds", None))
        compare(f"{name} {i:02d} {step}", a, b)
    if len(py["answers"]) != len(rs["answers"]):
        FAILS.append(f"{name} answers")
        print(f"DIFFER {name}: {len(py['answers'])} answers (python) vs {len(rs['answers'])} (rust)")
    for k in py["after"]:
        compare(f"{name} after: {k}", py["after"][k], rs["after"].get(k))


async def local_folders():
    """Folders here with the catalogue: what's taken, what isn't and why, a run of each kind, the voices-only
    recordings taken again once a known voice speaks, sends to another node, the folders' rows."""
    rec, db = WORK / "rec", WORK / "cat.db"
    calls, inner, gated = rec / "Calls", rec / "Calls" / "Inner", rec / "Gated"

    async def setup():
        fresh(rec, db)
        for rel, n in (("a.m4a", 4000), ("b.wav", 5000), ("bad1.m4a", 4000), ("@eaDir/c.m4a", 4000),
                       ("tiny.m4a", 10), ("done.m4a", 4000), ("done2.m4a", 4000), ("vk.m4a", 4000),
                       (".hidden/h.m4a", 4000), ("Inner/keep/k.m4a", 4000), ("Inner/drop/d.m4a", 4000),
                       ("failed-old.m4a", 4000), ("failed-changed.m4a", 4000)):
            write(calls / rel, n)
        write(calls / "new.m4a", 4000, None)
        for done in ("done.m4a", "done2.m4a"):
            (calls / (done + ".transcription.txt")).write_text("words words\n")
        write(rec / "Music" / "song.mp3", 4000)
        write(rec / "Music" / "notes.txt", 100)
        for rel in ("g.m4a", "gk.m4a", "gu.m4a"):
            write(gated / rel, 4000)
        write(rec / "Sent" / "s.m4a", 4000)
        write(rec / "Elsewhere" / "e.m4a", 4000)

        async def rows(store):
            ex = store.db.execute
            for path, opts in ((calls, {"min_size": "1k"}), (inner, {"only": ["keep/**"], "prep": {"preset": "whispers", "vad_threshold": 0.35}}),
                               (gated, {"only_known_voices": True}), (rec / "Sent", {"send_to": "PEERNODE"}),
                               (rec / "Elsewhere", {"nodes": ["SOMEONEELSE"]}), (rec / "Missing", {}),
                               ("ghost:Recordings", {})):
                await ex("INSERT INTO watches(path, enabled, options, added) VALUES (?, 1, ?, ?)",
                         (str(path), json.dumps(opts), T0))
            await ex("INSERT INTO voices(id, name, auto, created) VALUES (1, 'Ayesha', 0, ?), (2, 'Unknown 1', 1, ?)",
                     (T0, T0))
            for i, (p, kind, voice) in enumerate(((calls / "done.m4a", "ok", None), (calls / "vk.m4a", "voices", 1),
                                                  (gated / "gk.m4a", "voices", 1), (gated / "gu.m4a", "voices", 2)), 1):
                await ex("INSERT INTO media(id, path, name, ext, dir, size, mtime_ns, first_seen) "
                         "VALUES (?, ?, ?, ?, ?, 4000, ?, ?)", (i, str(p), p.name, p.suffix, str(p.parent),
                                                                int(T0 * 1e9), T0))
                await ex("INSERT INTO results(media_id, kind, status) VALUES (?, ?, 'ok')", (i, kind))
                if voice:
                    await ex("INSERT INTO speakers(media_id, label, voice_id) VALUES (?, 'S1', ?)", (i, voice))
            # failed before: one unchanged since (not taken by itself), one changed since (taken)
            for i, (name, grown) in enumerate((("failed-old.m4a", 0), ("failed-changed.m4a", 1)), 20):
                f = calls / name
                st = f.stat()
                await ex("INSERT INTO media(id, path, name, ext, dir, size, mtime_ns, first_seen) "
                         "VALUES (?, ?, ?, ?, ?, ?, ?, ?)", (i, str(f), f.name, f.suffix, str(f.parent),
                                                             st.st_size + grown, st.st_mtime_ns, T0))
                await ex("INSERT INTO results(media_id, kind, status) VALUES (?, 'failed', 'FAILED: bad audio')", (i,))
        await make_catalogue(db, rows)
        os.environ["FAKE_RUN_DB"] = str(db)

    async def voice_named():
        c = sqlite3.connect(db)
        c.execute("UPDATE voices SET name = 'Bilal', auto = 0 WHERE id = 2")
        c.commit()
        c.close()

    conf = {"flags": {"db": str(db), "watch_dirs": [str(rec / "Music")], "watch_settle": 300, "watch_interval": 0.5,
                      "graph_auto": False, "graph_dbpedia": "off", "watch_args": "--only-urdu --x 'a b'"},
            "dirs": [], "use_db": True, "runner": RUNNER}
    steps = [{"do": "me"}, {"do": "folders"}, {"do": "scan"}, {"do": "status"}, {"do": "events"},
             {"do": "once"}, {"do": "status"}, {"do": "events"}, {"do": "logs"},
             {"do": "scan"}, voice_named, {"do": "scan"}, {"do": "status"},
             {"do": "file_log", "file": str(calls / "bad1.m4a")},
             {"do": "series"}, {"do": "room", "pending": 3}, {"do": "load"},
             {"do": "command", "list": "/tmp/L.txt", "known": True},
             {"do": "command", "list": "/tmp/L.txt", "prep": ["--level", "whisper", "--silence", "gentle"]},
             {"do": "done", "path": str(calls / "a.m4a")}, {"do": "done", "path": str(calls / "tiny.m4a")}]

    async def after():
        return {"catalogue": catalogue(db), "run logs": run_logs(), "files": tree(rec)}
    got = await play(conf, steps, setup, after)
    os.environ.pop("FAKE_RUN_DB", None)
    report("local", got, left={str(rec / "Music"): {"document": 1}})  # (notes.txt)


async def stopping_runs():
    """A run drained midway (the rest back first in the queue, paused after), its processes paused and resumed,
    the queue's controls, a resumed watcher's next run, a run killed, a run that can't start."""
    rec = WORK / "rec2"
    files = [str(rec / f"x{i}.m4a") for i in range(1, 6)]

    async def setup():
        fresh(rec)
        for f in files:
            write(Path(f), 4000)
        os.environ["FAKE_RUN_SLOW"] = "0.7"

    conf = {"flags": {"db": "", "watch_settle": 0, "watch_interval": 0.5, "watch_batch_files": 4,
                      "graph_auto": False, "graph_dbpedia": "off"}, "dirs": [str(rec)], "use_db": False,
            "runner": RUNNER}
    steps = [{"do": "start_once"}, {"do": "wait_event", "type": "watch.file", "n": 1},
             {"do": "suspend_run"}, {"do": "sleep", "s": 0.3}, {"do": "resume_run"},
             {"do": "drain_run", "then_pause": True}, {"do": "join"}, {"do": "status"},
             {"do": "retry", "files": [files[2]]}, {"do": "skip", "files": [files[3], "/nowhere"]},
             {"do": "reorder", "files": [files[4], files[1], "/nowhere"]}, {"do": "status"},
             {"do": "resume"}, {"do": "start_once"}, {"do": "wait_event", "type": "watch.file", "n": 2},
             {"do": "kill_run"}, {"do": "join"}, {"do": "status"}, {"do": "events"}, {"do": "logs"},
             {"do": "series"}]

    async def after():
        return {"run logs": run_logs(), "files": tree(rec)}
    got = await play(conf, steps, setup, after)
    os.environ.pop("FAKE_RUN_SLOW", None)
    report("stopping", got)

    # a run that can't start: its bookkeeping, then the error
    conf2 = {**conf, "runner": [str(WORK / "no-such-program")]}
    steps2 = [{"do": "scan"}, {"do": "queue_add", "files": files[:2]}, {"do": "runs", "files": files[:2]},
              {"do": "status"}, {"do": "run", "files": files[2:3]}, {"do": "status"}]
    report("cannot start", await play(conf2, steps2, setup, after))


async def remote_folders():
    """A folder on an rclone remote: its rules, listing on its own schedule (and in the background), settling
    between listings, fetching within the mirror's size, a download that fails, a run of mirrored recordings
    with their outputs copied back, Retry by a copy's path; a remote this node hasn't set up."""
    cloud = WORK / "cloud" / "inbox"
    root = f"disk:{cloud}"

    async def setup():
        fresh(WORK / "cloud")
        for rel, n in (("old.m4a", 5000), ("sub/two.wav", 6000), ("@eaDir/thumb.m4a", 5000), (".hidden/x.m4a", 5000),
                       ("notes.txt", 10), ("~$part.m4a", 5000), ("big.m4a", 9000)):
            write(cloud / rel, n)
        write(cloud / "new.m4a", 5000, None)

    async def later_one():
        write(cloud / "later.m4a", 5000)

    async def big_gone():
        (cloud / "big.m4a").unlink()

    conf = {"flags": {"db": "", "watch_settle": 1.0, "remote_poll_minutes": 5, "remote_cache_gb": 8000 / 1024 ** 3,
                      "graph_auto": False, "graph_dbpedia": "off"}, "dirs": [root, "ghost:Recordings"],
            "use_db": False, "runner": RUNNER}
    steps = [{"do": "folders"}, {"do": "scan"}, {"do": "status"},
             {"do": "queue_add", "files": [f"{root}/big.m4a", f"{root}/old.m4a", f"{root}/sub/two.wav"]},
             {"do": "sleep", "s": 1.3}, {"do": "scan"},
             {"do": "list_now"}, {"do": "inline", "on": True}, {"do": "scan"}, {"do": "status"},
             {"do": "inline", "on": False}, later_one, {"do": "queue_add", "files": [f"{root}/new.m4a"]},
             {"do": "list_now"}, {"do": "scan"}, {"do": "wait_listings"}, {"do": "scan"},
             {"do": "fetch", "files": [f"{root}/old.m4a", f"{root}/sub/two.wav"]}, {"do": "events"},
             big_gone, {"do": "fetch", "files": [f"{root}/big.m4a"]}, {"do": "status"},
             {"do": "list_now"}, {"do": "inline", "on": True}, {"do": "scan"},
             {"do": "runs", "files": [f"{root}/old.m4a", f"{root}/sub/two.wav"]}, {"do": "status"},
             {"do": "scan"}]

    async def after():
        return {"remote": tree(cloud), "mirror": tree(HOME / "remote_cache"), "run logs": run_logs()}
    got = await play(conf, steps, setup, after)
    report("remote", got)
    # the copy's path, retried: its remote:path first in the queue (the mirror copy is the run's file)
    local = next((x for x in got["python"]["answers"] if isinstance(x["step"], dict) and x["step"]["do"] == "fetch"),
                 None)
    print(f"       (fetched: {json.dumps(local['ok'])[:200] if local else None})")


async def other_nodes():
    """Remote recordings with another node about: claimed here while there's room, left to a node whose live
    claim has one, waiting for a node with room while this one's queue is full."""
    cloud, db = WORK / "cloud2" / "inbox", WORK / "cat2.db"
    root = f"disk:{cloud}"
    other = P.Identity.load(WORK / "other-node")

    async def setup():
        fresh(WORK / "cloud2", db)
        for i in range(1, 4):
            write(cloud / f"r{i}.m4a", 5000)

        async def rows(store):
            await N.add_peer(store, other.pubkey, "gpu-box", [])
        await make_catalogue(db, rows)

    async def foreign_claim():
        st = (cloud / "r4.m4a")
        write(st, 5000)
        c = sqlite3.connect(db)
        c.execute("INSERT INTO node_claims(fp, node, at, until) VALUES (?, ?, ?, ?)",
                  (N.remote_fp(f"{root}/r4.m4a", 5000, T0), other.id, time.time(), time.time() + 3600))
        c.commit()
        c.close()

    conf = {"flags": {"db": str(db), "watch_settle": 0, "watch_batch_files": 2, "graph_auto": False,
                      "graph_dbpedia": "off"}, "dirs": [root], "use_db": True, "runner": RUNNER}
    steps = [{"do": "inline", "on": True}, {"do": "scan"}, {"do": "status"}, {"do": "load"},
             {"do": "queue_add", "files": [f"{root}/r1.m4a", f"{root}/r2.m4a"]}, foreign_claim,
             {"do": "list_now"}, {"do": "scan"}, {"do": "status"}, {"do": "room"}]

    async def after():
        return {"catalogue": catalogue(db)}
    report("nodes", await play(conf, steps, setup, after))


async def main():
    if not PROBE.exists():
        raise SystemExit(f"build the probe first: {PROBE}")
    cfg = S.load({"graph_auto": False}, None)[0]
    assert ST.create(cfg, "disk", "local", {})["done"]
    for scenario in (local_folders, stopping_runs, remote_folders, other_nodes):
        print(f"--- {scenario.__name__}")
        await scenario()
    print()
    if FAILS:
        print(f"{len(FAILS)} differ: {', '.join(FAILS[:20])}\n(kept: {WORK})")
        sys.exit(1)
    if os.environ.get("WATCH_PARITY_KEEP"):
        print(f"(kept: {WORK})")
    else:
        shutil.rmtree(WORK, ignore_errors=True)
    print("all the same")


if __name__ == "__main__":
    asyncio.run(main())
