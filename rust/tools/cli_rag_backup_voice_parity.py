"""Unit 12's rag, backup, extract and voice: the Rust binary against `python -m pytts`, the same command lines in the
same home (reset before each side): stdout, stderr and the exit status (help and errors, every action), and what each
writes - extract's FLACs (their decoded samples), the collection index's rows, the voices after --assign, the backup
places, the files a restore puts back and the home afterwards. Each side also opens the other's backups.

It needs real data: catalogues with a transcribed recording and its voiceprints (E2E_HOME: rv.db with voices and
speakers, full3.db without, and cache/models/wespeaker_en_voxceleb_CAM++.onnx), the recording itself (PYTTS_REC), the
local embedding model in Hugging Face's layout (FASTEMBED_CACHE) and Python fastembed for the original
(FASTEMBED_PYLIB: `python3.11 -m pip install --no-deps --target DIR fastembed loguru mmh3 py_rust_stemmers`).
`rag ask` runs against tests/fake_llm.py, remote backup places against tests/bin/rclone. Both sides load the same
ONNX Runtime (python3.11's onnxruntime).

    cd rust/app && CARGO_TARGET_DIR=target cargo build --release
    TMPDIR=<a scratch folder> python3.11 -I rust/tools/cli_rag_backup_voice_parity.py [extract voice rag backup cross]
"""

import atexit
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def built(release):
    """The app as built: fusion (ADR-026), else pytts (a build from before the rename). It's run as `pytts`
    (argv[0]), so its help and errors name the program as the original's do."""
    for name in ("fusion", "pytts"):
        if (release / name).is_file():
            return release / name
    return release / "fusion"


RUST = Path(os.environ.get("PYTTS_RUST_BIN") or built(ROOT / "rust" / "app" / "target" / "release"))
SCRATCH = Path(tempfile.mkdtemp(prefix="cli-rbv-parity-"))
WORK = SCRATCH / "work"
HOME = WORK / "home"
E2E = Path(os.environ.get("E2E_HOME", "/home/claude/scratch/e2e/home"))
REC = os.environ.get("PYTTS_REC", "/home/claude/bench/rec.m4a")
FE_CACHE = os.environ.get("FASTEMBED_CACHE", "/home/claude/scratch/fe-cache")
PYLIB = os.environ.get("FASTEMBED_PYLIB", "")
JFK = os.environ.get("JFK_WAV", "/home/claude/scratch/wcli/src/samples/jfk.wav")
E2E_TEXTS = Path(os.environ.get("E2E_TEXTS", E2E.parent / "rv"))   # rv.db's transcript files (jfk.wav.transcription.*)
FAILS = []
TEMPLATES = {}
atexit.register(shutil.rmtree, SCRATCH, ignore_errors=True)


def ort_library():
    """python3.11's onnxruntime library: the one both sides run CAM++ with."""
    p = subprocess.run(["python3.11", "-c", "import glob, os, onnxruntime as o; print(sorted(glob.glob(os.path.join("
                        "os.path.dirname(o.__file__), 'capi', 'libonnxruntime.so*')))[0])"], capture_output=True, text=True)
    return p.stdout.strip()


ORT = ort_library()


def env_for():
    e = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_", "WFT_"))}
    e.update(PYTTS_HOME=str(HOME), COLUMNS="80", PYTHONPATH=":".join(x for x in (str(ROOT), PYLIB) if x), PYTTS_PYTHON="python3.11",
             LANG="C.UTF-8", TZ="UTC", PYTTS_FRONT_DOOR="0", FUSION_BUILTIN_AI="0", ORT_DYLIB_PATH=ORT, HF_HUB_OFFLINE="1",
             PYTTS_RCLONE=str(SCRATCH / "bin" / "rclone"),
             TMPDIR=os.environ.get("TMPDIR", str(SCRATCH)))
    return e


