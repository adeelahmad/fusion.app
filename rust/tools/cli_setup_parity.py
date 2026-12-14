"""Unit 12's doctor, setup, install, listen and voices: the Rust binary against `python -m pytts`, the same command
lines in the same home (help and errors, every action, the files they write and the catalogue afterwards).

What differs on purpose (the Rust app carries what the original installed with pip) is run on both sides and shown,
but not counted: doctor's torch, onnxruntime, whisper.cpp and feature lines, and the setup targets whose work is
built in (or isn't in this build). Nothing is installed: PYTTS_NO_INSTALL is set, install always gets --dir, setup
whisper runs with stand-in git and cmake, and the setup targets that would download gigabytes run on the Rust side
only. The sandbox has no sound card: playing goes through a stand-in player (and the real ffplay once, which fails
for want of a device, as it does for the original).

    cd rust/app && CARGO_TARGET_DIR=target cargo build --release
    TMPDIR=<a scratch folder> python3.11 -I rust/tools/cli_setup_parity.py
"""

import json
import os
import re
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time
import wave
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
WORK = Path(tempfile.mkdtemp(prefix="cli-setup-parity-"))
HOME = WORK / "home"
CACHE = WORK / "cache"
FAKE = WORK / "fakebin"
CATALOGUES = Path(os.environ.get("PYTTS_PARITY_CATALOGUES", "/home/claude/scratch/e2e/home"))
CAMPP = CATALOGUES / "cache" / "models" / "wespeaker_en_voxceleb_CAM++.onnx"
FIXTURE = ROOT / "rust" / "fixture" / "home" / "pytts.db"
FAILS, BY_DESIGN = [], []


def env_for(**extra):
    e = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_", "WFT_"))}
    e.update(PYTTS_HOME=str(HOME), PYTTS_CACHE=str(CACHE), COLUMNS="80", PYTHONPATH=str(ROOT),
             PYTTS_PYTHON=sys.executable, LANG="C.UTF-8", TZ="UTC", PYTTS_FRONT_DOOR="0", FUSION_BUILTIN_AI="0", PYTTS_NO_INSTALL="1")
    e.update(extra)
    return e


def command(which, argv):
    return [sys.executable, "-m", "pytts", *argv] if which == "python" else ["pytts", *argv]


def exe(which):
    """What runs `command(which, ...)`: the Rust binary, by the name `pytts`."""
    return None if which == "python" else str(RUST)


def run(which, argv, **extra):
    p = subprocess.run(command(which, argv), executable=exe(which), cwd=str(WORK), env=env_for(**extra), capture_output=True,
                       text=True,
                       timeout=300)
    return {"status": p.returncode, "stdout": norm(p.stdout), "stderr": norm(p.stderr)}


def norm(t):
    # the product's name: the original says pytts, Fusion says fusion (ADR-094); compared as one
    t = re.sub(r"\b(?:Fusion|fusion)\b(?![-_./])", "pytts", t)
    t = t.replace(str(ROOT / "bin" / "pytts"), "LAUNCHER").replace(str(RUST), "LAUNCHER")
    t = t.replace(str(WORK), "WORK")
    at = t.find("Traceback (most recent call last):")
    if at >= 0:  # (an uncaught error: what came before it, and its last line)
        t = t[:at] + "Traceback ... " + t.rstrip("\n").splitlines()[-1]
    return t


def show(a, b, keys=("status", "stdout", "stderr")):
    for k in keys:
        if a[k] != b[k]:
            print(f"  {k}:\n    python {json.dumps(a[k])[:1600]}\n    rust   {json.dumps(b[k])[:1600]}")


def compare(what, a, b, keys=("status", "stdout", "stderr")):
    if all(a[k] == b[k] for k in keys):
        print(f"same   {what}")
        if os.environ.get("PARITY_VERBOSE"):  # (what both said)
            print("       " + json.dumps({k: a[k] for k in keys}, ensure_ascii=False)[:1200])
        return True
    FAILS.append(what)
    print(f"DIFFER {what}")
    show(a, b, keys)
    return False


