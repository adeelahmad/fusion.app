"""Audio prints, the original's (pytts/prints.py) against the port's (rust/prints/examples/printscan.rs):

1. prints: the hashes and frames of recordings, bit for bit (a 30-minute one is read in four blocks; a
   stereo one is made mono first);
2. numpy's float32 log10, which the spectrum's levels go through: every float32 a spectrum can give;
3. the index both ways: the same saves, flushes and merges by each app, then each app reads the
   other's index; finds, hits, ids and stats must be the same, and the runs' files and the log byte
   for byte; the merge lock is the same lock;
4. with --existing DIR WAV, an index the original made (copied first): the port reads it and finds and
   hits what the original does, and the WAV's print is the one in it.

Usage (cargo build --release --example printscan in rust/prints first):
  python3.11 -I rust/tools/prints_parity.py rust/app/target/release/examples/printscan \\
      [--audio REC] [--existing DIR WAV]
REC is a recording of a few minutes or more (default /home/claude/bench/rec.m4a); clips of it are cut with
ffmpeg into a temporary folder (TMPDIR), removed at the end."""

import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)

import numpy as np  # noqa: E402

from pytts import prints as P  # noqa: E402

FAILS = []


def check(what, want, got):
    if want == got:
        print("same     ", what)
    else:
        FAILS.append(what)
        print("DIFFERS  ", what)
        print("  python:", json.dumps(want)[:500])
        print("  rust:  ", json.dumps(got)[:500])


def rust(exe, *args):
    out = subprocess.run([exe, *[str(a) for a in args]], capture_output=True, text=True)
    if out.returncode:
        raise SystemExit(f"printscan {' '.join(map(str, args))}: {out.stderr.strip()}")
    return json.loads(out.stdout) if out.stdout.strip() else None


def cut(src, dest, start, length, *extra):
    subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-y", "-ss", str(start), "-t", str(length), "-i", src,
                    *extra, "-ar", "16000", "-c:a", "pcm_s16le", dest], check=True)
    return dest


def lossy(src, dest, tmp):
    """src through 24 kbps Opus and back (a copy as a messenger would send it)."""
    opus = os.path.join(tmp, "copy.opus")
    subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-y", "-i", src, "-c:a", "libopus", "-b:a", "24k", opus],
                   check=True)
    subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-y", "-i", opus, "-ar", "16000", "-ac", "1",
                    "-c:a", "pcm_s16le", dest], check=True)
    os.unlink(opus)
    return dest


def py_find(folder, wav, exclude=()):
    prints = P.Prints(folder)
    try:
        return [list(m) for m in P.find(prints, P.compute(wav), exclude)]
    finally:
        prints.close()


def py_hits(folder, wav):
    prints = P.Prints(folder)
    try:
        h, t = P.unpack(P.compute(wav))
        d, a, b = prints.hits(h, t)
        return sorted([int(x), int(y), int(z)] for x, y, z in zip(d, a, b))
    finally:
        prints.close()


def py_call(folder, fn):
    prints = P.Prints(folder)
    try:
        return fn(prints)
    finally:
        prints.close()


def tables(folder):
    """index.db as both apps leave it, without what differs by nature (times, run names)."""
    con = sqlite3.connect(os.path.join(folder, "index.db"))
    try:
        docs = con.execute("SELECT doc, media_id, content_key, seconds, entries FROM docs ORDER BY doc").fetchall()
        runs = con.execute("SELECT level, entries, bytes FROM runs ORDER BY name").fetchall()
        meta = con.execute("SELECT key, value FROM meta ORDER BY key").fetchall()
        sql = con.execute("SELECT type, name, sql FROM sqlite_master ORDER BY name").fetchall()
        return {"docs": [list(r) for r in docs], "runs": [list(r) for r in runs], "meta": [list(r) for r in meta],
                "schema": [list(r) for r in sql]}
    finally:
        con.close()


