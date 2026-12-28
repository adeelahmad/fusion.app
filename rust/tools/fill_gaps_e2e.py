"""Transcribing the rest of a recording that voice rules transcribed in part (ADR-133), with the real app and a stand-in
for whisper (a program that writes one line for each beep it hears, named by the beep's pitch):

    python3 -I rust/tools/fill_gaps_e2e.py [--fusion PROGRAM]

A recording of five beeps is transcribed; two of its lines are taken out, as a voice rule leaves them out, and one that
stays is corrected by hand. `--fill-gaps` must add the two and nothing else: the corrected line stays corrected, the
others stay as they were, the recording is no longer partly transcribed, and a second time changes nothing. The same with
`--partial`, which finds the recording by itself. Its work is PARITY_FIXTURES/fill-gaps-e2e, removed at the end unless
KEEP=1. It takes some seconds."""
import argparse
import json
import math
import os
import shutil
import sqlite3
import struct
import subprocess
import sys
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORK = Path(os.environ.get("PARITY_FIXTURES") or Path.home() / "scratch/fixtures") / "fill-gaps-e2e"
RATE = 16000
PITCHES = [300, 450, 600, 750, 900]
FAILS = []

STAND_IN = '''#!%s -I
import json, struct, sys, wave
a = sys.argv
with wave.open(a[a.index("-f") + 1]) as w:
    rate, n = w.getframerate(), w.getnframes()
    x = struct.unpack("<%%dh" %% (n * w.getnchannels()), w.readframes(n))[::w.getnchannels()]
step, out, run = rate // 10, [], None
for k in range(0, len(x) + step, step):
    part = x[k:k + step]
    if part and max(map(abs, part)) > 800:
        run = [k, k + step] if run is None else [run[0], k + step]
    elif run:
        y = x[run[0] + step:run[1] - step]
        if len(y) > rate // 2:
            hz = sum(p < 0 <= q for p, q in zip(y, y[1:])) * rate / len(y)
            out.append({"offsets": {"from": run[0] * 1000 // rate, "to": run[1] * 1000 // rate},
                        "text": " the beep of %%d is heard here" %% (round(hz / 50) * 50)})
        run = None
base = a[a.index("-of") + 1]
json.dump({"result": {"language": "en"}, "transcription": out}, open(base + ".json", "w"))
open(base + ".txt", "w").write("".join(s["text"] + "\\n" for s in out))
''' % sys.executable


def check(ok, what):
    print(("ok   " if ok else "FAIL ") + what, flush=True)
    if not ok:
        FAILS.append(what)


def recording(path):
    """Five beeps of three seconds, three seconds of quiet around each."""
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        for hz in PITCHES:
            w.writeframes(bytes(2 * 3 * RATE))
            w.writeframes(b"".join(struct.pack("<h", int(9000 * math.sin(2 * math.pi * hz * n / RATE)))
                                   for n in range(3 * RATE)))
        w.writeframes(bytes(2 * 3 * RATE))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--fusion", default=str(ROOT / "rust/app/target/release/fusion"))
    a = ap.parse_args()
    shutil.rmtree(WORK, ignore_errors=True)
    home, rec = WORK / "home", WORK / "rec"
    for d in (home, rec, WORK / "tmp"):
        d.mkdir(parents=True)
    whisper, model, db = WORK / "whisper-stand-in", WORK / "model.bin", home / "catalogue.db"
    whisper.write_text(STAND_IN)
    whisper.chmod(0o755)
    model.write_bytes(b"not a model")
    talk = rec / "talk.wav"
    recording(talk)
    env = {"PATH": os.environ["PATH"], "HOME": str(home), "PYTTS_HOME": str(home), "TMPDIR": str(WORK / "tmp"),
           "PYTTS_WHISPER_ENGINE": "program", "FUSION_SECRETS": "file"}

    def run(*more):
        r = subprocess.run([a.fusion, "run", "-m", str(model), "--whisper-bin", str(whisper), "--db", str(db), "--no-vad",
                            "--diarize", "off", "--no-classify", "--no-prepare", "--no-cleanup", "--no-translate", "--json",
                            *more], env=env, cwd=WORK, capture_output=True, text=True, timeout=300)
        if r.returncode:
            print(r.stdout[-1500:], r.stderr[-1500:])
        return r

    def ask(sql, *args):
        with sqlite3.connect(db) as c:
            return c.execute(sql, args).fetchall()

    def lines():
        return [t.strip() for (t,) in ask("SELECT text FROM segments ORDER BY idx")]

    def left_out():
        """As a voice rule leaves it: the lines of the second and fourth beeps aren't there, the first is corrected."""
        ask("DELETE FROM segments WHERE text LIKE '%of 450 %' OR text LIKE '%of 750 %'")
        for k, (i,) in enumerate(ask("SELECT idx FROM segments ORDER BY idx")):
            ask("UPDATE segments SET idx = ? WHERE idx = ?", k, i)
        ask("UPDATE segments SET text = 'John put this line right' WHERE idx = 0")
        ask("UPDATE results SET settings = json_remove(json_set(settings, '$.voice_rules', "
            "json('{\"applied\": [\"only these voices\"], \"lines_left_out\": 2}')), '$.filled_gaps')")

    whole = [f"the beep of {hz} is heard here" for hz in PITCHES]
    fixed = ["John put this line right", *whole[1:]]
    r = run(str(talk))
    check(r.returncode == 0 and lines() == whole, f"a recording transcribed: {lines()}")
    for how in ([str(talk), "--fill-gaps"], ["--partial"]):
        left_out()
        check(lines() == [fixed[0], fixed[2], fixed[4]], f"partly transcribed, one line corrected {how[-1]}")
        r = run(*how)
        check(r.returncode == 0 and lines() == fixed,
              f"{how[-1]} adds the two lines left out and keeps the correction: {lines()}")
        filled = json.loads(ask("SELECT settings FROM results")[0][0]).get("filled_gaps") or {}
        check(filled.get("lines_added") == 2, f"it's no longer partly transcribed: {filled}")
    run(str(talk), "--fill-gaps")
    check(lines() == fixed, "once more: nothing changes")
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(WORK, ignore_errors=True)
    print("all passed" if not FAILS else f"{len(FAILS)} failed")
    return bool(FAILS)


if __name__ == "__main__":
    sys.exit(main())
