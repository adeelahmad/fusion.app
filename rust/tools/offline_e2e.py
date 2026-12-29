#!/usr/bin/env python3
"""Two Fusions, and a connection cut at the worst moments (ADR-156).

A "mac" hands whisper runs to a "gpu" node. Every link between them goes through a proxy that can be cut, or go
silent, as when a computer sleeps; either Fusion can be killed, as when the power goes. Whatever happens, each task
is done once and its result arrives. All data is invented; the speech comes from the file given.

    python3 -I rust/tools/offline_e2e.py --model ggml-tiny.bin --speech speech.wav [--only cut,kills] [--jobs 2]

`--model` is a whisper.cpp model, `--speech` a WAV of a few seconds of speech. Nothing is downloaded, and nothing
outside $TMPDIR is written.
"""
import argparse
import concurrent.futures
import json
import os
import random
import re
import shutil
import signal
import socket
import sqlite3
import subprocess
import tempfile
import threading
import time
import traceback
import urllib.error
import urllib.request
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ARGS = None


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Link:
    """A connection that can be cut: "drop" ends it and refuses new ones, "hole" swallows everything in silence."""

    def __init__(self, target):
        self.target, self.mode, self.pairs = target, "up", []
        self.limit = None  # cut once so many more bytes went out
        self.sent = 0
        self.listener = socket.socket()
        self.listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.listener.bind(("127.0.0.1", 0))
        self.port = self.listener.getsockname()[1]
        self.listener.listen(64)
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            c, _ = self.listener.accept()
            if self.mode == "drop":
                c.close()
                continue
            try:
                t = socket.create_connection(("127.0.0.1", self.target), timeout=5)
                t.settimeout(None)
            except OSError:
                c.close()
                continue
            self.pairs.append((c, t))
            threading.Thread(target=self.pump, args=(c, t, True), daemon=True).start()
            threading.Thread(target=self.pump, args=(t, c, False), daemon=True).start()

    def pump(self, a, b, out):
        try:
            while data := a.recv(65536):
                self.sent += len(data) if out else 0
                if out and self.limit is not None:
                    self.limit -= len(data)
                    if self.limit <= 0:
                        self.limit = None
                        self.cut()
                if self.mode == "up":
                    b.sendall(data)
        except OSError:
            pass
        for s in (a, b):
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def cut(self, mode="drop"):
        self.mode = mode
        if mode == "drop":
            pairs, self.pairs = self.pairs, []
            for s in (s for p in pairs for s in p):
                try:
                    s.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass

    def join(self):
        self.cut("drop")
        self.mode = "up"


class Machine:
    def __init__(self, work, name, home=None):
        self.work, self.name, self.port, self.node_port = work, name, free_port(), free_port()
        self.home, self.media = work / name, work / f"{name}-media"
        shutil.copytree(home or ROOT / "rust/fixture/home", self.home,
                        ignore=shutil.ignore_patterns("logs", "web.token", *([] if home else ["node.key"])))
        cfg = {"node_enabled": True, "node_port": self.node_port, "node_name": name, "node_sync_seconds": 5}
        lines = [x for x in (self.home / "config.yml").read_text().splitlines() if x.split(":")[0] not in cfg]
        lines += [f"{k}: {json.dumps(v)}" for k, v in cfg.items()]
        (self.home / "config.yml").write_text("\n".join(lines) + "\n")
        if not home:
            self.speech()
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
        lib = next((p for p in [ARGS.bin.parent / "libonnxruntime.so", ARGS.bin.parent / "lib/libonnxruntime.so"]
                    if p.exists()), None)
        if lib:
            self.env.setdefault("ORT_DYLIB_PATH", str(lib))
        self.env.update(PYTTS_HOME=str(self.home), TZ="UTC", LANG="C.UTF-8", NO_PROXY="127.0.0.1,localhost")
        self.proc, self.token = None, ""

    def speech(self):
        """Its first four recordings are speech, each a little different."""
        self.media.mkdir()
        with wave.open(str(ARGS.speech)) as w:
            params, data = w.getparams(), w.readframes(w.getnframes())
        con = sqlite3.connect(self.home / "pytts.db")
        with con:
            for i in (1, 2, 3, 4):
                p = self.media / f"talk {i}.wav"
                with wave.open(str(p), "wb") as w:
                    w.setparams(params)
                    w.writeframes(data * 2 + data[: 16000 * i])
                con.execute("UPDATE media SET path = ?, dir = ? WHERE id = ?", (str(p), str(self.media), i))
        con.close()

    def start(self):
        (self.home / "web.token").unlink(missing_ok=True)
        with open(self.log, "a") as log:
            self.proc = subprocess.Popen([str(ARGS.bin), "api", "--port", str(self.port)], env=self.env,
                                         cwd=str(self.work), stdout=log, stderr=log, start_new_session=True)
        for _ in range(600):
            time.sleep(0.1)
            if (self.home / "web.token").is_file():
                self.token = (self.home / "web.token").read_text().strip()
                if self.api("GET", "/api/info")[0] == 200:
                    return self
        raise AssertionError(f"{self.name} didn't start: {self.log.read_text()[-600:]}")

    @property
    def log(self):
        return self.work / f"{self.name}.log"

    def api(self, method, path, body=None):
        req = urllib.request.Request(
            f"http://127.0.0.1:{self.port}{path}", data=None if body is None else json.dumps(body).encode(),
            method=method, headers={"Authorization": f"Bearer {self.token}", "X-Fusion": "1",
                                    "Content-Type": "application/json"})
        try:
            with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=60) as r:
                return r.status, json.loads(r.read() or b"null")
        except urllib.error.HTTPError as e:
            return e.code, e.read().decode("utf-8", "replace")
        except OSError as e:
            return 0, str(e)

    def kill(self):
        """As when the power goes."""
        if self.proc:
            os.killpg(self.proc.pid, signal.SIGKILL)
            self.proc.wait()
            self.proc = None

    def left(self, side):
        """What's still written down of tasks, `kept` for others or `handed` to them."""
        d = self.home / "sandbox-remote" / side
        return sorted(p.name for p in d.iterdir() if p.name != "quiet.json") if d.is_dir() else []