def same_bytes(a, b):
    """The runs of two indexes, file by file, byte for byte."""
    ca, cb = sqlite3.connect(os.path.join(a, "index.db")), sqlite3.connect(os.path.join(b, "index.db"))
    na = [r[0] for r in ca.execute("SELECT name FROM runs ORDER BY name")]
    nb = [r[0] for r in cb.execute("SELECT name FROM runs ORDER BY name")]
    ca.close()
    cb.close()
    if len(na) != len(nb):
        return f"{len(na)} runs, {len(nb)} runs"
    for x, y in zip(na, nb):
        for f in P.FILES:
            with open(os.path.join(a, "runs", x, f), "rb") as fa, open(os.path.join(b, "runs", y, f), "rb") as fb:
                if fa.read() != fb.read():
                    return f"{x}/{f} differs from {y}/{f}"
    la, lb = os.path.join(a, "log.bin"), os.path.join(b, "log.bin")
    if os.path.exists(la) != os.path.exists(lb):
        return "one has a log"
    if os.path.exists(la) and open(la, "rb").read() != open(lb, "rb").read():
        return "the logs differ"
    return "byte for byte"


def log10_check(exe):
    lo, hi = int(np.float32(1e-12).view(np.uint32)), int(np.float32(1.0000001).view(np.uint32))
    bad = total = 0
    for a in range(lo, hi + 1, 1 << 24):
        x = np.arange(a, min(a + (1 << 24), hi + 1), dtype=np.uint32).view(np.float32)
        out = subprocess.run([exe, "log10"], input=x.tobytes(), capture_output=True, check=True).stdout
        bad += int((np.frombuffer(out, np.float32).view(np.uint32) != np.log10(x).view(np.uint32)).sum())
        total += len(x)
    check(f"np.log10 of every float32 in [1e-12, 1] ({total:,})", 0, bad)


def build(exe, folder, steps, side):
    """The same saves and flushes, by one app: ("save", media_id, key, wav) | ("flush",) | ("forget", ids)."""
    for step in steps:
        if side == "python":
            prints = P.Prints(folder)
            try:
                if step[0] == "save":
                    prints.save(step[1], step[2], P.compute(step[3]))
                elif step[0] == "flush":
                    prints.flush()
                else:
                    prints.forget(step[1])
            finally:
                prints.close()
        elif step[0] == "save":
            rust(exe, "save", folder, step[1], step[2] if step[2] is not None else "-", step[3])
        elif step[0] == "flush":
            rust(exe, "flush", folder)
        else:
            rust(exe, "forget", folder, *step[1])


def compare_reads(exe, folder, queries, label):
    """What each app reads in one index."""
    for q in queries:
        check(f"{label}: find {os.path.basename(q)}", py_find(folder, q), rust(exe, "find", folder, q))
    check(f"{label}: find {os.path.basename(queries[0])} excluding 1", py_find(folder, queries[0], [1]),
          rust(exe, "find", folder, queries[0], 1))
    check(f"{label}: hits {os.path.basename(queries[-1])}", py_hits(folder, queries[-1]),
          rust(exe, "hits", folder, queries[-1]))
    check(f"{label}: ids", sorted(py_call(folder, lambda p: p.ids())), rust(exe, "ids", folder))
    check(f"{label}: stats", py_call(folder, lambda p: p.stats()), rust(exe, "stats", folder))
    check(f"{label}: due", py_call(folder, lambda p: p.due()), rust(exe, "due", folder))


def existing(exe, src, wav, tmp):
    folder = os.path.join(tmp, "existing.prints")
    shutil.copytree(src, folder)
    docs = py_call(folder, lambda p: [p.get(i)["doc"] for i in sorted(p.ids())])
    made = rust(exe, "compute", wav)
    log = os.path.join(folder, "log.bin")
    if os.path.exists(log):
        with open(log, "rb") as f:
            e = np.frombuffer(f.read(), dtype=[("h", "<u4"), ("d", "<u4"), ("t", "<u4")])
        kept = [[e["h"][e["d"] == d].tolist(), e["t"][e["d"] == d].tolist()] for d in docs]
        check(f"existing {src}: the port's print of {os.path.basename(wav)} is one the original kept in its log",
              True, [made["h"], made["t"]] in kept)
    check(f"existing {src}: find {os.path.basename(wav)}", py_find(folder, wav), rust(exe, "find", folder, wav))
    check(f"existing {src}: hits {os.path.basename(wav)}", py_hits(folder, wav), rust(exe, "hits", folder, wav))
    check(f"existing {src}: stats", py_call(folder, lambda p: p.stats()), rust(exe, "stats", folder))


