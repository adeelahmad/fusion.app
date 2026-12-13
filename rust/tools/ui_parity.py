"""Unit 11: the web app service (pytts/webapp, `pytts ui`) as the Python and the Rust (rust/app/src/ui.rs) serve
it, side by side: the app's files and pages, what they forward to the API and back, the localhost guard, the
errors, a missing build and an API that doesn't answer. Status, the headers that matter and the bytes must be
the same (Date and Server aside: aiohttp names itself).

    python3.11 -I rust/tools/ui_parity.py                             # the fixture's API, started here
    python3.11 -I rust/tools/ui_parity.py http://127.0.0.1:18952      # a running pytts api (the fixture's)

Both services run in a ui-parity folder in PARITY_FIXTURES (/home/claude/scratch/fixtures when unset), never
/tmp. With no API given, the fixture's is started there too: the Rust app as the HTTP replay starts it, on a
fresh copy of rust/fixture/home, its recordings copied into the same folder; the folder is removed at the end.
"""
import http.client
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = Path(os.environ.get("PARITY_FIXTURES") or "/home/claude/scratch/fixtures")
HERE = FIXTURES / "ui-parity"


def built(release):
    """The app as built: fusion (ADR-026), else pytts (a build from before the rename). It's run as `pytts`
    (argv[0]), so its help and errors name the program as the original's do."""
    for name in ("fusion", "pytts"):
        if (release / name).is_file():
            return release / name
    return release / "fusion"


RUST = built(ROOT / "rust" / "app" / "target" / "release")
DIST = ROOT / "web" / "dist"
HEADERS = ("content-type", "cache-control", "content-length", "etag", "last-modified", "accept-ranges",
           "content-range", "x-content-type-options", "referrer-policy", "allow", "set-cookie",
           "x-accel-buffering", "content-encoding", "content-disposition")


TAKEN = set()


def free_port() -> int:
    """A port nothing listens on, never handed out before in this run."""
    for p in range(18960, 18999):
        if p in TAKEN:
            continue
        with socket.socket() as s:
            try:
                s.bind(("127.0.0.1", p))
                TAKEN.add(p)
                return p
            except OSError:
                continue
    raise SystemExit("no free port in 18960-18998")


def wait(port: int) -> None:
    for _ in range(100):
        with socket.socket() as s:
            if s.connect_ex(("127.0.0.1", port)) == 0:
                return
        time.sleep(0.1)
    raise SystemExit(f"nothing listens on {port}")