def case(argv, setup=None, after=None, **extra):
    """The command line on each side, from the same starting point; `after` gives what it left behind."""
    got = {}
    for which in ("python", "rust"):
        if setup:
            setup()
        got[which] = run(which, argv, **extra)
        if after:
            got[which]["after"] = after()
    ok = compare(" ".join(argv) or "(nothing)", got["python"], got["rust"])
    if after and os.environ.get("PARITY_VERBOSE"):
        print("       afterwards " + json.dumps(got["python"]["after"], ensure_ascii=False)[:600])
    if after and got["python"]["after"] != got["rust"]["after"]:
        FAILS.append(" ".join(argv) + " (afterwards)")
        print(f"DIFFER {' '.join(argv)} (afterwards):\n  python {got['python']['after']}\n  rust   {got['rust']['after']}")
    return ok, got


def by_design(argv, why, setup=None, sides=("python", "rust"), status_same=True, **extra):
    """Run on both sides (or the Rust one alone), show what differs and why; only the exit statuses must agree."""
    got = {}
    for which in sides:
        if setup:
            setup()
        got[which] = run(which, argv, **extra)
    label = " ".join(argv)
    if len(sides) == 2 and status_same and got["python"]["status"] != got["rust"]["status"]:
        FAILS.append(label + " (status)")
        print(f"DIFFER {label} (status)")
        show(got["python"], got["rust"], ("status",))
    BY_DESIGN.append(label)
    print(f"design {label}: {why}")
    for which in sides:
        g = got[which]
        print(f"  {which:6s} status {g['status']}  stdout {json.dumps(g['stdout'])[:400]}  "
              f"stderr {json.dumps(g['stderr'])[:400]}")
    return got


# ------------------------------------------------------------------------------------------------ the home

def fresh_home(db=None):
    def setup():
        if HOME.exists():
            shutil.rmtree(HOME)
        HOME.mkdir(parents=True)
        if db is not None:
            shutil.copy(db, HOME / "pytts.db")
    return setup


def catalogue_state():
    c = sqlite3.connect(HOME / "pytts.db")
    out = {"voices": c.execute("SELECT id, name, auto, hex(centroid) FROM voices ORDER BY id").fetchall(),
           "speakers": c.execute("SELECT id, voice_id, grouped FROM speakers ORDER BY id").fetchall()}
    c.close()
    return out


def fakes():
    """Stand-ins: git and cmake that build nothing (setup whisper), and players that play nothing."""
    FAKE.mkdir(parents=True, exist_ok=True)
    scripts = {
        "git": '#!/bin/sh\n# git clone --depth 1 REPO DEST\nmkdir -p "$5" && echo "project(whisper)" > "$5/CMakeLists.txt"\n',
        "cmake": '#!/bin/sh\necho "cmake $*" >> "' + str(WORK / "cmake.log") + '"\n'
                 'if [ "$1" = "--build" ]; then mkdir -p "$2/bin"; printf "#!/bin/sh\\n" > "$2/bin/whisper-cli"; '
                 'chmod +x "$2/bin/whisper-cli"; fi\n',
        "player": '#!/bin/sh\necho "$@" >> "' + str(WORK / "played.log") + '"\n',
        "slowplayer": '#!/bin/sh\necho $$ > "' + str(WORK / "player.pid") + '"\nexec sleep 30\n',
    }
    for name, text in scripts.items():
        p = FAKE / name
        p.write_text(text)
        p.chmod(0o755)


# ------------------------------------------------------------------------------------------------ the cases

def help_and_errors():
    for argv in (["doctor", "--help"], ["setup", "--help"], ["install", "--help"], ["listen", "--help"],
                 ["voices", "--help"], ["doctor", "--bogus"], ["setup", "nonsense"], ["setup", "--device", "tpu"],
                 ["install", "--bogus"], ["listen"], ["listen", "3", "-n", "x"], ["listen", "3", "--seconds", "x"],
                 ["voices", "--seconds", "x"], ["voices", "extra"]):
        case(argv, setup=fresh_home())
    # (the original's argparse refuses its own default: nargs='*' with choices checks the list ['base'] whole)
    case(["setup"], setup=fresh_home())


