"""Finding the programs pytts runs (ffmpeg, ffprobe and the like), however pytts was started.

A Mac app opened from the Finder, a launchd or systemd service and cron all start pytts with a short PATH
(/usr/bin:/bin:/usr/sbin:/sbin), so Homebrew's /opt/homebrew/bin and whatever a shell profile adds are missing.
`fix_path` (the first thing pytts does) adds the usual install folders that exist. `find` also asks the login
shell for its PATH when a program still isn't there (once per process, a few seconds at most) and adds that to
PATH too, so the programs pytts starts find it as well. Standard library only."""

import os
import shutil
import subprocess
import sys
import threading
from pathlib import Path
from typing import Dict, List, Optional, Tuple

MARK = "__PYTTS_PATH__"
_lock = threading.Lock()
_shell: Optional[List[str]] = None   # the login shell's PATH, once asked ([] when it couldn't say)
_set: Dict[str, str] = {}            # program -> where a setting says it is (ffmpeg_path)


def usual_dirs() -> List[str]:
    """Where package managers and installers put programs, in the order to try them."""
    home = Path.home()
    if os.name == "nt":
        local = os.environ.get("LOCALAPPDATA", "")
        dirs = [os.path.join(local, "Microsoft", "WinGet", "Links") if local else "",
                str(home / "scoop" / "shims"), r"C:\ProgramData\chocolatey\bin", r"C:\ffmpeg\bin"]
    else:
        dirs = ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin", "/usr/local/sbin", "/opt/local/bin",
                "/home/linuxbrew/.linuxbrew/bin", str(home / ".linuxbrew" / "bin"), str(home / ".local" / "bin"),
                str(home / "bin"), "/snap/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"]
    return [d for d in dirs if d]


def on_path() -> List[str]:
    return [d for d in os.environ.get("PATH", "").split(os.pathsep) if d]


def add_to_path(dirs: List[str]) -> List[str]:
    """Put the folders that exist and aren't on PATH yet at its end (what's on PATH still comes first)."""
    have = set(on_path())
    added = [d for d in dict.fromkeys(dirs) if d and d not in have and os.path.isdir(d)]
    if added:
        os.environ["PATH"] = os.pathsep.join(on_path() + added)
    return added


def fix_path() -> List[str]:
    """The usual install folders onto PATH. Returns those added."""
    return add_to_path(usual_dirs())


def shell_path(timeout: float = 4.0) -> List[str]:
    """The login shell's PATH, with its profile and rc files read (as a Terminal window would have it).
    Asked once per process; [] when it couldn't say (Windows, no shell, too slow)."""
    global _shell
    with _lock:
        if _shell is not None:
            return _shell
        _shell = []
        if os.name == "nt":
            return _shell
        shell = os.environ.get("SHELL", "")
        if not shell.startswith("/") or not os.access(shell, os.X_OK):
            shell = "/bin/zsh" if sys.platform == "darwin" and os.path.exists("/bin/zsh") else "/bin/sh"
        script = f'printf "{MARK}%s{MARK}" "$PATH"'
        for flags in (["-i", "-l", "-c"], ["-l", "-c"]):  # -i reads .zshrc/.bashrc too; some shells refuse it
            try:
                p = subprocess.run([shell, *flags, script], stdin=subprocess.DEVNULL, capture_output=True,
                                   text=True, errors="replace", timeout=timeout)
            except (OSError, subprocess.SubprocessError):
                continue
            parts = p.stdout.split(MARK)
            if len(parts) >= 3 and parts[1].strip():
                _shell = [d for d in parts[1].strip().split(os.pathsep) if d]
                break
        return _shell


def forget() -> None:
    """Ask the login shell again next time (after installing something)."""
    global _shell
    with _lock:
        _shell = None


def configure(**paths: str) -> None:
    """Where settings say programs are: configure(ffmpeg="/opt/ffmpeg/bin/ffmpeg"). Empty = look for it."""
    for name, value in paths.items():
        _set[name] = (value or "").strip()


def _exe(name: str) -> str:
    return name + ".exe" if os.name == "nt" and not name.lower().endswith(".exe") else name


def _runnable(p: Path) -> bool:
    return p.is_file() and os.access(p, os.X_OK)


def from_setting(name: str) -> Tuple[Optional[str], str]:
    """(the program the setting names, '') or (None, why the setting is no good); (None, '') when unset."""
    value = _set.get(name, "")
    if not value:
        return None, ""
    p = Path(os.path.expanduser(value))
    if p.is_dir():
        p = p / _exe(name)
    if _runnable(p):
        return str(p), ""
    if os.sep not in value and "/" not in value:
        found = shutil.which(value)
        if found:
            return found, ""
    return None, f"the setting says {value}, and that isn't a program pytts can run"


def locate(name: str) -> Tuple[Optional[str], str]:
    """(path, how it was found) - how: 'setting', 'PATH', 'usual folder', 'login shell' - or (None, why not)."""
    found, bad = from_setting(name)
    if found:
        return found, "setting"
    found = shutil.which(name)
    if found:
        return found, "PATH"
    if fix_path():
        found = shutil.which(name)
        if found:
            return found, "usual folder"
    dirs = shell_path()
    if dirs:
        found = shutil.which(name, path=os.pathsep.join(dirs))
        if found:
            add_to_path(dirs)  # so what pytts starts finds it too
            return found, "login shell"
    return None, bad or "not on PATH, in the usual folders or on the login shell's PATH"


def find(name: str) -> Optional[str]:
    """The program: where a setting says, else on PATH, in the usual install folders or on the login shell's PATH."""
    return locate(name)[0]
