"""Looking after pytts itself: run the web UI + folder watching as a login service (launchd on macOS,
systemd --user on Linux), and update the installed copy in place from a zip, a folder, a URL or git
(the old copy is kept as a zip under ~/.config/pytts/backups; dependencies are topped up after)."""

import os
import shutil
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path
from typing import List, Optional, Tuple

from . import __version__
from .settings import HOME, PACKAGE_DIR

LABEL = "com.pytts.serve"
ROOT = PACKAGE_DIR.parent           # the checkout: bin/, pytts/, pyproject.toml
LOGS = HOME / "logs"


def launcher() -> List[str]:
    """How a service should start pytts: the launcher when this is a checkout, else this interpreter."""
    sh = ROOT / "bin" / "pytts"
    if sh.is_file() and os.name != "nt":
        return [str(sh)]
    return [sys.executable, "-m", "pytts"]


def _path_env() -> str:
    extra = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", str(Path.home() / ".local" / "bin")]
    seen, out = set(), []
    for d in os.environ.get("PATH", "").split(os.pathsep) + extra:
        if d and d not in seen:
            seen.add(d)
            out.append(d)
    return os.pathsep.join(out)


# --------------------------------------------------------------------------- #
# service
# --------------------------------------------------------------------------- #
def plist_path() -> Path:
    return Path.home() / "Library" / "LaunchAgents" / f"{LABEL}.plist"


def unit_path() -> Path:
    return Path.home() / ".config" / "systemd" / "user" / "pytts.service"


def _node_env() -> dict:
    """This node's environment overrides (node.env), for launchd (systemd reads the file itself)."""
    p = HOME / "node.env"
    out = {}
    if p.is_file():
        for line in p.read_text().splitlines():
            if "=" in line and not line.lstrip().startswith("#"):
                k, v = line.split("=", 1)
                out[k.strip()] = v.strip()
    return out


def install_service(watch: bool = True, extra: Optional[List[str]] = None) -> str:
    args = launcher() + ["serve"] + (["--watch"] if watch else []) + (extra or [])
    LOGS.mkdir(parents=True, exist_ok=True)
    if sys.platform == "darwin":
        import plistlib
        doc = {"Label": LABEL, "ProgramArguments": args, "RunAtLoad": True, "KeepAlive": {"SuccessfulExit": False},
               "WorkingDirectory": str(HOME), "StandardOutPath": str(LOGS / "serve.log"),
               "StandardErrorPath": str(LOGS / "serve.log"), "ProcessType": "Background",
               "EnvironmentVariables": {"PATH": _path_env(), "PYTTS_HOME": str(HOME), **_node_env()}}
        p = plist_path()
        p.parent.mkdir(parents=True, exist_ok=True)
        uid = os.getuid()
        subprocess.run(["launchctl", "bootout", f"gui/{uid}/{LABEL}"], capture_output=True)
        p.write_bytes(plistlib.dumps(doc))
        r = subprocess.run(["launchctl", "bootstrap", f"gui/{uid}", str(p)], capture_output=True, text=True)
        if r.returncode != 0:
            r = subprocess.run(["launchctl", "load", "-w", str(p)], capture_output=True, text=True)
        if r.returncode != 0:
            raise RuntimeError(f"launchctl: {(r.stderr or r.stdout).strip()}")
        return (f"installed {p}: `{' '.join(args)}` starts at login and restarts if it stops. Logs: {LOGS / 'serve.log'}."
                " Folders under Desktop/Documents/Downloads or on removable volumes may need Full Disk Access for the "
                "Python it runs (System Settings > Privacy & Security).")
    if sys.platform.startswith("linux"):
        p = unit_path()
        p.parent.mkdir(parents=True, exist_ok=True)
        exec_line = " ".join(_quote(a) for a in args)
        p.write_text(f"[Unit]\nDescription=pytts web UI and folder watching\nAfter=network-online.target\n\n"
                     f"[Service]\nExecStart={exec_line}\nRestart=on-failure\nRestartSec=10\n"
                     f"Environment=PYTTS_HOME={HOME}\nEnvironment=PATH={_path_env()}\nWorkingDirectory={HOME}\n"
                     f"EnvironmentFile=-{HOME / 'node.env'}\n"
                     f"KillSignal=SIGINT\nTimeoutStopSec=120\n\n[Install]\nWantedBy=default.target\n")
        for cmd in (["systemctl", "--user", "daemon-reload"], ["systemctl", "--user", "enable", "--now", "pytts.service"]):
            r = subprocess.run(cmd, capture_output=True, text=True)
            if r.returncode != 0:
                raise RuntimeError(f"{' '.join(cmd)}: {(r.stderr or r.stdout).strip()}")
        return (f"installed {p} (systemctl --user status pytts). To keep it running when you're logged out: "
                f"loginctl enable-linger {os.environ.get('USER', '$USER')}")
    raise RuntimeError("no service manager support here: run `pytts serve --watch` from Task Scheduler (Windows) "
                       "or your own supervisor")