def doctor_cases():
    def compare_doctor(label, py, rs):
        """The same lines and keys; the values that don't depend on what's built in the same."""
        a, b = json.loads(py["stdout"]), json.loads(rs["stdout"])

        def shape(v):
            return {k: shape(x) for k, x in v.items()} if isinstance(v, dict) else type(v).__name__
        # (python, executable and environment are None in Fusion by design: one binary, no Python, unit SB)
        same_keys = ["pytts", "home", "root", "device", "ffmpeg", "model", "db", "config", "on_path"]
        problems = [k for k in same_keys if a.get(k) != b.get(k)]
        if a["translator"]["dir"] != b["translator"]["dir"]:
            problems.append("translator.dir")
        sa, sb = shape(a), shape(b)
        # (new in the Rust report: onnxruntime.library and whisper_cli.engine; torch is a text there)
        if isinstance(sb.get("onnxruntime"), dict):
            sb["onnxruntime"].pop("library", None)
        sb.get("whisper_cli", {}).pop("engine", None)
        sb.pop("outside", None)  # new in Fusion: the programs outside the binary (unit SB)
        sb.pop("models", None)  # new in Fusion: the models it uses and their licences (unit SB)
        for k in ("python", "executable", "environment"):
            sa[k] = sb[k] = "-"
        sa["torch"] = sb["torch"] = "-"
        if sa != sb:
            problems.append(f"keys: {sa} != {sb}")
        if list(a["features"]) != list(b["features"]):
            problems.append("feature names")
        if py["status"] != rs["status"]:
            problems.append(f"status {py['status']} != {rs['status']}")
        if problems:
            FAILS.append(label)
            print(f"DIFFER {label}: {problems}")
        else:
            print(f"same   {label} (keys, and the values that don't depend on what's built in)")
        BY_DESIGN.append(label + " (torch, onnxruntime, whisper.cpp, features, no Python)")

    def compare_lines(label, py, rs, differ_on=("device: ", "whisper.cpp: ", "  isolate", "  lavasr", "  vocals",
                                                "  pyannote", "  audiosep")):
        pl = py["stdout"].splitlines()
        # Fusion's first line says it runs no Python, and it adds what's outside the binary (unit SB)
        rl = [
            x
            for x in rs["stdout"].splitlines()
            if not x.startswith(("outside the binary: ", "model licences: "))
        ]
        if pl and rl and rl[0].endswith("one binary, no Python"):
            pl, rl = pl[1:], rl[1:]
        bad = [f"{x!r} != {y!r}" for x, y in zip(pl, rl) if x != y and not x.startswith(differ_on)]
        if len(pl) != len(rl) or bad or py["status"] != rs["status"]:
            FAILS.append(label)
            print(f"DIFFER {label}: {len(pl)} / {len(rl)} lines, status {py['status']} / {rs['status']}, {bad[:4]}")
        else:
            print(f"same   {label} (every line but those about what's built in)")
        for x, y in zip(pl, rl):
            if x != y:
                print(f"    python {x}\n    rust   {y}")

    seeded = fresh_home(CATALOGUES / "rv.db")
    for extra, tag in (({}, ""), ({"PYTTS_WHISPER_ENGINE": "program"}, " (PYTTS_WHISPER_ENGINE=program)")):
        seeded()
        py, rs = run("python", ["doctor", "--json"], **extra), run("rust", ["doctor", "--json"], **extra)
        compare_doctor("doctor --json" + tag, py, rs)
        py, rs = run("python", ["doctor"], **extra), run("rust", ["doctor"], **extra)
        compare_lines("doctor" + tag, py, rs, differ_on=("device: ", "  isolate", "  lavasr", "  vocals", "  pyannote",
                                                          "  audiosep") + (("whisper.cpp: ",) if not tag else ()))
    # a machine with everything: a model and whisper-cli (the program engine), a config, no catalogue, diarize off;
    # the voice model not downloaded yet
    def ready():
        fresh_home()()
        tiny = WORK / "ggml-tiny.bin"
        tiny.write_bytes(b"\0" * 1_600_000)
        cli = WORK / "whisper-cli"
        cli.write_text("#!/bin/sh\n")
        cli.chmod(0o755)
        (HOME / "config.yml").write_text(f"model: {tiny}\nwhisper_bin: {cli}\ndiarize: off\ndb: {HOME / 'none.db'}\n")
        hidden = CACHE / "models" / "wespeaker_en_voxceleb_CAM++.onnx"
        if hidden.exists() or hidden.is_symlink():
            hidden.unlink()
    ready()
    extra = {"PYTTS_WHISPER_ENGINE": "program"}
    py, rs = run("python", ["doctor", "--json"], **extra), run("rust", ["doctor", "--json"], **extra)
    compare_doctor("doctor --json (ready, voice model missing, diarize off)", py, rs)
    a, b = json.loads(py["stdout"]), json.loads(rs["stdout"])
    if a["features"]["voice"] != b["features"]["voice"]:
        FAILS.append("doctor: voice feature")
        print(f"DIFFER doctor: voice feature {a['features']['voice']!r} != {b['features']['voice']!r}")
    else:
        print(f"same   doctor: voice feature ({a['features']['voice']})")
    py, rs = run("python", ["doctor"], **extra), run("rust", ["doctor"], **extra)
    compare_lines("doctor (ready)", py, rs, differ_on=("device: ", "  isolate", "  lavasr", "  vocals", "  pyannote",
                                                       "  audiosep"))
    seed_cache()


