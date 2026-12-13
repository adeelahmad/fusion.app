"""Ports: a pytts web app left over from an earlier run is stopped and its port taken over; a port another pytts
API holds is refused, saying which process; and the services pytts serve starts don't outlive it."""

import os
import signal
import socket
import subprocess
import sys
import time

import pytest

from conftest import PROJECT
from test_web import demo, settings  # noqa: F401  (fixtures)

pytest.importorskip("aiohttp")
pytest.importorskip("psutil")


def _port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def _start(*args: str) -> subprocess.Popen:
    env = {**os.environ, "PYTHONPATH": str(PROJECT), "PYTTS_FRONT_DOOR": "0"}
    return subprocess.Popen([sys.executable, "-m", "pytts", *args], cwd=str(PROJECT), env=env,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)


def _until(test, timeout: float = 20) -> bool:
    end = time.time() + timeout
    while time.time() < end:
        if test():
            return True
        time.sleep(0.2)
    return False


def test_roles():
    from pytts.ports import _role
    assert _role(["/usr/bin/python3", "-m", "pytts", "ui", "--port", "1"]) == "ui"
    assert _role(["/bin/sh", "/usr/local/bin/pytts", "serve", "--watch"]) == "serve"
    assert _role(["/home/a/pytts/bin/pytts", "api"]) == "api"
    assert _role(["python3", "-m", "http.server", "8000"]) == ""


def test_an_earlier_web_app_is_replaced_and_an_api_is_not(demo):
    from pytts import ports
    ui_port, api_port = _port(), _port()
    old = _start("ui", "--port", str(ui_port), "--api", f"http://127.0.0.1:{api_port}")
    api = _start("api", "--port", str(api_port))
    try:
        assert _until(lambda: not ports.free("127.0.0.1", ui_port) and not ports.free("127.0.0.1", api_port))
        ports.claim("127.0.0.1", ui_port, "the web app", "--port")  # the leftover web app is stopped
        assert old.wait(15) is not None and ports.free("127.0.0.1", ui_port)
        with pytest.raises(SystemExit) as e:
            ports.claim("127.0.0.1", api_port, "the API", "--api-port")
        assert f"pid {api.pid}: pytts api" in str(e.value) and api.poll() is None  # said who, left running
    finally:
        for p in (old, api):
            if p.poll() is None:
                p.terminate()
                p.wait(20)


def test_the_services_stop_with_serve(demo):
    from pytts import ports
    ui_port, api_port = _port(), _port()
    serve = _start("serve", "--port", str(ui_port), "--api-port", str(api_port))
    try:
        assert _until(lambda: not ports.free("127.0.0.1", ui_port) and not ports.free("127.0.0.1", api_port), 40)
        again = subprocess.run([sys.executable, "-m", "pytts", "serve", "--port", str(ui_port), "--api-port",
                                str(api_port)], cwd=str(PROJECT), env={**os.environ, "PYTHONPATH": str(PROJECT)},
                               capture_output=True, text=True, timeout=60)
        assert again.returncode == 0 and "already running" in again.stdout
        os.kill(serve.pid, signal.SIGKILL)  # killed outright: no chance to stop its services itself
        assert _until(lambda: ports.free("127.0.0.1", ui_port) and ports.free("127.0.0.1", api_port), 20)
    finally:
        if serve.poll() is None:
            serve.kill()
        serve.wait(10)


def test_serve_stops_with_the_app_that_started_it(demo):
    """The desktop app starts `pytts serve` with PYTTS_SUPERVISOR = its pid: killed outright, serve notices and
    stops its services too (here a stand-in app: a Python process that starts serve, then waits)."""
    from pytts import ports
    ui_port, api_port = _port(), _port()
    app = subprocess.Popen([sys.executable, "-c", (
        "import os, subprocess, sys, time\n"
        "env = {**os.environ, 'PYTTS_SUPERVISOR': str(os.getpid())}\n"
        f"subprocess.Popen([sys.executable, '-m', 'pytts', 'serve', '--port', '{ui_port}', '--api-port', '{api_port}'],"
        " env=env)\n"
        "time.sleep(600)\n")], cwd=str(PROJECT), env={**os.environ, "PYTHONPATH": str(PROJECT)})
    try:
        assert _until(lambda: not ports.free("127.0.0.1", ui_port) and not ports.free("127.0.0.1", api_port), 40)
        os.kill(app.pid, signal.SIGKILL)  # the app gone, without a word to serve
        assert _until(lambda: ports.free("127.0.0.1", ui_port) and ports.free("127.0.0.1", api_port), 40)
        import psutil
        assert _until(lambda: not [p for p in psutil.process_iter(["cmdline"]) if p.info["cmdline"]
                                   and "serve" in p.info["cmdline"] and str(ui_port) in p.info["cmdline"]], 40)
    finally:
        if app.poll() is None:
            app.kill()
        app.wait(10)