def until(what, f, seconds=150):
    end, v = time.time() + seconds, None
    while time.time() < end:
        v = f()
        if v:
            return v
        time.sleep(0.1)
    raise AssertionError(f"waited {seconds} s in vain: {what}: {v}")


class Pair:
    """A mac and its node, each reached through a link that can be cut."""

    def __init__(self, work):
        self.mac, self.gpu = Machine(work, "mac"), Machine(work, "gpu")
        self.all = [self.mac, self.gpu]
        self.mac.start(), self.gpu.start()
        self.out, self.back = Link(self.gpu.node_port), Link(self.mac.node_port)
        for a, b, link in ((self.mac, self.gpu, self.out), (self.gpu, self.mac, self.back)):
            key = b.api("GET", "/api/nodes")[1]["self"]["pubkey"]
            st, r = a.api("POST", "/api/nodes/trust",
                          {"pubkey": key, "name": b.name, "addresses": [f"127.0.0.1:{link.port}"]})
            assert st == 200, r
        self.node = self.gpu.api("GET", "/api/nodes")[1]["self"]["id"]
        whisper = {"model": str(ARGS.model), "language": "en", "run_on": f"node:{self.node}"}
        st, r = self.mac.api("PUT", "/api/flows/far", {
            "title": "Far", "triggers": ["manual"],
            "nodes": [{"id": "decode", "step": "audio.decode"}, {"id": "vad", "step": "audio.vad"},
                      {"id": "whisper", "step": "asr.whisper", "params": whisper}],
            "edges": [{"from": "decode.audio", "to": "whisper.audio"}, {"from": "decode.audio", "to": "vad.audio"},
                      {"from": "vad.spans", "to": "whisper.spans"}]})
        assert st == 200, r

    def cut(self, mode="drop"):
        self.out.cut(mode), self.back.cut(mode)

    def join(self):
        self.out.join(), self.back.join()

    def run(self, ids, on=None):
        st, r = (on or self.mac).api("POST", "/api/flows/far/runs",
                                     {"scope": {"by": "ids", "ids": [f"m{i}" for i in ids]}})
        assert st == 200, r
        return r["run"]

    def items(self, run, on=None):
        r = (on or self.mac).api("GET", f"/api/flows/runs/{run}/items?limit=100")[1]
        return [i for i in r["items"] if i["node"] == "whisper"] if isinstance(r, dict) else []

    def done(self, run, n, on=None):
        """All of a run's results here, or what stands in the way."""
        items = self.items(run, on)
        bad = [i.get("error") for i in items if i["state"] in ("failed", "skipped", "cancelled")]
        assert not bad, bad
        return len(items) == n and all(i["state"] == "done" for i in items)

    def handed(self, n):
        """The node has n tasks whole (not just begun)."""
        d = self.mac.home / "sandbox-remote/handed"
        return sum('"stage":"there"' in f.read_text() for f in d.glob("*.json")) == n

    def did(self):
        """How many tasks the node carried out."""
        return len(re.findall(r"whisper done for", self.gpu.log.read_text()))

    def clean(self):
        until("nothing is left on either side",
              lambda: not self.gpu.left("kept") and not self.mac.left("handed"), 30)

    def stop(self):
        for m in self.all:
            m.kill()


