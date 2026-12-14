"""Unit 12's proof for the services: `pytts serve`, `pytts api` and `pytts ui` from the Rust binary against
`python -m pytts`, in the same home: help and usage errors; serve starting both services (the web app answers, the
API answers with the token) and stopping them on SIGINT; serve when this version already runs there; serve when a
port is taken by something else; serve --api-only. The services' own lines differ (the Rust API is the front door);
what's compared is what the supervisor says and does.

    cd rust/app && CARGO_TARGET_DIR=target cargo build --release
    python3.11 -I rust/tools/serve_parity.py
"""

import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def built(release):
    """The app as built: fusion (ADR-026), else pytts (a build from before the rename). It's run as `pytts`
    (argv[0]: `exe`), so its help and errors name the program as the original's do."""
    for name in ("fusion", "pytts"):
        if (release / name).is_file():
            return release / name
    return release / "fusion"


RUST = built(ROOT / "rust" / "app" / "target" / "release")
WORK = Path(tempfile.mkdtemp(prefix="serve-parity-"))
HOME = WORK / "home"
WEB, API = 18971, 18972
FAILS = []


def env_for():
    e = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_", "WFT_"))}
    e.update(PYTTS_HOME=str(HOME), PYTTS_RCLONE=str(ROOT / "tests" / "bin" / "rclone"), COLUMNS="80",
             PYTHONPATH=str(ROOT), PYTTS_PYTHON=sys.executable, LANG="C.UTF-8", TZ="UTC", PYTTS_FRONT_DOOR="0", FUSION_BUILTIN_AI="0")
    return e


def cmd(which, argv):
    return [sys.executable, "-m", "pytts", *argv] if which == "python" else ["pytts", *argv]


def exe(which):
    """What runs `cmd(which, ...)`: the Rust binary, by the name `pytts`."""
    return None if which == "python" else str(RUST)


def norm(t):
    # the product's name: the original says pytts, Fusion says fusion (ADR-094); compared as one
    t = re.sub(r"\b(?:Fusion|fusion)\b(?![-_./])", "pytts", t)
    t = t.replace(str(WORK), "WORK")
    t = re.sub(r"pid \d+", "pid N", t)
    t = re.sub(r"kill \d+", "kill N", t)
    return t


def compare(what, a, b):
    if a == b:
        print(f"same   {what}" + (f"  {json.dumps(a)[:600]}" if os.environ.get("SHOW") else ""))
        return
    FAILS.append(what)
    print(f"DIFFER {what}\n  python {json.dumps(a)[:1500]}\n  rust   {json.dumps(b)[:1500]}")


def fresh_home():
    if HOME.exists():
        shutil.rmtree(HOME)
    HOME.mkdir(parents=True)
    (HOME / "web.token").write_text("tok\n")
    (HOME / "config.yml").write_text("watch_on_start: false\ngraph_auto: false\nsearch_engine: sqlite\n")


def quick(argv):
    got = {}
    for which in ("python", "rust"):
        fresh_home()
        p = subprocess.run(cmd(which, argv), executable=exe(which), cwd=str(WORK), env=env_for(), capture_output=True,
                           text=True, timeout=60)
        got[which] = {"status": p.returncode, "stdout": norm(p.stdout), "stderr": norm(p.stderr)}
    compare(" ".join(argv), got["python"], got["rust"])


def answers(url, token=None, timeout=1.0):
    req = urllib.request.Request(url, headers={"Authorization": f"Bearer {token}", "X-Pytts": "1"} if token else {})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, b""
    except Exception:
        return None, b""


def wait_for(url, token=None, seconds=60):
    end = time.time() + seconds
    while time.time() < end:
        status, body = answers(url, token)
        if status == 200:
            return body
        time.sleep(0.25)
    return None


def free(port):
    with socket.socket() as s:
        return s.connect_ex(("127.0.0.1", port)) != 0


def wait_free(*ports, seconds=40):
    end = time.time() + seconds
    while time.time() < end:
        if all(free(p) for p in ports):
            return True
        time.sleep(0.25)
    return False


def supervisor_lines(text):
    """What serve itself says (the services' own lines left out)."""
    keep = ("pytts: two services", "pytts: api ", "pytts: ui ", "pytts api stopped", "pytts ui stopped",
            "pytts: pytts api", "pytts: pytts ui", "is already running", "is still running", "is taken by")
    return [ln for ln in text.splitlines() if ln.startswith(f"pytts {VERSION}: http") or any(k in ln for k in keep)]