def main():
    args = sys.argv[1:]
    exe = args.pop(0)
    audio, extra = "/home/claude/bench/rec.m4a", None
    while args:
        a = args.pop(0)
        if a == "--audio":
            audio = args.pop(0)
        elif a == "--existing":
            extra = (args.pop(0), args.pop(0))
    tmp = tempfile.mkdtemp(prefix="prints-parity-")
    try:
        a = cut(audio, os.path.join(tmp, "a.wav"), 0, 240, "-ac", "1")        # 4 minutes
        b = cut(audio, os.path.join(tmp, "b.wav"), 180, 240, "-ac", "1")      # its last minute, then 3 more
        c = cut(audio, os.path.join(tmp, "c.wav"), 400, 120, "-ac", "2")      # stereo
        d = cut(audio, os.path.join(tmp, "d.wav"), 600, 120, "-ac", "1")
        e = cut(audio, os.path.join(tmp, "e.wav"), 800, 90, "-ac", "1")
        clip = cut(audio, os.path.join(tmp, "clip.wav"), 60, 50, "-ac", "1")  # inside a
        joined = os.path.join(tmp, "joined.wav")                             # parts of b and d, joined
        subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-y", "-ss", "250", "-t", "40", "-i", audio,
                        "-ss", "640", "-t", "40", "-i", audio, "-filter_complex", "[0:a][1:a]concat=n=2:v=0:a=1",
                        "-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le", joined], check=True)
        copy = lossy(clip, os.path.join(tmp, "copy.wav"), tmp)
        long_wav = cut(audio, os.path.join(tmp, "long.wav"), 0, 1000, "-ac", "1")  # three blocks
        # 1. prints
        for w in (a, b, c, clip, joined, copy, long_wav):
            m = P.compute(w)
            h, t = P.unpack(m)
            check(f"print of {os.path.basename(w)} ({len(h)} hashes)",
                  {"h": h.tolist(), "t": t.tolist(), "seconds": m["seconds"]}, rust(exe, "compute", w))
        os.unlink(long_wav)
        # 2. log10
        log10_check(exe)
        # 3. the index, both ways: four flushed runs merge into one, a fifth stays, then the log
        steps = [("save", 1, "ka", a), ("flush",), ("save", 2, "kb", b), ("flush",), ("save", 3, None, c),
                 ("flush",), ("save", 4, "kd", d), ("flush",), ("save", 5, "ke", e), ("flush",),
                 ("save", 6, "kc", clip), ("forget", [5]), ("save", 2, "kb2", b)]
        queries = [clip, joined, copy, b]
        py_dir, rs_dir = os.path.join(tmp, "py.prints"), os.path.join(tmp, "rs.prints")
        build(exe, py_dir, steps, "python")
        build(exe, rs_dir, steps, "rust")
        check("index.db: docs, runs (level, entries, bytes), meta and schema", tables(py_dir), tables(rs_dir))
        check("the runs' files and the log", "byte for byte", same_bytes(py_dir, rs_dir))
        compare_reads(exe, py_dir, queries, "the original's index")
        compare_reads(exe, rs_dir, queries, "the port's index")
        with P._Lock(P.Path(rs_dir), "merge"):
            check("compact while the original merges", False, rust(exe, "compact", rs_dir, "nowait"))
        check("compact after it", True, rust(exe, "compact", rs_dir, "nowait"))
        # 4. an index the original made
        if extra:
            existing(exe, extra[0], extra[1], tmp)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print(f"\n{len(FAILS)} differ" if FAILS else "\nall the same")
    sys.exit(1 if FAILS else 0)


if __name__ == "__main__":
    main()
