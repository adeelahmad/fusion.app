"""Logs: what pytts did, in files under ~/.config/pytts/logs - one per service (api, ui, serve, watch, run, cli),
rotated at 5 MB, three kept - besides the terminal.

Debug logging: `--debug` on any command, PYTTS_DEBUG=1, or log_level: debug (Settings > Logs, live). It adds
every API request with its time, slow catalogue statements and where they came from, node syncs, the watcher's
decisions, the copies to the default store, and each command pytts runs (ffmpeg, whisper, rclone) with how long
it took; errors always come with their traceback. A crash or a hang leaves every thread's stack in crash.log
(Mac / Linux: `kill -USR1 <pid>` writes them there without stopping it). Errors in the web app (the browser)
are written to api.log too. `pytts logs` reads them; Settings > Logs > Download makes one zip of them all, with
the version and settings (keys and tokens left out), to send when asking for help."""

import faulthandler
import io
import json
import logging
import logging.handlers
import os
import platform
import re
import sys
import threading
import time
import zipfile
from pathlib import Path
from typing import Any, Dict, List, Optional

LEVELS = {"debug": logging.DEBUG, "info": logging.INFO, "warning": logging.WARNING, "error": logging.ERROR}
FORMAT = "%(asctime)s %(levelname)-7s %(process)d %(name)s: %(message)s"
CONSOLE = "pytts: %(message)s"
MAX_BYTES, KEEP = 5 * 1024 * 1024, 3
ROLES = ("api", "ui", "serve", "watch", "run", "cli", "crash")

log = logging.getLogger("pytts")
DEBUG = False             # debug logging on (cheap checks in hot paths read this)
_state: Dict[str, Any] = {"file": None, "role": None, "dir": None, "crash": None, "level": None}
_lock = threading.Lock()


def _truthy(v: Optional[str]) -> bool:
    return str(v or "").strip().lower() not in ("", "0", "no", "false", "off")


def wanted_level(cfg: Any = None) -> int:
    """PYTTS_DEBUG=1 > PYTTS_LOG_LEVEL > log_level in the settings > info."""
    if _truthy(os.environ.get("PYTTS_DEBUG")):
        return logging.DEBUG
    name = os.environ.get("PYTTS_LOG_LEVEL") or (getattr(cfg, "log_level", "") if cfg is not None else "") or "info"
    return LEVELS.get(str(name).strip().lower(), logging.INFO)


def level_name(level: Optional[int] = None) -> str:
    level = _state["level"] if level is None else level
    return {v: k for k, v in LEVELS.items()}.get(level or logging.INFO, "info")


def folder(cfg: Any = None) -> Path:
    custom = (getattr(cfg, "log_dir", "") or "") if cfg is not None else ""
    if not custom and _state["dir"] is not None and cfg is None:
        return _state["dir"]
    if custom:
        return Path(custom).expanduser()
    from . import settings as S
    return Path(S.HOME) / "logs"


class _Console(logging.StreamHandler):
    """The terminal: always today's sys.stderr (tests and the supervisor swap it), and records marked file_only
    stay out (they're printed there already)."""

    @property
    def stream(self):  # type: ignore[override]
        return sys.stderr

    @stream.setter
    def stream(self, value):  # StreamHandler.__init__ sets it
        pass

    def filter(self, record: logging.LogRecord) -> bool:
        return not getattr(record, "file_only", False) and super().filter(record)


class _Quiet(logging.Filter):
    """In the file at info: aiohttp's per-request access lines and asyncio's chatter only in debug."""

    def filter(self, record: logging.LogRecord) -> bool:
        if DEBUG:
            return True
        return not (record.name == "aiohttp.access" or (record.name == "asyncio" and record.levelno < logging.WARNING))


def _console_handler() -> logging.Handler:
    for h in logging.getLogger().handlers:
        if isinstance(h, _Console):
            return h
    h = _Console()
    h.setFormatter(logging.Formatter(CONSOLE))
    logging.getLogger().addHandler(h)
    return h


