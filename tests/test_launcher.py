"""The shell launcher and `pytts install` (the full first-run bootstrap is opt-in: PYTTS_TEST_BOOTSTRAP=1)."""

import os
import subprocess
import sys

import pytest

from conftest import PROJECT
from pytts import __version__

LAUNCHER = PROJECT / "bin" / "pytts"


def _env(tmp_path, **kw):
    env = {k: v for k, v in os.environ.items() if not k.startswith("PYTTS_")}
    env.update(PYTTS_HOME=str(tmp_path / "home"), PYTTS_PYTHON=sys.executable, **kw)
    return env


def test_launcher_uses_given_python(tmp_path):
    r = subprocess.run(["sh", str(LAUNCHER), "--version"], env=_env(tmp_path), capture_output=True, text=True)
    assert r.returncode == 0 and r.stdout.strip() == f"pytts {__version__}", r.stderr


def test_install_links_launcher(tmp_path):
    bindir = tmp_path / "bin"
    r = subprocess.run(["sh", str(LAUNCHER), "install", "--dir", str(bindir)], env=_env(tmp_path),
                       capture_output=True, text=True)
    assert r.returncode == 0, r.stderr
    link = bindir / "pytts"
    assert link.is_symlink() and os.path.realpath(link) == str(LAUNCHER.resolve())
    r = subprocess.run([str(link), "config", "--path"], env=_env(tmp_path), capture_output=True, text=True)
    assert r.returncode == 0 and r.stdout.strip() == str(tmp_path / "home" / "config.yml")
    again = subprocess.run(["sh", str(LAUNCHER), "install", "--dir", str(bindir)], env=_env(tmp_path),
                           capture_output=True, text=True)
    assert again.returncode == 0  # re-linking itself is fine
    other = tmp_path / "bin2"
    other.mkdir()
    (other / "pytts").write_text("#!/bin/sh\necho someone else\n")
    clash = subprocess.run(["sh", str(LAUNCHER), "install", "--dir", str(other)], env=_env(tmp_path),
                           capture_output=True, text=True)
    assert clash.returncode != 0 and "--force" in clash.stderr


@pytest.mark.skipif(not os.environ.get("PYTTS_TEST_BOOTSTRAP"), reason="downloads uv, Python packages (set "
                                                                       "PYTTS_TEST_BOOTSTRAP=1)")
def test_first_run_bootstrap(tmp_path):
    env = {k: v for k, v in os.environ.items() if not k.startswith("PYTTS_")}
    env.update(PYTTS_HOME=str(tmp_path / "home"), PATH="/usr/local/bin:/usr/bin:/bin")
    r = subprocess.run(["sh", str(LAUNCHER), "doctor", "--json"], env=env, capture_output=True, text=True,
                       timeout=3600)
    from pytts.bootstrap import BASE_TAG
    assert (tmp_path / "home" / "venv" / ".pytts-base").read_text().strip() == BASE_TAG, r.stderr[-2000:]
    assert '"vad": "ok"' in r.stdout and '"voice": "ok"' in r.stdout