def run(which, argv, stdin=None, cwd=None):
    cmd = ["python3.11", "-m", "pytts", *argv] if which == "python" else ["pytts", *argv]
    p = subprocess.run(cmd, executable=None if which == "python" else str(RUST), cwd=str(cwd or WORK), env=env_for(),
                       capture_output=True, text=True, timeout=1800,
                       input=stdin if stdin is not None else "")
    return {"status": p.returncode, "stdout": norm(p.stdout), "stderr": norm(p.stderr)}


def norm(t):
    # the product's name: the original says pytts, Fusion says fusion (ADR-094); compared as one
    t = re.sub(r"\b(?:Fusion|fusion)\b(?![-_./])", "pytts", t)
    t = t.replace(str(WORK), "WORK")
    # (Python's own warning when getpass can't turn the echo off: its file and line)
    t = re.sub(r"^.*GetPassWarning: Can not control echo on the terminal\.\n  passwd = .*\n", "", t, flags=re.M)
    t = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d", "TIME", t)
    t = re.sub(r"\b1[789]\d{8}\.\d+\b", "NOW", t)
    t = re.sub(r"\d{8}T\d{6}Z", "T", t)
    t = re.sub(r"\d{8}-\d{6}", "T", t)
    if "Traceback (most recent call last):" in t:
        head, _, tail = t.partition("Traceback (most recent call last):")
        t = head + "Traceback ... " + tail.rstrip("\n").splitlines()[-1]
    return t


def compare(what, a, b, keys=("status", "stdout", "stderr")):
    same = all(a.get(k) == b.get(k) for k in keys)
    if same:
        print(f"same   {what}")
        return True
    FAILS.append(what)
    print(f"DIFFER {what}")
    for k in keys:
        if a.get(k) != b.get(k):
            print(f"  {k}:\n    python {json.dumps(a.get(k))[:3000]}\n    rust   {json.dumps(b.get(k))[:3000]}")
    return False


def reset(template):
    if HOME.exists():
        shutil.rmtree(HOME)
    shutil.copytree(TEMPLATES[template], HOME, symlinks=True)
    for d in ("out", "restored", "restored2", "places"):
        if (WORK / d).exists():
            shutil.rmtree(WORK / d)


def case(template, argv, files=None, stdin=None, cwd=None, after=None):
    """The command line on each side, from a fresh copy of the template home."""
    got = {}
    for which in ("python", "rust"):
        reset(template)
        got[which] = run(which, argv, stdin, cwd)
        if files:
            got[which]["files"] = files()
        if after:
            after(which)
    keys = ("status", "stdout", "stderr") + (("files",) if files else ())
    compare(" ".join(argv) or "(nothing)", got["python"], got["rust"], keys)
    return got


def sequence(name, template, steps, files=None, fix=None):
    """Several command lines one after another in the same home, on each side; each step compared."""
    got = {}
    for which in ("python", "rust"):
        reset(template)
        outs = []
        for st in steps:
            argv, stdin = (st, None) if isinstance(st, list) else st(outs)
            r = run(which, argv, stdin)
            r["argv"] = argv
            if files:
                r["files"] = files()
            outs.append(r)
        if fix:
            fix(outs)
        got[which] = outs
    keys = ("status", "stdout", "stderr") + (("files",) if files else ())
    for i, (a, b) in enumerate(zip(got["python"], got["rust"])):
        compare(f"{name} [{i + 1}] {' '.join(a['argv'])}", a, b, keys)
    return got