def seed_cache():
    """The models a run fetches, here already (CAM++ linked from the catalogues' cache; GTCRN fetched once)."""
    models = CACHE / "models"
    models.mkdir(parents=True, exist_ok=True)
    camp = models / CAMPP.name
    if not camp.exists():
        if camp.is_symlink():
            camp.unlink()
        camp.symlink_to(CAMPP)


def setup_cases():
    seed_cache()
    home = fresh_home()
    # the GTCRN model fetched by the Rust side first (a real download, small), then there for both
    gt = CACHE / "models" / "gtcrn_simple.onnx"
    if gt.exists():
        gt.unlink()
    home()
    got = run("rust", ["setup", "--device", "cpu", "gtcrn"])
    fetched = gt.is_file() and gt.stat().st_size > 100_000
    print(("same  " if got["status"] == 0 and fetched else "DIFFER") +
          f" setup gtcrn (Rust) downloads the GTCRN model: {got['stderr'].strip()!r}, {gt.stat().st_size if fetched else 0} bytes")
    if not (got["status"] == 0 and fetched):
        FAILS.append("setup gtcrn download")
    case(["setup", "--device", "cpu", "gtcrn"], setup=home)
    case(["setup", "--device", "cpu", "models"], setup=home)
    case(["setup", "--device", "cpu", "models", "gtcrn", "models"], setup=home)
    case(["setup", "--device", "cpu", "base"], setup=home)
    by_design(["setup", "--device", "cpu", "pyannote"],
              "pyannote isn't in the Rust build (CAM++ clustering gives the turns); the original pip-installs it",
              setup=home)
    by_design(["setup", "--device", "cpu", "soc", "lavasr", "vocals"],
              "built in (macmon; cathar's bandwidth extension and voice isolation): nothing to install", setup=home,
              status_same=False)
    by_design(["setup", "--device", "cpu", "isolate", "audiosep", "sonic"],
              "isolate is cathar's (no 256 MB model), AudioSep isn't in the Rust build (no 1.5 GB download), the "
              "word index is built in (no Sonic to install); the original's downloads aren't run here",
              setup=home, sides=("rust",))

    # whisper.cpp with stand-in git and cmake: the commands, the messages, the binary
    path = f"{FAKE}:{os.environ.get('PATH', '')}"
    log = WORK / "cmake.log"

    def no_checkout():
        home()
        if log.exists():
            log.unlink()

    def commands_run():
        return log.read_text() if log.exists() else ""
    case(["setup", "--device", "cpu", "whisper"], setup=no_checkout, after=commands_run, PATH=path)

    def built():
        no_checkout()
        b = HOME / "whisper.cpp" / "build" / "bin"
        b.mkdir(parents=True)
        (b / "whisper-cli").write_text("#!/bin/sh\n")
        (HOME / "whisper.cpp" / "CMakeLists.txt").write_text("project(whisper)\n")
    case(["setup", "--device", "cpu", "whisper"], setup=built, after=commands_run, PATH=path)
    case(["setup", "--device", "cpu", "--rebuild", "whisper"], setup=built, after=commands_run, PATH=path)
    case(["setup", "--device", "cuda", "whisper"], setup=no_checkout, after=commands_run, PATH=path)
    by_design(["setup", "--device", "cpu", "all"],
              "the Rust side only (the original's would download AudioSep and the isolator); pyannote and audiosep "
              "aren't in the Rust build", setup=no_checkout, sides=("rust",), PATH=path)