def setup(role: str, cfg: Any = None, console_debug: Optional[bool] = None) -> Optional[Path]:
    """Logging for this process: the terminal as before (warnings and errors; everything with --debug) plus
    <logs>/<role>.log. Safe to call again (a new role, folder or level replaces the old)."""
    global DEBUG
    with _lock:
        level = wanted_level(cfg)
        DEBUG = level <= logging.DEBUG
        root = logging.getLogger()
        root.setLevel(min(level, logging.INFO) if not DEBUG else logging.DEBUG)
        console = _console_handler()
        loud = DEBUG and (console_debug if console_debug is not None else _truthy(os.environ.get("PYTTS_DEBUG")))
        console.setLevel(logging.DEBUG if loud else logging.WARNING)
        for noisy in ("aiosqlite", "urllib3", "asyncio", "PIL", "matplotlib", "numba", "httpx", "httpcore",
                      "filelock", "fsspec", "h5py", "multipart"):
            logging.getLogger(noisy).setLevel(logging.WARNING if noisy != "asyncio" or not DEBUG else logging.DEBUG)
        where = folder(cfg)
        path = where / f"{role}.log"
        old = _state["file"]
        if old is None or old.baseFilename != os.path.abspath(path):
            try:
                where.mkdir(parents=True, exist_ok=True)
                fh = logging.handlers.RotatingFileHandler(path, maxBytes=MAX_BYTES, backupCount=KEEP,
                                                          encoding="utf-8", delay=True)
            except OSError as e:
                print(f"pytts: can't write logs to {where}: {e}", file=sys.stderr)
                fh = None
            if old is not None:
                root.removeHandler(old)
                old.close()
            if fh is not None:
                fh.setFormatter(logging.Formatter(FORMAT))
                fh.addFilter(_Quiet())
                root.addHandler(fh)
            _state["file"] = fh
        if _state["file"] is not None:
            _state["file"].setLevel(level)
        _state.update(role=role, dir=where, level=level)
        _crash_log(where)
    if not getattr(sys, "_pytts_hooks", False):
        _hooks()
    return path if _state["file"] is not None else None


def set_level(name: str) -> str:
    """Change the level live (Settings > Logs)."""
    if name not in LEVELS:
        raise ValueError(f"log level is one of {', '.join(LEVELS)}")
    os.environ.pop("PYTTS_LOG_LEVEL", None)
    os.environ.pop("PYTTS_DEBUG", None)  # chosen here, it wins over how this process was started

    class _C:
        log_level = name
        log_dir = str(_state["dir"]) if _state["dir"] else ""
    if _state["role"]:
        setup(_state["role"], _C, console_debug=False)
    else:  # logging was never set up in this process (an embedded server, tests): the level still changes
        global DEBUG
        with _lock:
            level = LEVELS[name]
            DEBUG = level <= logging.DEBUG
            logging.getLogger().setLevel(min(level, logging.INFO) if not DEBUG else logging.DEBUG)
            _state["level"] = level
    return level_name()


def apply(cfg: Any) -> None:
    """After the settings are loaded: their log_level / log_dir (the terminal stays as it was)."""
    if _state["role"]:
        setup(_state["role"], cfg, console_debug=None)


def _crash_log(where: Path) -> None:
    """faulthandler: a crash (or `kill -USR1 <pid>`) writes every thread's stack to crash.log."""
    try:
        if _state["crash"] is not None and os.path.dirname(os.path.abspath(_state["crash"].name)) == os.path.abspath(where):
            return
        f = open(where / "crash.log", "a", encoding="utf-8")
        f.write(f"\n--- {time.strftime('%Y-%m-%d %H:%M:%S')} pytts {_state.get('role')} pid {os.getpid()} ---\n")
        f.flush()
        faulthandler.enable(file=f, all_threads=True)
        if hasattr(faulthandler, "register") and os.name != "nt":
            import signal
            faulthandler.register(signal.SIGUSR1, file=f, all_threads=True, chain=False)
        old, _state["crash"] = _state["crash"], f
        if old is not None:
            old.close()
    except (OSError, ValueError, RuntimeError, AttributeError):
        pass