def start_python(api: str, port: int, dist: Path):
    code = ("import sys; from pathlib import Path; import pytts.webapp as W; W.DIST = Path(sys.argv[1]); "
            "W.serve_ui(sys.argv[2], port=int(sys.argv[3]))")
    p = subprocess.Popen([sys.executable, "-c", code, str(dist), api, str(port)], cwd=str(HERE),
                         env={**os.environ, "PYTHONPATH": str(ROOT)}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    wait(port)
    return p


def start_rust(api: str, port: int, dist: Path):
    p = subprocess.Popen(["pytts", "ui", "--port", str(port), "--api", api, "--host", "127.0.0.1"], executable=str(RUST),
                         cwd=str(HERE),
                         env={**os.environ, "PYTTS_WEB_DIST": str(dist)}, stdout=subprocess.PIPE,
                         stderr=subprocess.STDOUT)
    wait(port)
    return p


def start_api():
    """The fixture's API as the HTTP replay starts it (the Rust app with no arguments, in a folder with a fresh
    rust/fixture/home), its recordings in this run's folder (PARITY_FIXTURES there)."""
    shutil.copytree(ROOT / "rust" / "fixture" / "home", HERE / "api" / "rust" / "fixture" / "home",
                    ignore=shutil.ignore_patterns("*-shm"))
    port = free_port()
    log = open(HERE / "api.log", "wb")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_", "WFT_"))}
    p = subprocess.Popen([str(RUST)], cwd=str(HERE / "api"), stdout=log, stderr=subprocess.STDOUT,
                         env={**env, "PORT": str(port), "PARITY_FIXTURES": str(HERE), "PYTTS_PYTHON": sys.executable})
    for _ in range(600):
        if p.poll() is not None:
            raise SystemExit(f"the fixture's API stopped: {(HERE / 'api.log').read_text()[-2000:]}")
        try:
            c = http.client.HTTPConnection("127.0.0.1", port, timeout=2)
            c.request("GET", "/api/info", headers={"Authorization": "Bearer tok", "Host": f"127.0.0.1:{port}"})
            if c.getresponse().status == 200:
                c.close()
                return p, f"http://127.0.0.1:{port}"
        except OSError:
            pass
        time.sleep(0.1)
    raise SystemExit("the fixture's API never answered")


def stop(procs) -> None:
    """Each asked to stop; one still serving an event stream gets aiohttp's shutdown_timeout (10 s), then is killed."""
    for p in procs:
        p.terminate()
    for p in procs:
        try:
            p.wait(15)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()


def ask(port: int, method: str, path: str, headers=None, body=None, stream=False):
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    h = {"Host": f"127.0.0.1:{port}", **(headers or {})}
    c.request(method, path, body=body, headers=h)
    r = c.getresponse()
    hs = {}
    for k, v in r.getheaders():
        k = k.lower()
        if k in HEADERS:
            hs[k] = hs[k] + " | " + v if k in hs else v
    if stream:  # an event stream: only that it's open (nothing may come for a while)
        data = b""
        if r.status != 200:
            data = r.read()
    else:
        data = r.read() if method != "HEAD" else b""
    c.close()
    return r.status, hs, data


def main() -> int:
    if HERE.exists():
        shutil.rmtree(HERE)
    HERE.mkdir(parents=True)
    own = None
    if len(sys.argv) > 1:
        api = sys.argv[1]
    else:
        own, api = start_api()
    try:
        return compare(api)
    finally:
        if own is not None:
            stop([own])
        shutil.rmtree(HERE, ignore_errors=True)


def compare(api: str) -> int:
    assets = sorted(p.name for p in (DIST / "assets").iterdir() if p.suffix == ".js")
    asset = f"/assets/{assets[0]}"
    css = next((f"/assets/{p.name}" for p in (DIST / "assets").iterdir() if p.suffix == ".css"), asset)
    top = sorted(p.name for p in DIST.iterdir() if p.is_file() and p.name != "index.html")
    tok = {"Authorization": "Bearer tok"}
    py_port, rs_port = free_port(), None
    procs = [start_python(api, py_port, DIST)]
    rs_port = free_port()
    procs.append(start_rust(api, rs_port, DIST))
    etag = ask(py_port, "GET", asset)[1].get("etag", "")
    cases = [
        ("GET", "/", None, None), ("HEAD", "/", None, None), ("GET", "/file/1", None, None),
        ("GET", "/settings/music?x=1", None, None), ("GET", "/index.html", None, None), ("GET", asset, None, None),
        ("GET", css, None, None), ("GET", "/assets/nothing-here.js", None, None),
        ("GET", asset, {"Range": "bytes=0-99"}, None), ("GET", asset, {"If-None-Match": etag}, None),
        ("GET", asset, {"Accept-Encoding": "gzip, br"}, None),
        ("GET", "/..%2f..%2fetc%2fpasswd", None, None), ("GET", "/assets/..%2findex.html", None, None),
        ("POST", "/", None, b"{}"), ("PUT", "/file/1", None, b""), ("DELETE", "/settings", None, None),
        ("GET", "/api/info", tok, None), ("GET", "/api/info", None, None),
        ("GET", "/api/search?q=party", tok, None),
        ("POST", "/api/login", {"X-Pytts": "1", "Content-Type": "application/json"}, b'{"token": "tok"}'),
        ("POST", "/api/login", {"X-Pytts": "1", "Content-Type": "application/json"}, b'{"token": "nope"}'),
        ("GET", "/api/nothing", tok, None), ("GET", "/api/", tok, None),
        ("GET", "/media/1", {**tok, "Range": "bytes=0-999"}, None), ("GET", "/iiif/1/manifest", None, None),
        ("GET", "/public/media/1", None, None), ("GET", "/api/files/6/cover", tok, None),
        ("GET", "/api/files/6/tags", tok, None),
    ] + [("GET", f"/{name}", None, None) for name in top]
    bad = 0
    for method, path, headers, body in cases:
        a = ask(py_port, method, path, headers, body)
        b = ask(rs_port, method, path, headers, body)
        if a != b:
            bad += 1
            print(f"DIFF {method} {path}\n  python {a[0]} {a[1]} {a[2][:120]!r}\n  rust   {b[0]} {b[1]} {b[2][:120]!r}")
        else:
            print(f"ok   {method} {path} -> {a[0]}")
    # the guard: another name for this machine is refused; localhost names pass
    for host in ("evil.example", f"localhost:{py_port}", "[::1]", "127.0.0.1"):
        a = ask(py_port, "GET", "/", {"Host": host})
        b = ask(rs_port, "GET", "/", {"Host": host})
        same = a[:2] == b[:2] and (a[0] != 403 or a[2] == b[2])
        bad += not same
        print(("ok  " if same else "DIFF") + f" Host: {host} -> {a[0]}" +
              ("" if same else f"\n  python {a[0]} {a[1]} {a[2][:80]!r}\n  rust   {b[0]} {b[1]} {b[2][:80]!r}"))
    # an event stream: its headers, and that it starts
    a = ask(py_port, "GET", "/api/events", tok, stream=True)
    b = ask(rs_port, "GET", "/api/events", tok, stream=True)
    same = a[:2] == b[:2]
    bad += not same
    print(("ok  " if same else "DIFF") + f" GET /api/events -> {a[0]} {a[1]}" + ("" if same else f" / {b[0]} {b[1]}"))
    stop(procs)
    # no build here, and an API that doesn't answer
    empty = Path(tempfile.mkdtemp(prefix="ui-nodist-", dir=HERE))
    dead = f"http://127.0.0.1:{free_port()}"
    py_port = free_port()
    procs = [start_python(dead, py_port, empty)]
    rs_port = free_port()
    procs.append(start_rust(dead, rs_port, empty))
    for method, path in (("GET", "/"), ("GET", "/file/1"), ("GET", "/api/info"), ("POST", "/media/1")):
        a = ask(py_port, method, path)
        b = ask(rs_port, method, path)
        a2 = (a[0], a[1], a[2].replace(str(empty).encode(), b"DIST"))
        b2 = (b[0], b[1], b[2].replace(str(empty).encode(), b"DIST"))
        same = a2 == b2
        bad += not same
        print(("ok  " if same else "DIFF") + f" (no build, no API) {method} {path} -> {a[0]}" +
              ("" if same else f"\n  python {a2}\n  rust   {b2}"))
    stop(procs)
    os.rmdir(empty)
    print(f"{'all the same' if not bad else f'{bad} differ'}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