def cut(p, _):
    """The link goes silent in the middle of the work; the mac is killed; the node restarts. It all arrives."""
    run = p.run([1, 2, 3])
    until("the node has all three", lambda: p.handed(3))
    p.cut("hole")
    p.mac.kill()
    until("the node goes on alone", lambda: p.did() == 3)
    p.gpu.kill()
    p.gpu.start()
    p.mac.start()
    p.join()
    until("the results arrive", lambda: p.done(run, 3), 400)
    assert p.did() == 3, f"done {p.did()} times"
    p.clean()


def sending(p, seed):
    """The link breaks again and again while files are sent: what arrived isn't sent again, nothing is done twice."""
    rnd = random.Random(seed)
    p.out.limit = rnd.randrange(50_000, 900_000)
    run = p.run([1, 2, 3])
    for _ in range(4):
        until("it broke", lambda: p.out.mode == "drop" or p.done(run, 3))
        time.sleep(rnd.random())
        p.out.limit = rnd.randrange(300_000, 1_500_000)
        p.out.mode = "up"
    p.out.limit = None
    p.join()
    until("the results arrive", lambda: p.done(run, 3), 400)
    assert p.did() == 3, f"done {p.did()} times"
    p.clean()


def model(p, _):
    """The link breaks four times while the model is sent: it goes on from where it stopped, and the mac writes no copy."""
    size = ARGS.model.stat().st_size
    p.out.sent = 0
    p.out.limit = size // 4
    run = p.run([1])
    for _ in range(4):
        until("it broke", lambda: p.out.mode == "drop")
        assert not list((p.mac.home / "sandbox-remote").glob("out/*")), "a copy of the model on the sender's disk"
        p.out.limit = size // 4
        p.out.mode = "up"
    p.out.limit = None
    p.join()
    until("the result arrives", lambda: p.done(run, 1), 400)
    # as text on the wire a byte is 4/3; a piece or two is lost at each break
    most = size * 4 / 3 * 1.1 + 4 * 6_000_000
    assert p.out.sent < most, f"{p.out.sent:,} bytes went out for a model of {size:,}"
    print(f"       model: {size:,} bytes, {p.out.sent:,} on the wire over five links", flush=True)
    p.clean()


def kills(p, seed):
    """The mac, then the node, killed at random moments. No task is lost, and none that ended is done again."""
    rnd = random.Random(seed)
    run = p.run([1, 2, 3, 4])
    for n in range(8):
        m = p.mac if n % 2 == 0 else p.gpu
        time.sleep(rnd.random() * 2.5)
        m.kill()
        time.sleep(rnd.random())
        m.start()
    until("the results arrive", lambda: p.done(run, 4), 400)
    assert p.did() == 4, f"done {p.did()} times"
    p.clean()


def called_off(p, _):
    """A run cancelled while the node is away: the node is told once it's back, and does no more of it."""
    run = p.run([1, 2, 3, 4])
    until("the node has them", lambda: p.handed(4))
    p.cut()
    st, r = p.mac.api("POST", f"/api/flows/runs/{run}/cancel")
    assert st == 200, r
    p.join()
    p.clean()
    assert p.did() < 4, "it all went on"


def pause(p, _):
    """A pause pressed while the node is away is kept, also through a restart, and told once it's back."""
    p.cut()
    st, r = p.mac.api("POST", "/api/pause", {"mode": "now", "where": p.node})
    assert st == 200 and r["results"][0].get("waiting"), r
    node = p.mac.api("GET", "/api/pause")[1]["nodes"][0]
    assert node["waiting"] == "pause", node
    p.mac.kill()
    p.mac.start()
    p.join()
    until("the node is paused", lambda: p.gpu.api("GET", "/api/pause")[1]["here"]["paused"]["paused"], 40)
    until("the mac knows", lambda: not p.mac.api("GET", "/api/pause")[1]["nodes"][0]["waiting"], 20)
    # work sent meanwhile waits there, and says why
    run = p.run([1])
    until("it waits there", lambda: any("paused" in (i.get("error") or i.get("note") or "") for i in p.items(run)))
    assert p.did() == 0
    # the last press counts
    p.cut()
    for path, body in (("/api/pause", {"mode": "now", "where": p.node}), ("/api/pause/resume", {"where": p.node})):
        assert p.mac.api("POST", path, body)[0] == 200
    p.join()
    until("it goes on", lambda: p.done(run, 1), 400)