# --------------------------------------------------------------------------------------------- templates
def make_templates():
    if WORK.exists():
        shutil.rmtree(WORK)
    (WORK / "files").mkdir(parents=True)
    t = SCRATCH / "templates"
    (SCRATCH / "bin").mkdir(exist_ok=True)
    (SCRATCH / "bin" / "rclone").write_text(f'#!/bin/sh\nexec python3.11 {ROOT / "tests" / "bin" / "rclone"} "$@"\n')
    (SCRATCH / "bin" / "rclone").chmod(0o755)
    # a node key made once, so both sides are the same machine
    key = SCRATCH / "node.key"
    if not key.exists():
        k = SCRATCH / "keyhome"
        subprocess.run(["python3.11", "-c", "from pathlib import Path; from pytts.peer import Identity; "
                        f"Identity.load(Path({str(k)!r}))"], env=env_for(), check=True)
        shutil.copy(k / "node.key", key)
        shutil.rmtree(k)
    shutil.copy(JFK, WORK / "files" / "jfk.wav")
    for f in ("jfk.wav.transcription.txt", "jfk.wav.transcription.srt", "jfk.wav.transcription.dialog.txt"):
        shutil.copy(E2E_TEXTS / f, WORK / "files" / f)

    def home(name, db, sql=""):
        h = t / name
        h.mkdir(parents=True)
        if db:
            shutil.copy(E2E / db, h / "pytts.db")
            c = sqlite3.connect(h / "pytts.db")
            c.execute("PRAGMA journal_mode=DELETE")
            c.executescript(sql)
            c.commit()
            c.close()
        (h / "cache" / "models").mkdir(parents=True)
        os.symlink(E2E / "cache" / "models" / "wespeaker_en_voxceleb_CAM++.onnx",
                   h / "cache" / "models" / "wespeaker_en_voxceleb_CAM++.onnx")
        (h / "models").mkdir()
        os.symlink(FE_CACHE, h / "models" / "fastembed")
        shutil.copy(key, h / "node.key")
        os.chmod(h / "node.key", 0o600)
        TEMPLATES[name] = h

    jfk = str(WORK / "files" / "jfk.wav")
    outs = json.dumps([str(WORK / "files" / f) for f in ("jfk.wav.transcription.srt",
                                                          "jfk.wav.transcription.dialog.txt",
                                                          "jfk.wav.transcription.txt")])
    home("rv", "rv.db", f"UPDATE media SET path = '{jfk}' WHERE id = 1;"
                        f"UPDATE results SET outputs = '{outs}' WHERE media_id = 1;"
                        "UPDATE results SET outputs = NULL WHERE media_id = 2;")
    home("full", "full3.db")
    cut = WORK / "files" / "cut.wav"
    subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", "-t", "70", "-i", REC, "-ar", "16000", "-ac", "1",
                    str(cut)], check=True)
    home("bk", "rv.db", f"UPDATE media SET path = '{jfk}' WHERE id = 1; UPDATE media SET path = '{cut}' WHERE id = 2;"
                        f"UPDATE results SET outputs = '{outs}' WHERE media_id = 1;"
                        "UPDATE results SET outputs = NULL WHERE media_id = 2;")
    (TEMPLATES["bk"] / "config.yml").write_text("log_level: info\n")
    (TEMPLATES["bk"] / "prompts").mkdir()
    (TEMPLATES["bk"] / "prompts" / "mine.yml").write_text("title: Mine\nprompt: Say it short.\n")
    home("none", None)
    home("rag", "rv.db", f"UPDATE media SET path = '{jfk}' WHERE id = 1;"
                         "INSERT INTO collections(id, name, created, updated) VALUES (1, 'Talks', 1700000000, 1700000000),"
                         " (2, 'Empty one', 1700000000, 1700000000), (3, 'Just JFK', 1700000000, 1700000000);"
                         "INSERT INTO collection_items(collection_id, media_id, how, at) VALUES (1, 1, 'added', 1700000000),"
                         " (1, 2, 'added', 1700000000), (3, 1, 'added', 1700000000);")


# --------------------------------------------------------------------------------------------- extract
def flacs(root):
    """What the FLACs under root hold: (name, rate, channels, frames, subtype, the samples' digest)."""
    import hashlib
    import soundfile as sf
    out = []
    if not root.exists():
        return out
    for f in sorted(root.rglob("*")):
        if f.is_file():
            info = sf.info(str(f))
            x, sr = sf.read(str(f), dtype="int16")
            out.append((str(f.relative_to(WORK)), sr, info.channels, info.frames, info.subtype,
                        hashlib.sha1(x.tobytes()).hexdigest()))
    return out


