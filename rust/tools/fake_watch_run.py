"""A stand-in for `pytts --json --files-from LIST` in rust/tools/watch_parity.py: the same events a run prints,
for each file in the list (a name with "bad" in it fails), with its transcript written next to it.

    fake_watch_run.py LIST (--known | --all)

FAKE_RUN_SLOW: seconds per file (a run to stop or pause midway). FAKE_RUN_CODE: the exit code.
FAKE_RUN_ARGV: a file each run's argv is added to (as a JSON line). A Ctrl-C ends it with 130.
FAKE_RUN_DB: the catalogue, where a file transcribed gets its result (kind ok) as a real run's would; with
--known, a name with "gu" in it (no known voice speaks) is only indexed, as a real run leaves it."""

import json
import os
import signal
import sqlite3
import sys
import time


def say(ev):
    sys.stdout.write(json.dumps(ev) + "\n")
    sys.stdout.flush()


def main():
    signal.signal(signal.SIGINT, lambda *_: sys.exit(130))
    list_file, mode = sys.argv[1], sys.argv[2]
    if os.environ.get("FAKE_RUN_ARGV"):
        with open(os.environ["FAKE_RUN_ARGV"], "a", encoding="utf-8") as f:
            f.write(json.dumps(sys.argv[2:]) + "\n")
    with open(list_file, encoding="utf-8") as f:
        files = [x for x in f.read().splitlines() if x]
    slow = float(os.environ.get("FAKE_RUN_SLOW") or 0)
    time.sleep(0.3)
    sys.stderr.write(f"fake run: {len(files)} files ({mode})\n")
    sys.stderr.flush()
    time.sleep(0.3)
    sys.stdout.write("not json: warming up\n\n")
    sys.stdout.flush()
    failed = 0
    for i, path in enumerate(files):
        ev = {"event": "progress", "files_done": i, "files_total": len(files), "audio_done_h": round(0.25 * i, 2),
              "x_realtime": 12.5, "lanes": [{"file": path, "stage": "transcribe", "pct": 40 + i}]}
        if i == 0:
            ev["vitals"] = {"cpu_pct": 50.5, "ram_used_gb": 3.25, "gpu_pct": None, "load1": 2}
        say(ev)
        if slow:
            time.sleep(slow)
        name = os.path.basename(path)
        if mode == "--known" and "gu" in name:
            say({"event": "file", "file": path, "kind": "voices", "status": "voices indexed", "seconds": 2.0})
        elif "bad" in name:
            failed += 1
            say({"event": "file", "file": path, "kind": "failed", "status": "error: bad audio", "seconds": 0.5})
        else:
            with open(path + ".transcription.txt", "w", encoding="utf-8") as f:
                f.write("words words\n")
            say({"event": "file", "file": path, "kind": "done", "status": "transcribed", "seconds": 12.5,
                 "audio_seconds": 60.0})
            if os.environ.get("FAKE_RUN_DB"):
                c = sqlite3.connect(os.environ["FAKE_RUN_DB"], timeout=30)
                c.execute("UPDATE results SET kind = 'ok' WHERE media_id IN (SELECT id FROM media WHERE path = ?)",
                          (path,))
                c.commit()
                c.close()
        say({"event": "log", "message": f"did {name}"})
    say({"event": "summary", "files": len(files), "failed": failed, "note": "ünïcödé"})
    sys.exit(int(os.environ.get("FAKE_RUN_CODE") or 0))


if __name__ == "__main__":
    main()