def edits(p, _):
    """The same recording edited on both sides while apart: both end with the same, and other edits are all kept."""
    p.mac.api("POST", "/api/nodes/sync")
    path = "/api/files/{}/meta"
    p.cut()
    for m, title in ((p.mac, "Named on the mac"), (p.gpu, "Named on the node")):
        st, r = m.api("PATCH", path.format(1), {"title": title})
        assert st == 200, r
    assert p.mac.api("PATCH", path.format(2), {"title": "Only here"})[0] == 200
    assert p.gpu.api("PATCH", path.format(3), {"title": "Only there"})[0] == 200
    p.join()

    def titles(m):
        con = sqlite3.connect(f"file:{m.home / 'pytts.db'}?mode=ro", uri=True)
        got = [r[0] for r in con.execute("SELECT title FROM media WHERE id IN (1, 2, 3) ORDER BY id")]
        con.close()
        return got

    until("both have the same", lambda: titles(p.mac) == titles(p.gpu)
          and titles(p.mac)[1:] == ["Only here", "Only there"], 60)
    assert titles(p.mac)[0].startswith("Named on the")


def takeover(p, _):
    """The mac is lost with work out. A new one from its backup carries on; the old one wakes up and is refused."""
    p.mac.kill()
    copy = p.mac.work / "backup"
    shutil.copytree(p.mac.home, copy)
    p.mac.start()
    # after the backup: the new mac knows nothing of this run
    run = p.run([1, 2])
    until("the node has them", lambda: p.handed(2))
    p.mac.kill()
    until("the node goes on alone", lambda: p.did() == 2)
    (copy / "restored-from.json").write_text("{}")
    new = Machine(p.mac.work, "new", home=copy)
    p.all.append(new)
    p.back.target = new.node_port
    new.start()
    run = p.run([1, 2], on=new)
    until("the work done already is its result", lambda: p.done(run, 2, on=new))
    assert p.did() == 2, f"done {p.did()} times"
    assert not new.api("GET", "/api/nodes")[1]["self"]["replaced"]
    # the old one wakes up: the node refuses it, also after a restart, and it says so
    p.gpu.kill()
    p.gpu.start()
    p.mac.start()
    until("the old one knows", lambda: p.mac.api("GET", "/api/nodes")[1]["self"]["replaced"], 40)
    run = p.run([3])
    time.sleep(3)
    assert not p.done(run, 1) and p.did() == 2
    run = p.run([4], on=new)
    until("the new one goes on", lambda: p.done(run, 1, on=new))
    # and back again, when its owner says so
    p.back.target = p.mac.node_port
    assert p.mac.api("POST", "/api/nodes/take-over")[0] == 200
    until("the new one knows", lambda: new.api("GET", "/api/nodes")[1]["self"]["replaced"], 40)


ALL = {f.__name__: f for f in (cut, sending, model, kills, called_off, pause, edits, takeover)}


def one(name, n, top):
    work = top / f"{name}-{n}"
    work.mkdir()
    began, p = time.time(), None
    try:
        p = Pair(work)
        ALL[name](p, ARGS.seed + n)
        why = ""
    except Exception as e:  # said below, with the logs kept
        why = "".join(traceback.format_exception(e)[-2:]).strip()
    finally:
        if p:
            p.stop()
    print(f"{'FAILED' if why else 'ok':6} {name} {n} ({time.time() - began:.0f} s) {why and why + f' ({work})'}",
          flush=True)
    if not why:
        shutil.rmtree(work, ignore_errors=True)
    return not why


def main():
    global ARGS
    a = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    a.add_argument("--bin", type=Path, default=ROOT / "rust/app/target/release/fusion")
    a.add_argument("--model", type=Path, required=True)
    a.add_argument("--speech", type=Path, required=True)
    a.add_argument("--only", default=",".join(ALL))
    a.add_argument("--times", type=int, default=1)
    a.add_argument("--jobs", type=int, default=2)
    a.add_argument("--seed", type=int, default=random.randrange(10_000))
    ARGS = a.parse_args()
    ARGS.model, ARGS.speech, ARGS.bin = ARGS.model.resolve(), ARGS.speech.resolve(), ARGS.bin.resolve()
    top = Path(tempfile.mkdtemp(prefix="fusion-offline-"))
    print(f"seed {ARGS.seed}")
    with concurrent.futures.ThreadPoolExecutor(ARGS.jobs) as pool:
        ok = list(pool.map(lambda x: one(*x, top), [(n, i) for i in range(ARGS.times) for n in ARGS.only.split(",")]))
    print(f"{sum(ok)} of {len(ok)} held")
    raise SystemExit(0 if all(ok) else 1)


if __name__ == "__main__":
    main()