def extract_cases():
    jfk = str(WORK / "files" / "jfk.wav")
    out = WORK / "out"
    files = lambda: flacs(out)  # noqa: E731
    case("rv", ["extract", "--help"])
    case("rv", ["extract"])
    case("rv", ["extract", "/no/such.wav"])
    case("none", ["extract", jfk])
    case("full", ["extract", REC])
    case("rv", ["extract", jfk, "--out", str(out)], files)
    case("rv", ["extract", jfk, "--out", str(out), "--json", "--pad", "0.5"], files)
    case("rv", ["extract", REC, "--speaker", "S2", "--speaker", "Unknown 6", "--out", str(out)], files)
    case("rv", ["extract", REC, "--speaker", "nobody", "--speaker", "S9"])
    case("rv", ["extract", REC, "--speaker", "S4", "--pad", "-200", "--out", str(out)], files)
    # (relative: the folder next to the file, as given)
    side = WORK / "files" / "jfk.wav.speakers"
    case("rv", ["extract", "files/jfk.wav", "--pad", "0"], lambda: flacs(side), after=lambda w: shutil.rmtree(side))
    case("rv", ["extract", REC, "--json", "--out", str(out)], files)


# --------------------------------------------------------------------------------------------- voice
def voice_cases():
    jfk = str(WORK / "files" / "jfk.wav")

    def state():
        c = sqlite3.connect(HOME / "pytts.db")
        out = {"voices": c.execute("SELECT id, name, hex(centroid) FROM voices ORDER BY id").fetchall(),
               "speakers": c.execute("SELECT id, voice_id FROM speakers ORDER BY id").fetchall()}
        c.close()
        return out

    for argv in (["voice", "--help"], ["voice"], ["voice", "--like", "2", "--name", "x"], ["voice", "--like", "2"],
                 ["voice", "--like", f"{REC}:S3", "--json"], ["voice", "--like", "99"], ["voice", "--like", ""],
                 ["voice", "--name", "Unknown 5"], ["voice", "--name", "nobody"],
                 ["voice", "--name", "Unknown 2", "--top", "2", "--min", "0.1"],
                 ["voice", "--like", "1", "--min", "0.05", "--json"], ["voice", "--name", "Unknown 4", "--top", "0"],
                 ["voice", "--like", "2", "--min", "x"], ["voice", "--like", "2", "--device", "tpu"]):
        case("rv", argv)
    case("rv", ["voice", "--like", "3", "--min", "0.1", "--assign", "Ali"], state)
    case("rv", ["voice", "--name", "Unknown 3", "--assign", "Ali", "--json"], state)
    case("full", ["voice", "--like", "1"])
    case("none", ["voice", "--like", "1"])
    for argv in (["voice", REC, "--from", "0:30", "--to", "1:30"],
                 ["voice", REC, "--from", "300", "--to", "6:30", "--all-speakers", "--json"],
                 ["voice", REC, "--from", "0", "--to", "0:00:45.5", "--top", "3"],
                 ["voice", jfk], ["voice", jfk, "--min", "0.2", "--all-speakers"],
                 ["voice", REC, "--from", "1:00:00"], ["voice", "/no/such.wav"], ["voice", REC, "--from", "x"]):
        case("rv", argv)
    case("full", ["voice", jfk])