def _hooks() -> None:
    """Uncaught exceptions (main thread, other threads) are written to the log with their traceback."""
    sys._pytts_hooks = True  # type: ignore[attr-defined]
    before = sys.excepthook

    def hook(kind, value, tb):
        if not issubclass(kind, (KeyboardInterrupt, SystemExit, BrokenPipeError)):
            log.error("uncaught %s: %s", kind.__name__, value, exc_info=(kind, value, tb), extra={"file_only": True})
        before(kind, value, tb)
    sys.excepthook = hook
    if hasattr(threading, "excepthook"):
        tbefore = threading.excepthook

        def thook(args):
            if args.exc_type is not None and not issubclass(args.exc_type, SystemExit):
                log.error("uncaught in thread %s: %s", getattr(args.thread, "name", "?"), args.exc_value,
                          exc_info=(args.exc_type, args.exc_value, args.exc_traceback), extra={"file_only": True})
            tbefore(args)
        threading.excepthook = thook


def loop_errors(loop: Any) -> None:
    """asyncio's 'Task exception was never retrieved' and friends: into the log with their traceback."""
    def handler(lp, context):
        exc = context.get("exception")
        msg = context.get("message") or "asyncio error"
        if exc is not None and isinstance(exc, (ConnectionResetError, BrokenPipeError)):
            log.debug("%s: %s", msg, exc)
            return
        log.error("%s%s", msg, f": {exc!r}" if exc else "", exc_info=exc if exc else None)
    try:
        loop.set_exception_handler(handler)
    except Exception:
        pass


# --------------------------------------------------------------------------- #
# Hiding secrets in what's logged
# --------------------------------------------------------------------------- #
SECRET_WORDS = re.compile(r"(?i)(pass(word)?|token|secret|api[_-]?key|key|auth|bearer|cookie|session)")
_TOKENISH = re.compile(r"(?i)(token=|bearer\s+|api[_-]?key[=:]\s*|password[=:]\s*)([^\s&\"']+)")


def masked(text: str) -> str:
    """Tokens / keys / passwords in a line of text, hidden."""
    return _TOKENISH.sub(lambda m: m.group(1) + "***", text or "")


def command_line(cmd: List[str]) -> str:
    """A command for the log: values after --password / --token style flags hidden, paths kept."""
    import shlex
    out, hide = [], False
    for a in cmd:
        s = str(a)
        if hide:
            out.append("***")
            hide = False
            continue
        if s.startswith("-") and SECRET_WORDS.search(s.split("=", 1)[0]):
            if "=" in s:
                out.append(s.split("=", 1)[0] + "=***")
            else:
                out.append(s)
                hide = True
            continue
        out.append(masked(s))
    try:
        return shlex.join(out)
    except Exception:
        return " ".join(out)


def ran(cmd: List[str], seconds: float, code: Optional[int], err: str = "") -> None:
    """One line per command pytts ran (debug), and the end of its stderr when it failed."""
    if not log.isEnabledFor(logging.DEBUG) and code in (0, None):
        return
    line = f"ran ({seconds:.2f} s, exit {code}): {command_line(cmd)}"
    if code not in (0, None):
        tail = [l for l in (err or "").splitlines() if l.strip()][-6:]
        log.debug("%s%s", line, ("\n    " + "\n    ".join(tail)) if tail else "")
    else:
        log.debug("%s", line)


# --------------------------------------------------------------------------- #
# Reading them
# --------------------------------------------------------------------------- #
LINE_START = re.compile(r"^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2},\d{3} (\w+)\s")
RANK = {"DEBUG": 10, "INFO": 20, "WARNING": 30, "ERROR": 40, "CRITICAL": 50}


def files(cfg: Any = None, sub: str = "") -> List[Dict[str, Any]]:
    """The logs (sub='runs': one per watched run, newest first)."""
    where = folder(cfg) / sub if sub else folder(cfg)
    out = []
    if where.is_dir():
        for p in where.iterdir():
            if p.is_file() and (p.suffix == ".log" or re.search(r"\.log\.\d+$", p.name)):
                st = p.stat()
                out.append({"name": p.name, "size": st.st_size, "modified": st.st_mtime})
    if sub:
        return sorted(out, key=lambda f: -f["modified"])
    order = {r: i for i, r in enumerate(ROLES)}
    return sorted(out, key=lambda f: (order.get(f["name"].split(".")[0], 99), f["name"]))