def uninstall_service() -> str:
    if sys.platform == "darwin":
        p = plist_path()
        subprocess.run(["launchctl", "bootout", f"gui/{os.getuid()}/{LABEL}"], capture_output=True)
        if p.exists():
            p.unlink()
            return f"removed {p}"
        return "no pytts service installed"
    if sys.platform.startswith("linux"):
        p = unit_path()
        subprocess.run(["systemctl", "--user", "disable", "--now", "pytts.service"], capture_output=True)
        if p.exists():
            p.unlink()
            subprocess.run(["systemctl", "--user", "daemon-reload"], capture_output=True)
            return f"removed {p}"
        return "no pytts service installed"
    return "no service manager support here"


def service_status() -> str:
    if sys.platform == "darwin":
        if not plist_path().exists():
            return "not installed (pytts service install)"
        r = subprocess.run(["launchctl", "print", f"gui/{os.getuid()}/{LABEL}"], capture_output=True, text=True)
        state = next((ln.strip() for ln in r.stdout.splitlines() if ln.strip().startswith("state =")), "")
        return f"installed ({plist_path()}); {state or 'not loaded'}; logs {LOGS / 'serve.log'}"
    if sys.platform.startswith("linux"):
        if not unit_path().exists():
            return "not installed (pytts service install)"
        r = subprocess.run(["systemctl", "--user", "is-active", "pytts.service"], capture_output=True, text=True)
        return f"installed ({unit_path()}); {r.stdout.strip() or r.stderr.strip()}"
    return "no service manager support here"


def _quote(a: str) -> str:
    return f'"{a}"' if any(c in a for c in ' \t"') else a


# --------------------------------------------------------------------------- #
# update
# --------------------------------------------------------------------------- #
def _version_of(project: Path) -> str:
    try:
        for line in (project / "pytts" / "__init__.py").read_text().splitlines():
            if line.startswith("__version__"):
                return line.split("=", 1)[1].strip().strip("\"'")
    except OSError:
        pass
    return "?"


def _find_project(folder: Path) -> Optional[Path]:
    for cand in [folder, *sorted(p for p in folder.rglob("pyproject.toml"))]:
        d = cand if cand.is_dir() else cand.parent
        if (d / "pyproject.toml").is_file() and (d / "pytts" / "__init__.py").is_file():
            return d
    return None


UPDATED = ("pytts", "bin", "tests", "web", "pyproject.toml", "README.md", "CHANGES.md", "transcribe_batch.py")


def checkout() -> bool:
    """A source copy (the zip or a git checkout, with bin/pytts), not a pip-installed package."""
    return (ROOT / "pyproject.toml").is_file() and (ROOT / "pytts" / "__init__.py").is_file()


def backup() -> Path:
    """The files an update replaces, as a zip that `pytts update --from` takes back."""
    dest = HOME / "backups" / f"pytts-{__version__}-{time.strftime('%Y%m%d-%H%M%S')}.zip"
    dest.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(dest, "w", zipfile.ZIP_DEFLATED) as z:
        for name in UPDATED:
            src = ROOT / name
            files = [src] if src.is_file() else sorted(q for q in src.rglob("*") if q.is_file()) if src.is_dir() else []
            for f in files:
                if "__pycache__" not in f.parts and f.suffix != ".pyc":
                    z.write(f, Path("pytts") / f.relative_to(ROOT))
    return dest


def _swap(project: Path) -> None:
    """Put the new copy in place: staged next to the old files first (same disk), swapped in by
    renames, and put back as it was if anything fails part-way."""
    stage = Path(tempfile.mkdtemp(prefix=".pytts-update-", dir=str(ROOT)))
    moved: List[Tuple[Path, Path]] = []  # (live path, where the old one went)
    placed: List[Path] = []
    try:
        (stage / "new").mkdir()
        (stage / "old").mkdir()
        for name in UPDATED:
            new = project / name
            if new.is_dir():
                shutil.copytree(new, stage / "new" / name, ignore=shutil.ignore_patterns("__pycache__", "*.pyc"))
            elif new.is_file():
                shutil.copy2(new, stage / "new" / name)
        for name in UPDATED:
            staged, live = stage / "new" / name, ROOT / name
            if not staged.exists():
                continue
            if live.exists() or live.is_symlink():
                os.replace(live, stage / "old" / name)
                moved.append((live, stage / "old" / name))
            os.replace(staged, live)
            placed.append(live)
    except BaseException:
        for live in placed:
            if live.is_dir() and not live.is_symlink():
                shutil.rmtree(live, ignore_errors=True)
            else:
                live.unlink(missing_ok=True)
        for live, old in moved:
            os.replace(old, live)
        raise
    finally:
        shutil.rmtree(stage, ignore_errors=True)
    launcher_sh = ROOT / "bin" / "pytts"
    if launcher_sh.exists() and os.name != "nt":
        launcher_sh.chmod(0o755)


