"""Pausing gives the memory back: how much of it Fusion and its programs take before, during and after a pause, with the
real app, a real whisper model and real speech.

    python3 -I rust/tools/pause_e2e.py --model ggml-small.bin --speech speech.flac [--fusion PROGRAM]

The speech should last some minutes: Fusion drops a sentence said over and over.
First a workflow hears a long recording (the speech) inside Fusion: pause now, measure, resume. Then the
watcher has two more transcribed in a program of its own: pause now, measure, stop Fusion and start it again (still
paused), resume. All of it must end, every word there once. --measure only prints numbers, up to the restart (for an
older Fusion).
Its work is PARITY_FIXTURES/pause-e2e, removed at the end unless KEEP=1. It takes two or three minutes."""
import argparse
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402

base.WORK = base.FIXTURES / "pause-e2e"
check, until = base.check, base.until


def tree(pid):
    """Every process from this one down: {pid: (name, state, MB it takes for itself)}."""
    if sys.platform == "darwin":
        return tree_mac(pid)
    kids, out = {}, {}
    for p in Path("/proc").iterdir():
        if p.name.isdigit():
            try:
                name, rest = re.match(r"\d+ \((.*)\) (.*)", (p / "stat").read_text(), re.S).groups()
                kids.setdefault(int(rest.split()[1]), []).append((int(p.name), name, rest.split()[0]))
            except (OSError, AttributeError):
                pass
    todo = [(pid, "fusion", "")]
    while todo:
        p, name, state = todo.pop()
        try:
            pss = re.search(r"^Pss:\s+(\d+)", Path(f"/proc/{p}/smaps_rollup").read_text(), re.M)
            out[p] = (name, state, int(pss.group(1)) // 1024 if pss else 0)
        except OSError:
            pass
        todo += kids.get(p, [])
    return out


def tree_mac(pid):
    """The same on a Mac, which has no /proc: `top` gives the memory Activity Monitor shows."""
    kids, out = {}, {}
    for line in subprocess.run(["ps", "-axo", "pid=,ppid=,state=,comm="], capture_output=True, text=True).stdout.splitlines():
        p, parent, state, name = line.split(None, 3)
        kids.setdefault(int(parent), []).append((int(p), name.rsplit("/", 1)[-1], state[0]))
    todo = [(pid, "fusion", "")]
    while todo:
        p, name, state = todo.pop()
        top = subprocess.run(["top", "-l", "1", "-pid", str(p), "-stats", "pid,mem"], capture_output=True, text=True).stdout
        mem = re.search(rf"^{p}\s+(\d+)([BKMG])", top, re.M)
        if mem:
            out[p] = (name, state, int(int(mem.group(1)) * {"B": 2**-20, "K": 2**-10, "M": 1, "G": 1024}[mem.group(2)]))
        todo += kids.get(p, [])
    return out


def memory(app, when):
    t = tree(app.proc.pid)
    total = sum(m for _, _, m in t.values())
    print(f"      {when}: {total} MB in {len(t)} programs "
          f"({', '.join(f'{n} {m} MB' + (' stopped' if s == 'T' else '') for n, s, m in sorted(t.values(), key=lambda x: -x[2])[:4])})",
          flush=True)
    return total, len(t)


HEAR = {
    "format": 1, "id": "e2e-hear", "version": 1, "title": "Hear", "enabled": True,
    "triggers": ["manual"], "takes": {"op": "kind", "any": ["audio"]},
    "nodes": [{"id": "sound", "step": "audio.decode"}, {"id": "hear", "step": "asr.whisper"}],
    "edges": [{"from": "sound.audio", "to": "hear.audio"}], "layout": {"nodes": {}},
}


class App(base.App):
    def start(self):
        self.log = self.home.parent / "app.log"
        self.proc = subprocess.Popen([str(self.program), "api", "--port", str(self.port), *self.args], env=self.env,
                                     cwd=str(self.home.parent), stdout=open(self.log, "a"), stderr=subprocess.STDOUT)
        for _ in range(600):
            time.sleep(0.1)
            tok = self.home / "web.token"
            if tok.is_file():
                self.token = tok.read_text().strip()
                try:
                    if self.api("GET", "/api/info")[0] == 200:
                        return
                except OSError:
                    pass
        raise SystemExit(f"the app didn't start: see {self.log}")


def recording(speech, to, seconds):
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-stream_loop", "-1", "-i", speech, "-t", str(seconds), "-ar", "16000",
                    "-ac", "1", str(to)], check=True)
    os.utime(to, (time.time() - 9999,) * 2)