# --------------------------------------------------------------------------------------------- rag
def rag_cases():
    def index():
        c = sqlite3.connect(HOME / "pytts.db")
        try:
            rows = c.execute("SELECT media_id, model, digest, chunks FROM rag_index ORDER BY media_id, model").fetchall()
        except sqlite3.OperationalError as e:
            rows = str(e)
        c.close()
        return rows

    for argv in (["rag", "--help"], ["rag"], ["rag", "nope", "x"], ["rag", "status", "Talks"],
                 ["rag", "status", "Talks", "--json"], ["rag", "status", "nothere"], ["rag", "status", "#3"],
                 ["rag", "status", "2"], ["rag", "search", "Talks", "hello"], ["rag", "search", "Talks"],
                 ["rag", "search", "Empty one", "anything", "at", "all"], ["rag", "ask", "Talks", "who", "spoke?"],
                 ["rag", "ask", "Talks", "  "], ["rag", "build", "nothere"], ["rag", "search", "nothere", "x"],
                 ["rag", "build", "Empty one"], ["rag", "status", "Talks", "-n", "x"]):
        case("rag", argv, index)
    case("none", ["rag", "status", "Talks"])
    sys.path[:0] = [str(ROOT / "tests")]
    from fake_llm import FakeLLM
    llm = FakeLLM()
    cfg = WORK / "ai.yml"
    cfg.write_text(f"ai_provider: custom\nai_base_url: {llm.url}\nai_model: fake-1\nai_context_tokens: 32000\n"
                   "ai_max_tokens: 500\nai_retries: 0\nai_output_language: English\n")
    bad = WORK / "bad.yml"
    bad.write_text("embed_provider: other\n")
    c = ["--config", str(cfg)]
    sequence("rag", "rag", [
        ["rag", "build", "Talks"], ["rag", "status", "Talks", "--json"], ["rag", "build", "Talks"],
        ["rag", "search", "Talks", "what", "did", "they", "decide", "about", "the", "money"],
        ["rag", "search", "Talks", "party", "kab", "hai", "-n", "3", "--json"],
        ["rag", "search", "Talks", "ask not what your country can do for you", "--limit", "1"],
        ["rag", "build", "Talks", "--force"], ["rag", "build", "3"], ["rag", "status", "just jfk"],
        ["rag", "search", "Just JFK", "ask", "not", "--json"], ["rag", "search", "Empty one", "anything"],
        ["rag", "ask", "#1", "What", "did", "they", "say", "about", "Lahore?", *c],
        ["rag", "ask", "Just JFK", "What should you ask?", "--json", *c],
        ["rag", "build", "Talks", "--config", str(bad)], ["rag", "status", "Talks", "--config", str(bad)],
        ["rag", "search", "Empty one", "x", "--config", str(bad)],
    ], index)
    llm.close()


