"""Real calendar and address book servers on this computer, for the tests of fusion-dav (ADR-202): Radicale, which asks
for a name and a password, and Xandikos. Each starts empty but for a calendar and an address book.

    pip install radicale xandikos
    python3 rust/tools/dav_servers.py cargo test --release --manifest-path rust/dav/Cargo.toml a_real_server

runs the command once for each, with FUSION_DAV_REAL="<address> <name> <password>". A script can use `radicale` and
`xandikos` below as context managers."""
import base64
import contextlib
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

USER, PASSWORD = "ada", "correct-horse"
BIN = Path(sys.executable).parent


def port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def ask(method, url, body="", **heads):
    """One request, as another program would make it: (status, heads, body)."""
    login = base64.b64encode(f"{USER}:{PASSWORD}".encode()).decode()
    r = urllib.request.Request(url, data=body.encode() or None, method=method, headers={"Authorization": f"Basic {login}", **{k.replace("_", "-"): v for k, v in heads.items()}})
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    try:
        with opener.open(r, timeout=20) as got:
            return got.status, dict(got.headers), got.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers), e.read().decode()


@contextlib.contextmanager
def running(name, args, p, home):
    program = BIN / name
    log = Path(os.environ.get("TMPDIR", ".")) / f"{name}.log"
    with log.open("w") as out:
        s = subprocess.Popen([str(program) if program.exists() else name, *args], stdout=out, stderr=out,
                             # (Xandikos commits to a git folder: the person's own git settings stay out of it)
                             env={**os.environ, "HOME": str(home), "XDG_CONFIG_HOME": str(home), "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"})
        try:
            for _ in range(100):
                with contextlib.suppress(OSError), socket.create_connection(("127.0.0.1", p), 1):
                    break
                time.sleep(0.1)
            else:
                raise SystemExit(f"{name} didn't start: {log.read_text()}")
            yield
        finally:
            s.terminate()
            s.wait()


@contextlib.contextmanager
def radicale(where, at=None):
    """At http://127.0.0.1:<port>: the calendars are at /ada/."""
    p, where = at or port(), Path(where)
    where.mkdir(parents=True, exist_ok=True)
    (where / "users").write_text(f"{USER}:{PASSWORD}\n")
    (where / "config").write_text(f"[server]\nhosts = 127.0.0.1:{p}\n[auth]\ntype = htpasswd\nhtpasswd_filename = {where}/users\nhtpasswd_encryption = plain\ndelay = 0\n"
                                  f"[storage]\nfilesystem_folder = {where}/data\n[web]\ntype = none\n")
    with running("radicale", ["--config", str(where / "config")], p, where):
        url = f"http://127.0.0.1:{p}"
        make(url, "home", "Home", "#34c759ff")
        ask("MKCOL", f"{url}/{USER}/people/", '<?xml version="1.0"?><mkcol xmlns="DAV:" xmlns:C="urn:ietf:params:xml:ns:carddav"><set><prop><resourcetype><collection/><C:addressbook/></resourcetype><displayname>People</displayname></prop></set></mkcol>')
        yield url


def make(url, path, name, colour):
    """Another calendar on Radicale."""
    ask("MKCALENDAR", f"{url}/{USER}/{path}/", f'<?xml version="1.0"?><C:mkcalendar xmlns="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav" xmlns:A="http://apple.com/ns/ical/"><set><prop><displayname>{name}</displayname><A:calendar-color>{colour}</A:calendar-color><C:supported-calendar-component-set><C:comp name="VEVENT"/></C:supported-calendar-component-set></prop></set></C:mkcalendar>')


@contextlib.contextmanager
def xandikos(where):
    """It asks for no password here, and takes any."""
    p, where = port(), Path(where)
    where.mkdir(parents=True, exist_ok=True)
    with running("xandikos", ["-l", "127.0.0.1", "-p", str(p), "-d", str(where / "data"), "--state-dir", str(where / "state"), "--defaults", "--no-detect-systemd"], p, where):
        yield f"http://127.0.0.1:{p}"


def main():
    bad = 0
    for server in (radicale, xandikos):
        where = tempfile.mkdtemp(prefix=server.__name__)
        with server(where) as url:
            print(f"== {server.__name__}", flush=True)
            bad |= subprocess.run(sys.argv[1:], env={**os.environ, "FUSION_DAV_REAL": f"{url} {USER} {PASSWORD}"}).returncode
        shutil.rmtree(where)
    sys.exit(bad)


if __name__ == "__main__":
    main()