def pause(app, a, ok, what, busy):
    """Pause now, and how much memory is left once it says it's paused (or after a while)."""
    t = time.time()
    st, r = app.api("POST", "/api/pause", {"mode": "now", "where": "here"})
    check(st == 200, f"{what}: paused now ({st})")
    print("      it says:", json.dumps(app.api("GET", "/api/pause")[1]["here"]["paused"]), flush=True)
    state = lambda: app.api("GET", "/api/pause")[1]["here"]["paused"]  # noqa: E731
    while time.time() - t < 60 and not (state().get("state") == "paused" and not state().get("models")):
        time.sleep(0.5)
    took = time.time() - t
    time.sleep(3)
    left, _ = memory(app, f"paused ({took:.0f} s)")
    print("      it says:", json.dumps(state()), flush=True)
    ok(took < 45, f"{what}: stopped in time ({took:.0f} s)")
    ok(left < busy - Path(a.model).stat().st_size / 2**20 * 0.9, f"{what}: the model's memory went back ({busy} > {left} MB)")
    return left


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--fusion", default=str(base.RUST))
    a.add_argument("--model", required=True)
    a.add_argument("--speech", required=True)
    a.add_argument("--minutes", type=float, default=2)
    a.add_argument("--measure", action="store_true")
    a = a.parse_args()
    ok = (lambda good, what: print(f"      {'yes' if good else 'NO'}: {what}", flush=True)) if a.measure else check
    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    media = base.WORK / "watched"
    media.mkdir()
    recording(a.speech, base.WORK / "media/2024-03-02 Launch planning.wav", a.minutes * 60)  # (recording m1 of the fixture)
    for n in (1, 2):
        recording(a.speech, media / f"talk {n}.wav", a.minutes * 60 + n)
    with open(home / "config.yml", "a") as f:
        f.write(f"model: {Path(a.model).resolve()}\nengine: whisper\ndiarize: \"off\"\nlanguage: en\nwatch_settle: 1\n"
                "watch_interval: 2\nworkers: 1\ncpu_workers: 0\n")
    app = App(env, home)
    app.program, app.args = Path(a.fusion).resolve(), ["--watch"]
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(1))  # (so Fusion is stopped with it)
    app.start()
    try:
        memory(app, "just started")
        st, flows = app.api("GET", "/api/flows")
        for f in (flows or {}).get("flows", []):
            if "resource.added" in f.get("triggers", []) and f.get("enabled"):
                app.api("PATCH", f"/api/flows/{f['id']}", {"enabled": False})
        st, r = app.api("PUT", "/api/flows/e2e-hear", HEAR)
        check(st in (200, 201), f"a workflow is kept ({st} {str(r)[:200]})")
        st, r = app.api("POST", "/api/flows/e2e-hear/runs", {"scope": {"by": "ids", "ids": ["m1"]}})
        run = (r or {}).get("run")
        check(run, f"the workflow started ({st} {'' if run else str(r)[:300]})")

        def hearing():
            items = (app.api("GET", f"/api/flows/runs/{run}/items?limit=100")[1] or {}).get("items", [])
            return {i["node"]: i["state"] for i in items}.get("hear")

        until("the workflow hears", hearing, lambda s: s == "running", 60)
        time.sleep(20)
        busy, _ = memory(app, "a workflow at work")
        pause(app, a, ok, "the workflow", busy)
        ok(hearing() == "ready", f"its step waits to go on ({hearing()})")
        app.api("POST", "/api/pause/resume", {"where": "here"})
        until("the workflow ended after Resume", hearing, lambda s: s in ("done", "failed"), 240)
        check(hearing() == "done", f"it's done ({hearing()})")

        st, r = app.api("POST", "/api/watch", {"path": str(media)})
        check(st == 200, f"a folder is watched ({st} {str(r)[:200]})")
        until("its recordings are transcribed by a program of its own", lambda: len(tree(app.proc.pid)), lambda n: n > 1, 60)
        time.sleep(25)
        busy, _ = memory(app, "a transcription at work")
        pause(app, a, ok, "the transcription", busy)
        ok(len(tree(app.proc.pid)) == 1, "no program of Fusion's is left but Fusion")
        if a.measure:
            return

        app.stop()
        app.start()
        st, p = app.api("GET", "/api/pause")
        check(p["here"]["paused"].get("paused") is True, "started again, it's still paused")
        time.sleep(8)
        memory(app, "started again, paused")
        check(len(tree(app.proc.pid)) == 1, "and nothing started")
        app.api("POST", "/api/pause/resume", {"where": "here"})
        texts = until("both recordings are transcribed after Resume", lambda: sorted(media.glob("*.srt")), lambda t: len(t) == 2, 300)
        for t in texts or []:
            starts = re.findall(r"^(\d\d:\d\d:\d\d),\d+ -->", t.read_text(), re.M)
            check(starts and starts == sorted(starts) and int(starts[-1][3:5]) * 60 + int(starts[-1][6:]) > a.minutes * 60 - 30,
                  f"{t.name}: every part is there once, in order ({len(starts)} lines, to {starts[-1:]})")
    finally:
        app.stop()
        if not a.measure and "KEEP" not in os.environ:
            shutil.rmtree(base.WORK, ignore_errors=True)
    print("pause: " + ("all passed" if not base.FAILS else f"{len(base.FAILS)} failed"))
    sys.exit(bool(base.FAILS))


main()