def install_cases():
    target = WORK / "bin1"

    def links():
        out = {}
        for d in sorted(WORK.glob("bin*")):
            for f in sorted(d.rglob("*")):
                if f.is_symlink() or f.is_file():
                    out[str(f.relative_to(WORK))] = ("link", norm(os.readlink(f))) if f.is_symlink() else ("file", "")
        return out

    def clean():
        for d in WORK.glob("bin*"):
            shutil.rmtree(d)

    case(["install", "--dir", str(target)], setup=clean, after=links)

    def linked_here():
        clean()
        target.mkdir()

    def link_to(which):
        def setup():
            linked_here()
            (target / "pytts").symlink_to(ROOT / "bin" / "pytts" if which == "python" else RUST)
        return setup
    # already this pytts (a link to its own launcher): linked again
    again = {}
    for which in ("python", "rust"):
        link_to(which)()
        again[which] = run(which, ["install", "--dir", str(target)])
        again[which]["after"] = links()
    compare("install --dir bin1 (already linked there)", again["python"], again["rust"],
            ("status", "stdout", "stderr", "after"))

    def other_file():
        linked_here()
        (target / "pytts").write_text("someone else's\n")
    case(["install", "--dir", str(target)], setup=other_file, after=links)
    case(["install", "--dir", str(target), "--force"], setup=other_file, after=links)
    # on PATH, with another pytts first
    first, mine = WORK / "bin0", WORK / "bin2"

    def another_first():
        clean()
        first.mkdir()
        (first / "pytts").write_text("#!/bin/sh\n")
        (first / "pytts").chmod(0o755)
    path = f"{first}:{mine}:{os.environ.get('PATH', '')}"
    case(["install", "--dir", str(mine)], setup=another_first, after=links, PATH=path)
    case(["install", "--dir", str(mine)], setup=clean, after=links, PATH=f"{mine}:{os.environ.get('PATH', '')}")
    # ~ in --dir, and the shell's rc file named
    fake_home = WORK / "bin-home"

    def at_home():
        clean()
        fake_home.mkdir()
    case(["install", "--dir", "~/bin"], setup=at_home, after=links, HOME=str(fake_home), SHELL="/bin/zsh")


def wav_facts(p):
    with wave.open(str(p)) as w:
        return w.getnchannels(), w.getsampwidth(), w.getframerate(), w.getnframes()


def listen_cases():
    seeded = fresh_home(CATALOGUES / "rv.db")
    for argv, name in ((["listen", "3"], "a"), (["listen", "Unknown 2", "-n", "2", "--json"], "b"),
                       (["listen", "Unknown 2", "--seconds", "5", "-n", "7"], "c"),
                       (["listen", "/home/claude/bench/rec.m4a:S3", "--seconds", "20"], "d"),
                       (["listen", "1", "--each"], "e"), (["listen", "Unknown 6", "-n", "3", "--seconds", "30"], "f")):
        files = {}
        for which in ("python", "rust"):
            seeded()
            out = WORK / f"{name}-{which}.wav"
            files[which] = out
            got = run(which, [*argv, "--save", str(out)])
            files[which + "_run"] = got
        a, b = files["python_run"], files["rust_run"]
        b["stdout"] = b["stdout"].replace(f"{name}-rust.wav", f"{name}-python.wav")
        label = " ".join(argv) + " --save"
        if compare(label, a, b):
            pa, pb = files["python"].read_bytes(), files["rust"].read_bytes()
            if pa == pb:
                print(f"same   {label}: the WAV, byte for byte ({len(pa)} bytes, {wav_facts(files['python'])})")
            else:
                FAILS.append(label + " (wav)")
                print(f"DIFFER {label}: the WAV ({len(pa)} / {len(pb)} bytes; {wav_facts(files['python'])} / "
                      f"{wav_facts(files['rust'])})")
        for k in ("python", "rust"):
            files[k].unlink(missing_ok=True)
    for argv in (["listen", "Unknown 2", "-n", "99"], ["listen", "Unknown 2", "-n", "0"], ["listen", "1", "-n", "2"],
                 ["listen", "nobody"], ["listen", "/nonexistent/x.wav:S1"], ["listen", "999"],
                 ["listen", "Unknown 2", "--seconds", "2.5", "-n", "1000"], ["listen", "3", "--db", str(WORK / "no.db")]):
        case(argv, setup=seeded)
    # playing: a stand-in player is given the sample; the next sample is named; --each plays them all
    played = WORK / "played.log"

    def player_log():
        out = played.read_text() if played.exists() else ""
        if played.exists():
            played.unlink()
        return re.sub(r"/pytts_l_[a-z0-9_]+/", "/TMP/", norm(out))
    for argv in (["listen", "3", "--seconds", "3"], ["listen", "Unknown 7", "--each", "--seconds", "40"],
                 ["listen", "Unknown 2", "-n", "31"], ["listen", "it's me"]):
        case(argv, setup=seeded, after=player_log, PYTTS_PLAYER=str(FAKE / "player"))
    # a player that isn't there, and PYTTS_PLAYER that can't be split
    case(["listen", "3", "--seconds", "2"], setup=seeded, PYTTS_PLAYER="/nonexistent/player")
    case(["listen", "3", "--seconds", "2"], setup=seeded, PYTTS_PLAYER="player 'unclosed")
    # the real player (ffplay) on a machine without a sound card: it gives up, the command ends cleanly
    case(["listen", "3", "--seconds", "2"], setup=seeded)
    # Ctrl-C while a sample plays: the player stopped, status 130
    ctrl_c = {}
    for which in ("python", "rust"):
        seeded()
        pid_file = WORK / "player.pid"
        pid_file.unlink(missing_ok=True)
        p = subprocess.Popen(command(which, ["listen", "3"]), executable=exe(which), cwd=str(WORK),
                             env=env_for(PYTTS_PLAYER=str(FAKE / "slowplayer")), stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE, text=True)
        until = time.time() + 60
        while not pid_file.exists() and time.time() < until:
            time.sleep(0.05)
        time.sleep(0.3)
        player = int(pid_file.read_text()) if pid_file.exists() else 0
        p.send_signal(signal.SIGINT)
        out, err = p.communicate(timeout=30)
        time.sleep(0.2)
        try:
            os.kill(player, 0)
            alive = True
        except (ProcessLookupError, PermissionError):
            alive = False
        ctrl_c[which] = {"status": p.returncode, "stdout": norm(out), "stderr": norm(err),
                         "player": "still playing" if alive else "stopped"}
        if alive:
            os.kill(player, signal.SIGKILL)
    compare("listen 3, Ctrl-C while it plays", ctrl_c["python"], ctrl_c["rust"],
            ("status", "stdout", "stderr", "player"))


