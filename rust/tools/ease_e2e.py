"""A busy computer: other programs take the processor, and the real app slows its background work down, then holds it,
says why, lets what a person asked for go on, and carries on by itself when it's calm.

    python3 -I rust/tools/ease_e2e.py [--fusion PROGRAM] [--model ggml-tiny.bin --speech speech.flac]

With a whisper model and a minute or more of speech, a watched folder's transcription is part of it: it stops, a file
added by hand is still transcribed, and the rest carries on afterwards.
Programs that only count keep every core busy for about a minute. It takes about three minutes: calm has to last a
minute before Fusion goes on. The computer should have nothing else to do. Its work is PARITY_FIXTURES/ease-e2e,
removed at the end unless KEEP=1."""
import argparse
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402

base.WORK = base.FIXTURES / "ease-e2e"
check = base.check


def until(what, get, ok, seconds=120, every=0.5):
    last = base.until(what, get, ok, seconds, every)
    check(ok(last), what)
    return last

FLOW = {
    "format": 1, "id": "e2e-ease", "version": 1, "title": "Decode", "enabled": True,
    "triggers": ["manual"], "takes": {"op": "kind", "any": ["audio"]},
    "nodes": [{"id": "sound", "step": "audio.decode"}], "edges": [], "layout": {"nodes": {}},
}


class App(base.App):
    def start(self):
        self.log = self.home.parent / "app.log"
        self.proc = subprocess.Popen([str(self.program), "api", "--port", str(self.port), "--watch"], env=self.env,
                                     cwd=str(self.home.parent), stdout=open(self.log, "a"), stderr=subprocess.STDOUT)
        for _ in range(600):
            time.sleep(0.1)
            if (self.home / "web.token").is_file():
                self.token = (self.home / "web.token").read_text().strip()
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


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--fusion", default=str(base.RUST), help="the program to test")
    ap.add_argument("--model")
    ap.add_argument("--speech")
    a = ap.parse_args()
    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    env.pop("FUSION_EASE", None)
    media, hand = base.WORK / "watched", base.WORK / "by hand"
    for d in (media, hand):
        d.mkdir()
    if a.model:
        with open(home / "config.yml", "a") as f:
            f.write(f"model: {Path(a.model).resolve()}\nengine: whisper\ndiarize: \"off\"\nlanguage: en\nwatch_settle: 1\n"
                    "watch_interval: 2\nworkers: 1\ncpu_workers: 0\n")
        for n in range(3):
            recording(a.speech, media / f"talk {n}.wav", 600 + n)
        recording(a.speech, hand / "mine.wav", 20)
    app = App(env, home)
    app.program = Path(a.fusion).resolve()
    busy = []
    ease = lambda: app.api("GET", "/api/ease")[1]  # noqa: E731

    def start(**more):
        st, r = app.api("POST", "/api/flows/e2e-ease/runs", {"scope": {"by": "all"}, **more})
        check((r or {}).get("run"), f"a run starts ({st})")
        return r["run"]

    def state(r):
        return (app.api("GET", f"/api/flows/runs/{r}")[1].get("run") or {}).get("state")

    def transcribing():
        return bool(app.api("GET", "/api/watch")[1]["status"]["running"])

    try:
        app.start()
        e = ease()
        check(e["on"] and e["level"] == "full" and not e["held"], "it's on, and works at full speed at first")
        st, r = app.api("PUT", "/api/flows/e2e-ease", FLOW)
        check(st in (200, 201), f"a workflow is kept ({st} {'' if st < 300 else str(r)[:300]})")
        if a.model:
            app.api("POST", "/api/watch", {"path": str(media)})
            until("a watched folder is transcribed", transcribing, bool, 60)

        t0 = time.time()
        # (politely, so that what a person asked for isn't starved by the test itself)
        busy = [subprocess.Popen([sys.executable, "-I", "-c", "import os\nif hasattr(os, 'nice'): os.nice(10)\nwhile True: pass"]) for _ in range(os.cpu_count() or 4)]
        seen = []

        def held():
            v = ease()
            if not seen or seen[-1] != v["level"]:
                seen.append(v["level"])
                print(f"      {time.time() - t0:.0f} s: {v['level']}: {v['text']} {v['does']}", flush=True)
            return v

        v = until("background work waits", held, lambda v: v["held"], 120)
        check(seen[-1] == "still" and len(seen) >= 3, f"a step at a time: {', '.join(seen)}")
        check("% of the processor" in v["text"], "it says what's busy")
        check(not app.api("GET", "/api/pause")[1]["here"]["paused"]["paused"], "it isn't the person's own pause")

        if a.model:
            until("its transcription stopped", transcribing, lambda t: not t, 90)
            done = len(list(media.glob("*.srt")))
            check(done < 3, f"before it was through ({done} of 3 done)")
            st, r = app.api("POST", "/api/watch/add", {"files": [str(hand / "mine.wav")]})
            check(st == 200, f"a file added by hand ({st} {'' if st == 200 else str(r)[:200]})")
            until("it's transcribed meanwhile", lambda: list(hand.glob("*.srt")), bool, 120)
        own = start(backfill=True)
        time.sleep(4)
        check(state(own) == "running", "a backfill waits")
        asked = start()
        until("a run a person started goes on", lambda: state(asked), lambda s: s == "done", 60)
        # (Fusion looks every two seconds)
        until("and what follows from it isn't put off either", lambda: ease()["level"], lambda v: v == "one", 10)
        until("one thing at a time, the backfill goes on too", lambda: state(own), lambda s: s == "done", 60)

        st, v = app.api("POST", "/api/ease/go-on", {"minutes": 60})
        check(st == 200 and v["level"] == "full" and v["going_on"] == 60, "go on anyway: at full speed at once")
        st, v = app.api("POST", "/api/ease/go-on", {"minutes": 0})
        check(v["level"] != "full", "and back")
        st, v = app.api("PUT", "/api/ease", {"on": False})
        check(v["level"] == "full" and not v["on"], "switched off, it works at full speed")
        check(json.loads((home / "ease.json").read_text())["on"] is False, "and stays off")
        app.api("PUT", "/api/ease", {"on": True})
        check(app.api("PUT", "/api/ease", {"on": "maybe"})[0] == 400, "nothing but on or off")

        for p in busy:
            p.kill()
            p.wait()
        busy, t1 = [], time.time()
        until("it goes on by itself", held, lambda v: v["level"] == "full", 300, 1)
        check(time.time() - t1 > 45, f"once it's been calm for a while ({time.time() - t1:.0f} s)")
        if a.model:
            until("the watched folder is through", lambda: len(list(media.glob("*.srt"))), lambda n: n == 3, 400)
        log = (home / "logs/api.log").read_text(errors="replace")
        check("this computer is busy" in log and "isn't busy any more" in log, "the log says so")
    finally:
        for p in busy:
            p.kill()
        app.stop()
        if os.environ.get("KEEP") != "1":
            shutil.rmtree(base.WORK, ignore_errors=True)
    print(f"{len(base.PASSED)} ok, {len(base.FAILS)} failed")
    raise SystemExit(1 if base.FAILS else 0)


if __name__ == "__main__":
    main()