# --------------------------------------------------------------------------------------------- backup
def backup_cases():
    import hashlib
    places = WORK / "places"

    def state():
        out = {"places": {}, "restored": [], "home": [], "places.json": None}
        if places.exists():
            for p in sorted(places.rglob("*")):
                if not p.is_file():
                    continue
                rel = p.relative_to(places).parts
                # (pieces are named by the key, which each side made itself: how many)
                key = "/".join(rel[:3]) if len(rel) > 2 and rel[2] in ("chunks", "snapshots") else "/".join(rel)
                out["places"][key] = out["places"].get(key, 0) + 1
        for r in ("restored", "restored2"):
            for p in sorted((WORK / r).rglob("*")) if (WORK / r).exists() else []:
                if p.is_file():
                    out["restored"].append((str(p.relative_to(WORK)), hashlib.sha1(p.read_bytes()).hexdigest()))
        for p in sorted(HOME.rglob("*")):
            rel = p.relative_to(HOME)
            if p.is_file() and rel.parts[0] not in ("logs", "cache", "models", "lancedb"):
                out["home"].append(re.sub(r"\d{8}-\d{6}", "T", str(rel)))
        if (HOME / "backups.json").exists():
            ds = json.loads((HOME / "backups.json").read_text())["destinations"]
            out["places.json"] = [{**d, "id": f"ID{i}"} for i, d in enumerate(ds)]
        return out

    def fix(outs):
        """What each side made at random: the place ids, the key id, the recovery key, how long it took."""
        ids = []
        for o in outs:
            for m in re.finditer(r'"id": "([0-9a-f]{8})"|, ([0-9a-f]{8})\); pytts', o["stdout"]):
                i = m.group(1) or m.group(2)
                if i not in ids:
                    ids.append(i)
        for o in outs:
            for k in ("stdout", "stderr"):
                t = o[k]
                for n, i in enumerate(ids):
                    t = t.replace(i, f"ID{n}")
                t = re.sub(r"[A-Z2-7]{4}(-[A-Z2-7]{4}){7}", "RECOVERY", t)
                t = re.sub(r'"key_id": "[0-9a-f]{16}"', '"key_id": "K"', t)
                t = re.sub(r"\(\d+\.\d+ s\)", "(S s)", t)
                t = re.sub(r'"seconds": \d+\.\d+', '"seconds": S', t)
                o[k] = t

    def recovery(outs):
        for o in outs:
            m = re.search(r"\n    (\S+)\n", o["stdout"])
            if m and "recovery key" in o["stdout"]:
                return m.group(1)
        return ""

    def machine(outs):
        for o in outs:
            m = re.match(r"(\S+) \(", o["stdout"])
            if m and "backups, newest" in o["stdout"]:
                return m.group(1)
        return "?"

    def other_computer(argv, stdin_of):
        def step(outs):
            for f in ("backup-key.json", "backups.json", "backup.db"):
                (HOME / f).unlink(missing_ok=True)
            return [a(outs) if callable(a) else a for a in argv], stdin_of(outs)
        return step

    a, b, c, d = (str(places / x) for x in ("a", "b/", "c", "d"))
    m = machine
    sequence("backup", "bk", [
        ["backup", "--help"], ["backup"], ["backup", "now"], ["backup", "add"], ["backup", "add", a],
        ["backup", "list"], ["backup", "check"],
        lambda o: (["backup", "passphrase"], "short\nshort\n"),
        lambda o: (["backup", "passphrase"], "pass one!\npass two!\n"),
        lambda o: (["backup", "passphrase"], ""),
        lambda o: (["backup", "passphrase"], "correct horse\ncorrect horse\n"),
        ["backup", "add", a, "--name", "First", "--keep", "last=2,daily=0,weekly=0,monthly=0", "--manual"],
        ["backup", "add", b, "--weekly", "Sunday@04:00", "--contents", "catalogue, settings"],
        ["backup", "add", c, "--weekly", "xyz"], ["backup", "add", c, "--keep", "last=x"],
        ["backup", "add", c, "--every-hours", "6", "--contents", "bogus", "--json"],
        ["backup", "add", d, "--daily", "25:00"], ["backup", "add", d, "--daily", "7:5", "--name", "  "],
        ["backup", "status"], ["backup", "status", "--json"],
        ["backup", "now", "First"], ["backup", "now", "nothere"], ["backup", "now"],
        ["backup", "status"], ["backup", "list", "First"], ["backup", "check"], ["backup", "check", "First", "--full"],
        ["backup", "list", "--target", a],
        ["backup", "restore", "First", "--what", "transcripts,recordings", "--to", str(WORK / "restored")],
        ["backup", "restore", "First", "--what", " transcripts ", "--to", str(WORK / "restored")],
        ["backup", "restore", "First", "--what", "catalogue,settings"],
        ["backup", "status"],
        lambda o: (["backup", "passphrase"], "wrong one!\nnew passphrase\nnew passphrase\n"),
        lambda o: (["backup", "passphrase"], "correct horse\nnew passphrase\nnew passphrase\n"),
        lambda o: (["backup", "passphrase", "--recovery-key"], f"{recovery(o)}\nthird passphrase\nthird passphrase\n"),
        ["backup", "restore", "--target", a, "--backup", "20990101T000000Z"],
        ["backup", "now", "First"], ["backup", "now", "First"], ["backup", "list", "First"],
        other_computer(["backup", "list", "--target", a, "--machine", m], lambda o: "third passphrase\n"),
        other_computer(["backup", "list", "--target", a, "--machine", m, "--recovery-key"], lambda o: f"{recovery(o)}\n"),
        other_computer(["backup", "list", "--target", a, "--machine", m], lambda o: "wrong passphrase\n"),
        other_computer(["backup", "list", "--target", a, "--machine", m], lambda o: ""),
        other_computer(["backup", "restore", "--target", a, "--machine", m, "--what", "recordings", "--to",
                        str(WORK / "restored2")], lambda o: "third passphrase\n"),
        other_computer(["backup", "list", "--target", str(places / "nothing"), "--machine", "x"], lambda o: "pw\n"),
        other_computer(["backup", "status"], lambda o: None),
    ], state, fix)
    # a place on an rclone remote (the fake rclone over the local disk: vault:/path is /path)
    (TEMPLATES["bk"] / "rclone.conf").write_text(json.dumps({"vault": {"type": "local"}}))
    r = f"vault:{places / 'r'}"
    sequence("backup remote", "bk", [
        lambda o: (["backup", "passphrase"], "correct horse\ncorrect horse\n"),
        ["backup", "add", r, "--name", "Remote", "--keep", "last=1,daily=0,weekly=0,monthly=0"],
        ["backup", "now", "Remote"], ["backup", "now", "Remote"], ["backup", "status"], ["backup", "list", "Remote"],
        ["backup", "check", "--full"], ["backup", "check"], ["backup", "list", "--target", r],
        ["backup", "restore", "Remote", "--what", "transcripts,recordings", "--to", str(WORK / "restored")],
        other_computer(["backup", "list", "--target", r, "--machine", m], lambda o: "correct horse\n"),
        other_computer(["backup", "restore", "--target", r, "--machine", m, "--what", "recordings,transcripts",
                        "--to", str(WORK / "restored2")], lambda o: "correct horse\n"),
        ["backup", "list", "--target", "vault:/nowhere/at/all", "--machine", "x"],
        ["backup", "add", "nosuch:/x"],
    ], state, fix)
    (TEMPLATES["bk"] / "rclone.conf").unlink()