def voices_cases():
    for db in (CATALOGUES / "rv.db", CATALOGUES / "pv.db", FIXTURE):
        tag = db.name if db != FIXTURE else "fixture"
        seeded = fresh_home(db)
        for argv in (["voices", "--list"], ["voices", "--json"], ["voices"], ["voices", "--seconds", "5", "--list"]):
            ok, _ = case(argv, setup=seeded, after=catalogue_state)
        case(["voices", "--regroup"], setup=seeded, after=catalogue_state)
        case(["voices", "--regroup", "--json"], setup=seeded, after=catalogue_state)
        print(f"       (catalogue: {tag})")

    # speakers not grouped yet: grouped as the original groups them (group_voices), then listed
    def ungrouped():
        fresh_home(FIXTURE)()
        c = sqlite3.connect(HOME / "pytts.db")
        c.executescript("UPDATE speakers SET grouped = 0, voice_id = NULL WHERE id IN (5, 12, 7);"
                        "DELETE FROM voices WHERE auto = 1;")
        c.commit()
        c.close()
    case(["voices", "--list"], setup=ungrouped, after=catalogue_state)
    case(["voices", "--json"], setup=ungrouped, after=catalogue_state)

    def ungrouped_no_grouping():
        ungrouped()
        (HOME / "config.yml").write_text("group_voices: false\n")
    case(["voices"], setup=ungrouped_no_grouping, after=catalogue_state)
    # no catalogue, and db: off
    case(["voices"], setup=fresh_home())

    def db_off():
        fresh_home()()
        (HOME / "config.yml").write_text("db: off\n")
    case(["voices", "--list"], setup=db_off)


def main():
    if not RUST.is_file():
        sys.exit(f"build the app first: {RUST} isn't there")
    fakes()
    try:
        help_and_errors()
        doctor_cases()
        setup_cases()
        install_cases()
        listen_cases()
        voices_cases()
    finally:
        shutil.rmtree(WORK, ignore_errors=True)
    print(f"\n{len(FAILS)} differ{'s' if len(FAILS) == 1 else ''}" + (f": {FAILS}" if FAILS else "") +
          f"; {len(BY_DESIGN)} differ by design (shown above)")
    return 1 if FAILS else 0


if __name__ == "__main__":
    sys.exit(main())
