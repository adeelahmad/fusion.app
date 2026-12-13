"""The filesystem facts of a few odd files (a hard link, a symlink, a fifo, a directory, setuid bits, extended
attributes as text, binary, a binary plist with every kind of value, one too big to keep), captured by the
Python (pytts/fsmeta.py) and the Rust (rust/reads/src/fsmeta.rs); the JSON must be the same (the capture time
aside).

    python3.11 -I rust/tools/fsmeta_parity.py
"""
import datetime
import json
import os
import plistlib
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
from pytts import fsmeta  # noqa: E402


def files(d):
    a = os.path.join(d, "a.wav")
    with open(a, "wb") as f:
        f.write(b"RIFF....WAVE")
    try:
        os.setxattr(a, "user.where", "https://example.com/rec é.wav".encode())
        os.setxattr(a, "user.bin", b"\x00\xff\x10")
        os.setxattr(a, "user.big", b"x" * 3000)
        os.setxattr(a, "user.nul", b"text\x00")
        os.setxattr(a, "com.apple.metadata:kMDItemWhereFroms".replace("com.apple", "user.com.apple"), b"x")
        doc = {"when": datetime.datetime(2024, 3, 2, 19, 30, 5), "data": b"\x01\x02", "real": 1.5, "big": 2 ** 40,
               "neg": -7, "flag": True, "list": ["a", 1, 2.25], "uid": plistlib.UID(7), "nested": {"k": "v"}}
        os.setxattr(a, "user.plist", plistlib.dumps(doc, fmt=plistlib.FMT_BINARY))
    except OSError as e:
        print("(no user xattrs here:", e, ")")
    h = os.path.join(d, "hard.wav")
    os.link(a, h)
    ln = os.path.join(d, "link.wav")
    os.symlink("a.wav", ln)
    sub = os.path.join(d, "dir")
    os.mkdir(sub)
    fifo = os.path.join(d, "pipe")
    os.mkfifo(fifo)
    su = os.path.join(d, "setuid")
    with open(su, "wb") as f:
        f.write(b"#!")
    os.chmod(su, 0o4755)
    st = os.path.join(d, "sticky")
    os.mkdir(st)
    os.chmod(st, 0o1777)
    return [a, h, ln, sub, fifo, su, st, os.path.join(d, "missing")]


def main():
    d = tempfile.mkdtemp(prefix="fsmeta-parity-")
    paths = files(d)
    py = []
    for p in paths:
        try:
            v = fsmeta.capture(p)
        except Exception as e:
            v = {"error": f"{type(e).__name__}: {e}"}
        py.append(v)
    env = dict(os.environ, FSMETA_FILES=",".join(paths))
    r = subprocess.run(["cargo", "test", "--release", "--lib", "fsmeta::tests::the_files_given", "--", "--ignored",
                        "--nocapture"], cwd=os.path.join(ROOT, "rust/reads"), env=env, capture_output=True, text=True)
    rs = [json.loads(line) for line in r.stdout.splitlines() if line.startswith("{")]
    if len(rs) != len(py):
        print(r.stdout[-2000:], r.stderr[-2000:])
        sys.exit(1)
    bad = 0
    for p, a, b in zip(paths, py, rs):
        a.pop("captured", None)
        b.pop("captured", None)
        for v in (a, b):  # (reading a link touches its atime under relatime: whichever reads it second sees that)
            if isinstance(v.get("link"), dict):
                v["link"].pop("atime_ns", None)
        if json.dumps(a, ensure_ascii=False) != json.dumps(b, ensure_ascii=False):
            bad += 1
            print("DIFFERS", p)
            print("  python:", json.dumps(a, ensure_ascii=False)[:1500])
            print("  rust:  ", json.dumps(b, ensure_ascii=False)[:1500])
        else:
            print("same    ", os.path.basename(p), "" if "error" not in a else a["error"])
    print(f"{len(paths) - bad}/{len(paths)} the same")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