def _pip_update(source: str, log) -> str:
    """pytts installed with pip / pipx / uv: let the installer replace it."""
    from . import bootstrap
    if not source:
        raise RuntimeError("pytts is installed as a package here: pytts update --from <pytts.zip | folder | https://...zip>"
                           " (or upgrade it the way you installed it, e.g. pipx upgrade)")
    target = source if source.startswith(("http://", "https://", "git+")) else str(Path(source).expanduser().resolve())
    allowed, why = bootstrap.can_install()
    cmd = bootstrap.installer()
    if not allowed or cmd is None:
        raise RuntimeError(f"can't install here ({why or 'no pip or uv'}): {sys.executable} -m pip install --upgrade {target}")
    log(f"installing {target}")
    r = subprocess.run(cmd + ["--upgrade", target], capture_output=True, text=True)
    if r.returncode != 0:
        raise RuntimeError(f"install failed: {(r.stderr or r.stdout).strip()[-600:]}")
    v = subprocess.run([sys.executable, "-c", "import pytts; print(pytts.__version__)"], capture_output=True, text=True)
    return f"updated {__version__} -> {v.stdout.strip() or '?'} ({sys.executable})"


def update(source: str = "", log=print) -> str:
    """Replace this copy of pytts with a newer one: from a zip / folder / URL, or `git pull` in a checkout."""
    if not checkout():
        return _pip_update(source, log)
    if not source:
        if (ROOT / ".git").exists():
            r = subprocess.run(["git", "-C", str(ROOT), "pull", "--ff-only"], capture_output=True, text=True)
            if r.returncode != 0:
                raise RuntimeError(f"git pull: {(r.stderr or r.stdout).strip()}")
            return f"{r.stdout.strip()}\nnow {_version_of(ROOT)}" + _topup(log)
        raise RuntimeError("this copy isn't a git checkout: pytts update --from <pytts.zip | folder | https://...zip>")
    with tempfile.TemporaryDirectory(prefix="pytts_update_") as t:
        tmp = Path(t)
        src = Path(os.path.expanduser(source))
        if source.startswith(("http://", "https://")):
            from .provision import fetch
            src = fetch(source, tmp / "download.zip", log)
        if src.is_file() and zipfile.is_zipfile(src):
            with zipfile.ZipFile(src) as z:
                for info in z.infolist():  # refuse anything that would land outside the folder
                    name = info.filename.replace("\\", "/")
                    if name.startswith("/") or ".." in name.split("/") or (len(name) > 1 and name[1] == ":"):
                        raise RuntimeError(f"unsafe path in the zip: {info.filename}")
                    if (info.external_attr >> 16) & 0o170000 == 0o120000:
                        raise RuntimeError(f"the zip holds a symlink ({info.filename}); not taking it")
                z.extractall(tmp / "new")
            project = _find_project(tmp / "new")
        elif src.is_dir():
            project = _find_project(src)
        else:
            raise RuntimeError(f"{source}: not a zip or a folder")
        if project is None:
            raise RuntimeError(f"{source}: no pytts project in it (pyproject.toml + pytts/)")
        if project.resolve() == ROOT.resolve():
            return "that is this copy already"
        new_version = _version_of(project)
        saved = backup()
        log(f"current copy ({__version__}) saved to {saved} (pytts update --from that zip goes back)")
        _swap(project)
    return f"updated {__version__} -> {new_version} in {ROOT}" + _topup(log)


def _topup(log) -> str:
    """Install whatever the new version's base needs (same as the launcher's first run)."""
    r = subprocess.run([sys.executable, "-m", "pytts.bootstrap", "base"], cwd=str(ROOT),
                       env=dict(os.environ, PYTHONPATH=str(ROOT)), capture_output=True, text=True)
    if r.returncode != 0:
        return f"\ndependencies: {(r.stderr or r.stdout).strip()[-400:]} (run pytts doctor)"
    return "\ndependencies up to date"