def _safe_name(name: str, sub: str) -> Path:
    if sub not in ("", "runs") or not re.fullmatch(r"[\w.-]+", name or "") or ".." in name:
        raise ValueError("no such log")
    name = name if name.endswith(".log") or re.search(r"\.log\.\d+$", name) else name + ".log"
    return (folder() / sub / name) if sub else folder() / name


def path_of(name: str, sub: str = "", cfg: Any = None) -> Path:
    p = _safe_name(name, sub)
    if cfg is not None:
        p = folder(cfg) / sub / p.name if sub else folder(cfg) / p.name
    return p


def _tail_bytes(p: Path, limit: int) -> str:
    with open(p, "rb") as f:
        f.seek(0, os.SEEK_END)
        size = f.tell()
        f.seek(max(0, size - limit))
        data = f.read()
    text = data.decode("utf-8", errors="replace")
    if size > limit:
        text = text.split("\n", 1)[1] if "\n" in text else text
    return text


def read(name: str, lines: int = 500, level: str = "", grep: str = "", cfg: Any = None, sub: str = "") -> Dict[str, Any]:
    """The last `lines` entries of one log (an entry = its first line + any traceback under it), at `level` or
    above, containing `grep` (case ignored)."""
    p = path_of(name, sub, cfg)
    name = p.name
    if not p.is_file():
        return {"name": name, "entries": [], "size": 0, "matched": 0}
    text = _tail_bytes(p, 4 * 1024 * 1024)
    entries: List[Dict[str, Any]] = []
    for raw in text.splitlines():
        m = LINE_START.match(raw)
        if m or not entries:
            entries.append({"level": (m.group(1) if m else "INFO"), "text": raw})
        else:
            entries[-1]["text"] += "\n" + raw
    floor = RANK.get(level.upper(), 0) if level else 0
    g = grep.lower().strip()
    picked = [e for e in entries if RANK.get(e["level"], 20) >= floor and (not g or g in e["text"].lower())]
    return {"name": name, "entries": picked[-max(1, min(int(lines), 5000)):], "size": p.stat().st_size,
            "matched": len(picked)}


def about(cfg: Any = None) -> Dict[str, Any]:
    from . import __version__
    info: Dict[str, Any] = {"version": __version__, "python": sys.version.split()[0], "executable": sys.executable,
                            "platform": platform.platform(), "machine": platform.machine(), "pid": os.getpid(),
                            "log_level": level_name(), "logs": str(folder(cfg)), "time": time.strftime("%Y-%m-%d %H:%M:%S %z")}
    try:
        import sqlite3
        info["sqlite"] = sqlite3.sqlite_version
    except Exception:
        pass
    for mod in ("aiohttp", "aiosqlite", "torch", "numpy", "noise", "cryptography", "faster_whisper", "psutil"):
        try:
            m = __import__(mod)
            info[mod] = getattr(m, "__version__", "yes")
        except Exception:
            info[mod] = None
    return info


def bundle(cfg: Any = None, settings: Optional[Dict[str, Any]] = None, extra: Optional[Dict[str, Any]] = None) -> bytes:
    """One zip: every log (its last 2 MB), crash.log, and about.json - versions, platform, the settings with
    keys / tokens / passwords left out - to send when asking for help."""
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for sub, found in (("", files(cfg)), ("runs", files(cfg, "runs")[:10])):
            for f in found:
                try:
                    z.writestr(f"logs/{sub + '/' if sub else ''}{f['name']}",
                               masked(_tail_bytes(path_of(f["name"], sub, cfg), 2 * 1024 * 1024)))
                except (OSError, ValueError):
                    pass
        safe = {k: ("***" if SECRET_WORDS.search(k) and v not in ("", None, False, 0) else v)
                for k, v in (settings or {}).items()}
        z.writestr("about.json", json.dumps({**about(cfg), "settings": safe, **(extra or {})}, indent=2, default=str))
    return buf.getvalue()