def cross_cases():
    """Each side opens the other's backups: Python makes one, Rust lists, checks and restores it; then Rust
    makes one and Python does the same (one home, the same key)."""
    import hashlib
    reset("bk")
    a = str(WORK / "places" / "x")
    digest = lambda p: hashlib.sha1(Path(p).read_bytes()).hexdigest()  # noqa: E731
    wanted = {str(WORK / "files" / f): digest(WORK / "files" / f) for f in ("jfk.wav", "cut.wav")}
    ok = True
    for maker, opener, to in (("python", "rust", "restored"), ("rust", "python", "restored2")):
        steps = [(maker, ["backup", "passphrase"], "correct horse\ncorrect horse\n")] if maker == "python" else []
        steps += [(maker, ["backup", "add", a, "--name", "X"], None)] if maker == "python" else []
        steps += [(maker, ["backup", "now", "X"], None), (opener, ["backup", "list", "X"], None),
                  (opener, ["backup", "check", "X", "--full"], None),
                  (opener, ["backup", "restore", "X", "--what", "recordings", "--to", str(WORK / to)], None)]
        for which, argv, stdin in steps:
            r = run(which, argv, stdin)
            print(f"  {which:6} {' '.join(argv)}: {r['status']} {r['stdout'].strip()[:150]!r}")
            ok &= r["status"] == 0
        for src, want in wanted.items():
            got = WORK / to / src.lstrip("/")
            same = got.exists() and digest(got) == want
            print(f"  {opener} restored {src}: {'the same bytes' if same else 'DIFFERENT'}")
            ok &= same
    print(("same   " if ok else "DIFFER ") + "cross: each side opens the other's backups")
    if not ok:
        FAILS.append("cross")


if __name__ == "__main__":
    which = sys.argv[1:] or ["extract", "voice", "rag", "backup", "cross"]
    if "rag" in which and subprocess.run(["python3.11", "-c", "import fastembed"], env=env_for(),
                                         capture_output=True).returncode != 0:
        sys.exit("rag needs Python fastembed for the original: set FASTEMBED_PYLIB (see the top of this file)")
    make_templates()
    for w in which:
        globals()[f"{w}_cases"]()
    print(f"\n{len(FAILS)} differ" if FAILS else "\nall the same")
    for f in FAILS:
        print("  ", f)
    sys.exit(1 if FAILS else 0)