def running(which, argv, probe):
    """Start it, wait until what `probe` checks answers, then SIGINT: what the supervisor said and did."""
    fresh_home()
    out, err = WORK / f"{which}.out", WORK / f"{which}.err"
    with open(out, "w") as o, open(err, "w") as e:
        p = subprocess.Popen(cmd(which, argv), executable=exe(which), cwd=str(WORK), env=env_for(), stdout=o, stderr=e,
                             start_new_session=True)
    seen = probe()
    time.sleep(0.5)
    p.send_signal(signal.SIGINT)
    try:
        status = p.wait(60)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)
        status = "hung"
    gone = wait_free(WEB, API)
    if not gone:  # (nothing of this run may stay behind)
        os.killpg(p.pid, signal.SIGKILL)
        wait_free(WEB, API)
    return {"status": status, "answered": seen, "ports freed": gone,
            "stdout": supervisor_lines(norm(out.read_text())), "stderr": supervisor_lines(norm(err.read_text()))}


def both_services():
    ui = wait_for(f"http://127.0.0.1:{WEB}/") is not None
    api = wait_for(f"http://127.0.0.1:{API}/api/info", "tok")
    version = json.loads(api).get("version") if api else None
    via_ui = wait_for(f"http://127.0.0.1:{WEB}/api/info", "tok") is not None
    return {"ui": ui, "api version": version, "api through the ui": via_ui}


def api_only():
    api = wait_for(f"http://127.0.0.1:{API}/api/info", "tok")
    return {"api version": json.loads(api).get("version") if api else None, "web port free": free(WEB)}


def main():
    global VERSION
    if not RUST.exists():
        raise SystemExit(f"build it first: {RUST}")
    sys.path[:0] = [str(ROOT)]
    from pytts import __version__ as VERSION  # noqa: N811
    if not wait_free(WEB, API, seconds=1):
        raise SystemExit(f"ports {WEB} and {API} must be free")
    for argv in (["serve", "--help"], ["serve", "--bogus"], ["serve", "--api-only", "--ui-only"], ["serve", "--port", "x"],
                 ["serve", "--api-port", "1.5"], ["api", "--help"], ["api", "--port", "x"], ["api", "--bogus"],
                 ["ui", "--help"], ["ui", "--port", "x"], ["ui", "--bogus", "1"], ["api", "--json", "--watch", "--port"]):
        quick(argv)
    argv = ["serve", "--port", str(WEB), "--api-port", str(API)]
    compare("serve: both services, then SIGINT", running("python", argv, both_services), running("rust", argv, both_services))
    compare("serve --api-only, then SIGINT", running("python", argv + ["--api-only"], api_only),
            running("rust", argv + ["--api-only"], api_only))
    # this version already running there (the original's serve): a second serve just says so
    fresh_home()
    first = subprocess.Popen(cmd("python", argv), cwd=str(WORK), env=env_for(), stdout=subprocess.DEVNULL,
                             stderr=subprocess.DEVNULL, start_new_session=True)
    try:
        both_services()
        got = {}
        for which in ("python", "rust"):
            p = subprocess.run(cmd(which, argv), executable=exe(which), cwd=str(WORK), env=env_for(), capture_output=True,
                               text=True, timeout=60)
            got[which] = {"status": p.returncode, "stdout": norm(p.stdout), "stderr": norm(p.stderr)}
        compare("serve while this version runs there", got["python"], got["rust"])
    finally:
        first.send_signal(signal.SIGINT)
        try:
            first.wait(60)
        except subprocess.TimeoutExpired:
            os.killpg(first.pid, signal.SIGKILL)
        wait_free(WEB, API)
    # the web app's port held by something else
    with socket.socket() as s:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        s.bind(("127.0.0.1", WEB))
        s.listen()
        quick(argv)
    wait_free(WEB, API)
    print()
    if FAILS:
        print(f"{len(FAILS)} differ: {', '.join(FAILS)}\n(kept: {WORK})")
        sys.exit(1)
    shutil.rmtree(WORK, ignore_errors=True)
    print("all the same")


main()
