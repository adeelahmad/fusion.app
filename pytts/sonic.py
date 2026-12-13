"""Sonic, embedded: search that finds words however they're spelled, beside the catalogue's own word index.

Sonic (github.com/valeriansaliou/sonic) is a small search server written in Rust. It keeps the words of
objects and finds objects by their words - also by words spelled a little differently or cut short (thik
finds theek, budjet budget, lahor Lahore), which a Roman Urdu transcript, where every word has several
spellings, needs. pytts runs its own: installed by pytts (Homebrew's build on a Mac, the official build on
Linux x86_64, else built with cargo), started with the API on 127.0.0.1 with a password of its own, its index
in <catalogue>.sonic/ beside the catalogue, stopped with the API and started again if it stops. It's kept in
step with the catalogue: every transcript line (with its translation) is an object in the "lines" bucket, and
the rest of a recording (name, title, description, notes, fields, chapters, AI notes) one in "recs". Search
asks it for each word and adds what it finds to what the catalogue's own index finds (the exact words and
their beginnings); the lines found are shown with the spellings that matched marked.

For very large catalogues the indexing is incremental and cheap when nothing changed: it looks only when the
catalogue's revision moved (and every 10 minutes regardless), compares a stamp per recording, pushes a
recording's lines in pipelined batches (one round trip per 128 commands), and leaves out copies of a recording
(their lines are the original's: a word found in the original finds its copies). Its index is a cache:
deleted, it's built again from the catalogue.

The protocol (Sonic Channel, PROTOCOL.md): a line per command over TCP, CRLF replies. START <mode> <password>
-> STARTED <mode> protocol(1) buffer(20000); QUERY / SUGGEST answer PENDING <marker>, then EVENT QUERY|SUGGEST
<marker> <objects or words>; PUSH -> OK; FLUSHO / COUNTB -> RESULT <n>; ERR <reason>. Text goes in double
quotes; pytts sends it without quotes, backslashes or control characters (a line ends a command)."""

import asyncio
import hashlib
import json
import os
import platform
import re
import secrets
import shutil
import socket
import sqlite3
import subprocess
import time
from pathlib import Path
from typing import Any, Callable, Dict, Iterable, List, Optional, Sequence, Tuple

from . import settings as S
from .logs import log

VERSION = "1.10.2"                     # the Sonic pytts installs (older and newer ones work too)
RELEASES = {  # official builds pytts fetches (SHA256 checked); elsewhere: Homebrew, else cargo
    ("Linux", "x86_64"): ("v1.10.2-x86_64-gnu.tar.gz",
                          "a9f19d4e1e3b6109a216d22856612198a23ef26efadd46ca2b4f98cf372abd7b"),
}
RELEASE_URL = "https://github.com/valeriansaliou/sonic/releases/download/v{version}/{name}"
GLIBC = (2, 34)                        # what the official Linux build needs
COLLECTION = "pytts"
LINES, RECS = "lines", "recs"
LAYOUT = "1"                           # what's pushed, and how: a new layout is pushed again from scratch
PAGE = 100                             # QUERY's LIMIT maximum
WINDOW = 128                           # ingest commands sent before their answers are read
LOOK_EVERY = 30.0                      # seconds between looks at the catalogue's revision
FULL_EVERY = 600.0                     # a full look at every recording's stamp at least this often
ALTERNATES = 12                        # words like a query word Sonic tries (its default, 4, is too few here)

Log = Callable[[str], None]


class SonicError(RuntimeError):
    pass


class Missing(SonicError):
    """No Sonic here (install it: pytts sonic install, or System > Search engine > Install)."""


# --------------------------------------------------------------------------- #
# Where things are
# --------------------------------------------------------------------------- #
def folder(cfg: Any) -> Path:
    """Sonic's index, config and state: <catalogue>.sonic beside the catalogue (it's that catalogue's)."""
    db = Path(getattr(cfg, "db", "") or S.DEFAULT_DB).expanduser()
    return db.with_name(db.stem + ".sonic")


def _candidates(cfg: Any) -> List[str]:
    out = [getattr(cfg, "sonic_bin", "") or "", os.environ.get("PYTTS_SONIC", ""), str(S.HOME / "bin" / "sonic"),
           shutil.which("sonic") or ""]
    out += ["/opt/homebrew/bin/sonic", "/usr/local/bin/sonic", "/home/linuxbrew/.linuxbrew/bin/sonic", "/usr/bin/sonic"]
    return [c for c in dict.fromkeys(out) if c]


def exe(cfg: Any) -> str:
    """The Sonic server to run: the sonic_bin setting, PYTTS_SONIC, pytts's own (~/.config/pytts/bin), on PATH,
    Homebrew's, the Debian package's. '' when there's none."""
    for c in _candidates(cfg):
        p = Path(c).expanduser()
        if p.is_file() and os.access(p, os.X_OK):
            return str(p)
    return ""


def version_of(path: str) -> Optional[str]:
    """'1.10.2' from `sonic --version` (None: not a Sonic, or it won't run here)."""
    try:
        out = subprocess.run([path, "--version"], capture_output=True, text=True, timeout=15)
    except (OSError, subprocess.SubprocessError):
        return None
    m = re.search(r"\b(\d+\.\d+\.\d+)\b", (out.stdout or "") + " " + (out.stderr or ""))
    return m.group(1) if m and out.returncode == 0 else None


def _ver(v: Optional[str]) -> Tuple[int, ...]:
    try:
        return tuple(int(x) for x in (v or "0").split(".")[:3])
    except ValueError:
        return (0,)


# --------------------------------------------------------------------------- #
# Installing
# --------------------------------------------------------------------------- #
def _run(cmd: List[str], log: Log, timeout: float) -> int:
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace")
    end = time.time() + timeout
    assert p.stdout is not None
    for line in p.stdout:
        line = line.rstrip()
        if line:
            log(line[-300:])
        if time.time() > end:
            p.kill()
            raise SonicError(f"{Path(cmd[0]).name} took over {timeout / 60:.0f} minutes; stopped")
    return p.wait()


def _brew() -> str:
    for c in (shutil.which("brew") or "", "/opt/homebrew/bin/brew", "/usr/local/bin/brew",
              "/home/linuxbrew/.linuxbrew/bin/brew"):
        if c and Path(c).is_file():
            return c
    return ""


def _cargo() -> str:
    for c in (shutil.which("cargo") or "", str(Path.home() / ".cargo" / "bin" / "cargo")):
        if c and Path(c).is_file():
            return c
    return ""


def _glibc() -> Tuple[int, ...]:
    lib, ver = platform.libc_ver()
    return _ver(ver) if lib == "glibc" else (0,)


def fetch_release(name: str, sha256: str, log: Log, get: Optional[Callable[[str], bytes]] = None) -> str:
    """The official build into ~/.config/pytts/bin/sonic, its SHA256 checked against the one pytts carries."""
    import io
    import tarfile
    if get is None:
        import urllib.request
        from .provision import ssl_context
        ctx = ssl_context()

        def get(url: str) -> bytes:
            with urllib.request.urlopen(url, timeout=300, context=ctx) as r:
                return r.read()
    url = RELEASE_URL.format(version=VERSION, name=name)
    log(f"fetching Sonic {VERSION} ({name})")
    blob = get(url)
    if hashlib.sha256(blob).hexdigest() != sha256:
        raise SonicError(f"{name}: its checksum isn't the one pytts expects; not installed")
    with tarfile.open(fileobj=io.BytesIO(blob), mode="r:gz") as t:
        member = next((m for m in t.getmembers() if m.isfile() and m.name.rsplit("/", 1)[-1] == "sonic"), None)
        if member is None:
            raise SonicError(f"{name}: no sonic in it")
        data = t.extractfile(member).read()  # type: ignore[union-attr]
    dest = S.HOME / "bin" / "sonic"
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_suffix(".part")
    tmp.write_bytes(data)
    tmp.chmod(0o755)
    os.replace(tmp, dest)
    return str(dest)


def install(cfg: Any, log: Log = print) -> str:
    """Sonic for this machine, unless there's one: Homebrew's build (a Mac, or Linux with Homebrew), the official
    build (Linux x86_64 with glibc 2.34+), else built with cargo (Rust; a few minutes). Returns its path."""
    found = exe(cfg)
    if found and version_of(found):
        log(f"Sonic {version_of(found)} is here: {found}")
        return found
    system, machine = platform.system(), platform.machine().lower()
    machine = {"amd64": "x86_64", "arm64": "aarch64"}.get(machine, machine)
    tried: List[str] = []
    brew = _brew()
    if brew and (system == "Darwin" or not RELEASES.get((system, machine))):
        log("installing Sonic with Homebrew (brew install sonic)")
        if _run([brew, "install", "sonic"], log, 3600) == 0 and exe(cfg):
            return exe(cfg)
        tried.append("Homebrew")
    rel = RELEASES.get((system, machine))
    if rel and _glibc() >= GLIBC:
        try:
            path = fetch_release(rel[0], rel[1], log)
            if version_of(path):
                return path
            tried.append("the official build (it doesn't run here)")
        except Exception as e:
            log(f"the official build: {type(e).__name__}: {e}")
            tried.append("the official build")
    cargo = _cargo()
    if cargo:
        root = S.HOME / "tools" / "sonic"
        log(f"building Sonic {VERSION} with cargo (a few minutes; needs clang)")
        rc = _run([cargo, "install", "sonic-server", "--version", VERSION, "--locked", "--root", str(root)], log,
                  7200)
        built = root / "bin" / "sonic"
        if rc == 0 and built.is_file():
            dest = S.HOME / "bin" / "sonic"
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(built, dest)
            return str(dest)
        tried.append("cargo")
    how = ("install Homebrew (https://brew.sh), then press Install again - or: brew install sonic"
           if system == "Darwin" else
           "install Rust (curl https://sh.rustup.rs -sSf | sh) and clang, then press Install again")
    raise SonicError(f"couldn't install Sonic ({', '.join(tried) or 'nothing to install it with'}): {how}")


# --------------------------------------------------------------------------- #
# Text
# --------------------------------------------------------------------------- #
_UNSAFE = re.compile(r'["\\\x00-\x1f\x7f]+')


def clean(text: Optional[str]) -> str:
    """Text Sonic takes inside its quotes as it is: no quotes, backslashes or control characters (a newline would
    end the command), single spaces."""
    return " ".join(_UNSAFE.sub(" ", text or "").split())


def chunks(text: str, room: int) -> List[str]:
    """Text in pieces of at most `room` bytes, cut between words (a command must fit Sonic's buffer)."""
    out: List[str] = []
    cur: List[str] = []
    size = 0
    for w in text.split():
        b = len(w.encode("utf-8"))
        if b > room:  # (a "word" longer than the buffer: cut)
            w = w.encode("utf-8")[:room].decode("utf-8", "ignore")
            b = len(w.encode("utf-8"))
        if cur and size + 1 + b > room:
            out.append(" ".join(cur))
            cur, size = [], 0
        cur.append(w)
        size += b + (1 if size else 0)
    if cur:
        out.append(" ".join(cur))
    return out


def words_of(text: str) -> List[str]:
    return re.findall(r"[^\W_]+(?:['’][^\W_]+)*", (text or "").lower())


def _typos(n: int) -> int:
    """Sonic's typo_factor_word_lengths [4, 7, 10]: 1 typo from 4 letters, 2 from 7, 3 from 10."""
    return sum(1 for k in (4, 7, 10) if n >= k)


def distance(a: str, b: str, limit: int) -> int:
    """Levenshtein distance, given up past `limit` (then limit + 1)."""
    if abs(len(a) - len(b)) > limit:
        return limit + 1
    prev = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        cur = [i] + [0] * len(b)
        best = cur[0]
        for j, cb in enumerate(b, 1):
            cur[j] = min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (ca != cb))
            best = min(best, cur[j])
        if best > limit:
            return limit + 1
        prev = cur
    return prev[-1]


def like(word: str, token: str) -> bool:
    """A token Sonic would take for this word: the word itself, a word it begins, or within its typos."""
    w, t = word.lower(), token.lower()
    if t == w or (len(w) >= 2 and t.startswith(w)):
        return True
    k = _typos(len(w))
    return k > 0 and distance(w, t, k) <= k


# --------------------------------------------------------------------------- #
# Sonic Channel
# --------------------------------------------------------------------------- #
class Channel:
    """One connection to Sonic in one mode (search, ingest, control), one command at a time. Reconnects when the
    connection went (Sonic closes idle ones after tcp_timeout, or it restarted)."""

    def __init__(self, host: str, port: int, password: str, mode: str, timeout: float = 30.0):
        self.host, self.port, self.password, self.mode, self.timeout = host, port, password, mode, timeout
        self.reader: Optional[asyncio.StreamReader] = None
        self.writer: Optional[asyncio.StreamWriter] = None
        self.buffer = 20000
        self.server = ""
        self.lock = asyncio.Lock()

    async def _line(self) -> str:
        assert self.reader is not None
        raw = await asyncio.wait_for(self.reader.readline(), self.timeout)
        if not raw:
            raise ConnectionError("Sonic closed the connection")
        return raw.decode("utf-8", "replace").rstrip("\r\n")

    async def open(self) -> None:
        self.reader, self.writer = await asyncio.wait_for(asyncio.open_connection(self.host, self.port), 10)
        banner = await self._line()
        if not banner.startswith("CONNECTED"):
            raise SonicError(f"not Sonic at {self.host}:{self.port}: {banner[:80]}")
        self.server = banner[len("CONNECTED"):].strip(" <>")
        self.writer.write(f"START {self.mode} {self.password}\n".encode())
        await self.writer.drain()
        line = await self._line()
        if not line.startswith("STARTED"):
            await self.close()
            raise SonicError(f"Sonic wouldn't start a {self.mode} channel: {line}")
        m = re.search(r"buffer\((\d+)\)", line)
        if m:
            self.buffer = int(m.group(1))

    async def close(self) -> None:
        w, self.reader, self.writer = self.writer, None, None
        if w is not None:
            try:
                w.close()
                await asyncio.wait_for(w.wait_closed(), 2)
            except Exception:
                pass

    async def _ask(self, line: str, pending: bool) -> str:
        if self.writer is None:
            await self.open()
        assert self.writer is not None
        self.writer.write(line.encode("utf-8") + b"\n")
        await self.writer.drain()
        reply = await self._line()
        if reply.startswith("ERR"):
            raise SonicError(reply[3:].strip())
        if reply.startswith("ENDED"):
            await self.close()
            raise ConnectionError(reply)
        if not pending:
            return reply
        if not reply.startswith("PENDING"):
            raise SonicError(f"expected PENDING, got {reply[:80]}")
        marker = reply.split()[1] if len(reply.split()) > 1 else ""
        while True:
            ev = await self._line()
            parts = ev.split(" ", 3)
            if parts[0] == "EVENT" and len(parts) >= 3 and parts[2] == marker:
                return parts[3].strip() if len(parts) > 3 else ""
            if ev.startswith("ERR"):
                raise SonicError(ev[3:].strip())

    async def call(self, line: str, pending: bool = False) -> str:
        """Send a command and return its answer (a QUERY / SUGGEST: its event's payload)."""
        async with self.lock:
            for attempt in (0, 1):
                try:
                    return await self._ask(line, pending)
                except (ConnectionError, OSError, asyncio.IncompleteReadError, asyncio.TimeoutError) as e:
                    await self.close()
                    if attempt:
                        raise SonicError(f"Sonic didn't answer ({type(e).__name__}: {e})") from None
            raise SonicError("unreachable")

    async def many(self, lines: Sequence[str]) -> List[str]:
        """Ingest commands, WINDOW at a time before their answers (in order) are read. An ERR is returned, not
        raised (the rest still go)."""
        out: List[str] = []
        async with self.lock:
            for i in range(0, len(lines), WINDOW):
                batch = lines[i:i + WINDOW]
                for attempt in (0, 1):
                    try:
                        if self.writer is None:
                            await self.open()
                        assert self.writer is not None
                        self.writer.write(b"".join(l.encode("utf-8") + b"\n" for l in batch))
                        await self.writer.drain()
                        got = [await self._line() for _ in batch]
                        break
                    except (ConnectionError, OSError, asyncio.IncompleteReadError, asyncio.TimeoutError) as e:
                        await self.close()
                        if attempt:
                            raise SonicError(f"Sonic didn't answer ({type(e).__name__}: {e})") from None
                out += got
        return out


# --------------------------------------------------------------------------- #
# The engine: Sonic running, kept in step, asked
# --------------------------------------------------------------------------- #
STATE = """
CREATE TABLE IF NOT EXISTS docs (media_id INTEGER PRIMARY KEY, stamp TEXT NOT NULL, lines INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);
"""
SCAN = ("SELECT m.id, m.name, COALESCE(r.updated, 0) AS u, COALESCE(r.edited, 0) AS e, COALESCE(m.extra_at, 0) AS x, "
        "COALESCE(m.updated, 0) AS mu, r.reused_from AS reused, "
        "(SELECT COALESCE(MAX(s.idx) + 1, 0) FROM segments s WHERE s.media_id = m.id) AS lines "
        "FROM media m LEFT JOIN results r ON r.media_id = m.id ORDER BY m.dated DESC, m.id DESC")

ACTIVE: Optional["Engine"] = None      # the engine this process searches with (the API's), when it's ready


def active() -> Optional["Engine"]:
    e = ACTIVE
    return e if e is not None and e.ready else None


class Engine:
    """pytts's Sonic: started, watched, stopped; kept in step with the catalogue; asked for words."""

    def __init__(self, cfg: Any, store: Any, note: Log = lambda m: None,
                 paused: Callable[[], bool] = lambda: False):
        self.cfg, self.store, self.note, self.paused = cfg, store, note, paused
        self.dir = folder(cfg)
        self.proc: Optional[asyncio.subprocess.Process] = None
        self.task: Optional[asyncio.Task] = None
        self.sync_task: Optional[asyncio.Task] = None
        self.search_ch: Optional[Channel] = None
        self.ingest_ch: Optional[Channel] = None
        self.control_ch: Optional[Channel] = None
        self.state = "off"                  # off | missing | starting | running | failed | stopped
        self.error = ""
        self.version = ""
        self.path = ""
        self.port = 0
        self.password = ""
        self.ready = False                  # running, and the catalogue indexed at least once
        self.progress: Dict[str, Any] = {}  # {done, total, doing} while indexing
        self.last_sync: Dict[str, Any] = {}
        self.wake = asyncio.Event()
        self.stopping = False
        self.restarts = 0
        self.seen_rev: Optional[str] = None
        self.full_at = 0.0
        self.cache: Dict[Tuple[str, str], Tuple[float, Any]] = {}
        self._state_db: Optional[sqlite3.Connection] = None
        self.syncing = asyncio.Lock()       # a sync, or a backup (what Sonic holds and what state.db says, as one)

    # ------------------------------------------------------------------ the process
    def start(self) -> None:
        if self.task is None or self.task.done():
            self.stopping = False
            self.task = asyncio.ensure_future(self._keep())

    async def stop(self) -> None:
        global ACTIVE
        self.stopping = True
        self.ready = False
        if ACTIVE is self:
            ACTIVE = None
        for t in (self.sync_task, self.task):
            if t is not None and not t.done():
                t.cancel()
                try:
                    await t
                except (asyncio.CancelledError, Exception):
                    pass
        await self._shut()
        if self._state_db is not None:
            self._state_db.close()
            self._state_db = None
        if self.state not in ("missing", "failed"):
            self.state = "stopped"

    async def _shut(self) -> None:
        for ch in (self.search_ch, self.ingest_ch, self.control_ch):
            if ch is not None:
                await ch.close()
        self.search_ch = self.ingest_ch = self.control_ch = None
        p, self.proc = self.proc, None
        if p is not None and p.returncode is None:
            try:
                p.terminate()  # Sonic flushes its store and consolidates on SIGTERM
                await asyncio.wait_for(p.wait(), 30)
            except asyncio.TimeoutError:
                p.kill()
                await p.wait()
            except ProcessLookupError:
                pass
        try:
            (self.dir / "sonic.pid").unlink()
        except OSError:
            pass

    async def _keep(self) -> None:
        """Sonic running for as long as pytts is: started, and started again when it stops (waiting longer each
        time it does it again soon)."""
        global ACTIVE
        wait = 2.0
        while not self.stopping:
            started = time.time()
            try:
                await self._launch()
            except Missing as e:
                self.state, self.error = "missing", str(e)
                return
            except Exception as e:
                self.state, self.error = "failed", f"{type(e).__name__}: {e}"
                log.warning("sonic: couldn't start: %s", self.error)
                await self._shut()
                await asyncio.sleep(wait)
                wait = min(wait * 2, 300.0)
                continue
            self.state, self.error = "running", ""
            ACTIVE = self
            await self._take_restored()
            self.sync_task = asyncio.ensure_future(self._sync_loop())
            assert self.proc is not None
            rc = await self.proc.wait()
            self.ready = False
            if self.sync_task is not None:
                self.sync_task.cancel()
            if self.stopping:
                return
            self.restarts += 1
            self.state, self.error = "failed", f"Sonic stopped (exit {rc}): {self.log_tail(3)}"
            log.warning("sonic: %s", self.error)
            await self._shut()
            wait = 2.0 if time.time() - started > 600 else min(wait * 2, 300.0)
            await asyncio.sleep(wait)

    def config_text(self, port: int, password: str, version: Optional[str]) -> str:
        kv, fst = self.dir / "store" / "kv", self.dir / "store" / "fst"
        search = ("query_limit_default = 10\nquery_limit_maximum = 100\n"
                  f"query_alternates_try = {ALTERNATES}\nsuggest_limit_default = 5\nsuggest_limit_maximum = 20\n"
                  "list_limit_default = 100\nlist_limit_maximum = 500\n")
        new = _ver(version) >= (1, 8, 0)
        return ("# written by pytts each time it starts Sonic: changes here don't last\n"
                '[server]\nlog_level = "warn"\n\n'
                f'[channel]\ninet = "127.0.0.1:{port}"\ntcp_timeout = 300\nauth_password = "{password}"\n\n'
                + ("" if new else "[channel.search]\n" + search + "\n")
                + ("[search]\n" + search + "\n" if new else "")
                + f"[store.kv]\npath = {json.dumps(str(kv) + os.sep)}\nretain_word_objects = 1000\n\n"
                + f"[store.fst]\npath = {json.dumps(str(fst) + os.sep)}\n")

    def _stale(self) -> None:
        """A Sonic left running on this index by a pytts that stopped without stopping it: stopped (it holds the
        index's lock)."""
        pid_file = self.dir / "sonic.pid"
        try:
            pid = int(pid_file.read_text().strip())
        except (OSError, ValueError):
            return
        try:
            import psutil
            p = psutil.Process(pid)
            if str(self.dir / "sonic.cfg") in " ".join(p.cmdline()):
                p.terminate()
                try:
                    p.wait(20)
                except psutil.TimeoutExpired:
                    p.kill()
        except Exception:
            pass
        try:
            pid_file.unlink()
        except OSError:
            pass

    async def _launch(self) -> None:
        from . import logs as L
        path = exe(self.cfg)
        if not path:
            raise Missing("no Sonic on this machine yet (System > Search engine > Install, or pytts sonic install)")
        version = await asyncio.to_thread(version_of, path)
        if not version:
            raise SonicError(f"{path} doesn't run here (sonic --version failed)")
        self.path, self.version = path, version
        self.state = "starting"
        self.dir.mkdir(parents=True, exist_ok=True)
        await asyncio.to_thread(self._stale)
        port = int(getattr(self.cfg, "sonic_port", 0) or 0) or _free_port()
        password = secrets.token_urlsafe(24)
        cfg_file = self.dir / "sonic.cfg"
        cfg_file.write_text(self.config_text(port, password, version))
        os.chmod(cfg_file, 0o600)
        L.folder(self.cfg).mkdir(parents=True, exist_ok=True)
        out = open(L.folder(self.cfg) / "sonic.log", "ab")
        try:
            self.proc = await asyncio.create_subprocess_exec(path, "-c", str(cfg_file), cwd=str(self.dir),
                                                             stdin=subprocess.DEVNULL, stdout=out, stderr=out)
        finally:
            out.close()
        (self.dir / "sonic.pid").write_text(str(self.proc.pid))
        self.port, self.password = port, password
        end = time.time() + 30
        while True:
            if self.proc.returncode is not None:
                raise SonicError(f"Sonic stopped as it started (exit {self.proc.returncode}): {self.log_tail(3)}")
            try:
                ch = Channel("127.0.0.1", port, password, "search")
                await ch.open()
                self.search_ch = ch
                break
            except (OSError, asyncio.TimeoutError, ConnectionError, SonicError):
                if time.time() > end:
                    raise SonicError(f"Sonic didn't answer on port {port} within 30 s: {self.log_tail(3)}")
                await asyncio.sleep(0.2)
        self.ingest_ch = Channel("127.0.0.1", port, password, "ingest", timeout=120)
        self.control_ch = Channel("127.0.0.1", port, password, "control", timeout=300)
        log.info("sonic: %s running on 127.0.0.1:%s (%s)", version, port, path)

    def log_tail(self, n: int = 5) -> str:
        from . import logs as L
        try:
            with open(L.folder(self.cfg) / "sonic.log", "rb") as f:
                f.seek(0, 2)
                f.seek(max(0, f.tell() - 4000))
                lines = [l.strip() for l in f.read().decode("utf-8", "replace").splitlines() if l.strip()]
            return " | ".join(lines[-n:]) or "(nothing in sonic.log)"
        except OSError:
            return "(no sonic.log)"

    # ------------------------------------------------------------------ keeping in step
    def _db(self) -> sqlite3.Connection:
        if self._state_db is None:
            self.dir.mkdir(parents=True, exist_ok=True)
            con = sqlite3.connect(str(self.dir / "state.db"), timeout=30, check_same_thread=False)
            con.executescript(STATE)
            self._state_db = con
        return self._state_db

    def _meta(self, key: str) -> Optional[str]:
        row = self._db().execute("SELECT value FROM meta WHERE key = ?", (key,)).fetchone()
        return row[0] if row else None

    def _set_meta(self, key: str, value: str) -> None:
        db = self._db()
        db.execute("INSERT INTO meta(key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                   (key, value))
        db.commit()

    def poke(self) -> None:
        """Something changed (an edit, a run): look now rather than at the next turn."""
        self.full_at = 0.0
        self.wake.set()

    async def _sync_loop(self) -> None:
        while not self.stopping:
            try:
                if not self.paused():
                    async with self.syncing:
                        await self.sync()
            except asyncio.CancelledError:
                raise
            except Exception as e:  # Sonic restarting, the catalogue busy: the next turn tries again
                self.last_sync = {"at": time.time(), "error": f"{type(e).__name__}: {e}"}
                log.info("sonic: indexing: %s", self.last_sync["error"])
            self.wake.clear()
            try:
                await asyncio.wait_for(self.wake.wait(), LOOK_EVERY)
            except asyncio.TimeoutError:
                pass

    async def backup(self, dest: Path) -> None:
        """Its index as Sonic backs it up (dest/kv, dest/fst), and what it holds (dest/state.db), at one moment:
        no sync in between (a snapshot, offsite.py)."""
        import tempfile
        if self.state != "running" or self.control_ch is None:
            raise SonicError("Sonic isn't running")
        async with self.syncing:
            # Sonic reads the path up to the first space: one without, then moved where it's wanted
            target = dest if not re.search(r"\s", str(dest)) else Path(tempfile.mkdtemp(prefix="pytts-sonic-")) / "b"
            target.parent.mkdir(parents=True, exist_ok=True)
            answer = await self.control_ch.call(f"TRIGGER backup {target}")
            if not answer.startswith("OK"):
                raise SonicError(f"Sonic's backup: {answer}")
            if target != dest:
                shutil.move(str(target), str(dest))
                shutil.rmtree(target.parent, ignore_errors=True)
            con = sqlite3.connect(str(dest / "state.db"))
            try:
                self._db().backup(con)
            finally:
                con.close()

    async def _take_restored(self) -> None:
        """An index put here by `pytts store restore` (<folder>/restore): Sonic takes it in before the first sync.
        If it won't, the catalogue is indexed again."""
        held = self.dir / "restore"
        if not held.is_dir() or self.control_ch is None:
            return
        import tempfile
        spare = None
        try:
            src = held
            if re.search(r"\s", str(held)):  # Sonic reads the path up to the first space
                spare = Path(tempfile.mkdtemp(prefix="pytts-sonic-"))
                src = spare / "r"
                shutil.copytree(held, src)
            answer = await self.control_ch.call(f"TRIGGER restore {src}")
            if not answer.startswith("OK"):
                raise SonicError(answer)
            self._set_meta("catalogue", str(Path(self.store.path).resolve()))  # the restored catalogue's, now here
            log.info("sonic: took in the restored index")
        except Exception as e:
            log.warning("sonic: couldn't take in the restored index (%s): indexing the catalogue again", e)
            db = self._db()
            db.execute("DELETE FROM docs")
            db.execute("DELETE FROM meta")
            db.commit()
        finally:
            if spare is not None:
                shutil.rmtree(spare, ignore_errors=True)
        shutil.rmtree(held, ignore_errors=True)

    async def reindex(self) -> None:
        """Everything again from the catalogue (Sonic's collection emptied first)."""
        assert self.ingest_ch is not None
        await self.ingest_ch.call(f"FLUSHC {COLLECTION}")
        db = self._db()
        db.execute("DELETE FROM docs")
        db.execute("DELETE FROM meta")
        db.commit()
        self.ready = False
        self.cache.clear()
        self.poke()

    async def sync(self) -> int:
        """Push what changed in the catalogue since the last look; take out what's gone. Returns recordings
        pushed or taken out."""
        if self.ingest_ch is None:
            return 0
        catalogue = str(Path(self.store.path).resolve())
        if self._meta("layout") != LAYOUT or self._meta("catalogue") != catalogue:
            if self._meta("layout") is not None or self._meta("catalogue") is not None:
                log.info("sonic: the index was another catalogue's or another layout: indexing again")
            await self.ingest_ch.call(f"FLUSHC {COLLECTION}")
            db = self._db()
            db.execute("DELETE FROM docs")
            db.commit()
            self._set_meta("layout", LAYOUT)
            self._set_meta("catalogue", catalogue)
            self._set_meta("complete", "")
        side = await self.store.side()
        rev_row = await side._one("SELECT value FROM meta WHERE key = 'revision'")
        rev = rev_row["value"] if rev_row else None
        if (rev is not None and rev == self.seen_rev and time.time() - self.full_at < FULL_EVERY
                and self._meta("complete")):
            self.ready = True
            return 0
        rows = await side._all(SCAN)
        have = {mid: (stamp, n) for mid, stamp, n in self._db().execute("SELECT media_id, stamp, lines FROM docs")}
        here = set()
        todo = []
        for r in rows:
            if r["reused"]:  # a copy: its lines are its original's (found through it)
                continue
            here.add(r["id"])
            stamp = f"{r['u']}|{r['e']}|{r['x']}|{r['mu']}|{r['lines']}"
            if have.get(r["id"], ("", 0))[0] != stamp:
                todo.append((r, stamp))
        gone = [mid for mid in have if mid not in here]
        total = len(todo) + len(gone)
        done = 0
        start = time.time()
        if total:
            self.progress = {"done": 0, "total": total, "doing": ""}
        try:
            for mid in gone:
                await self._take_out(mid, have[mid][1])
                done += 1
                self.progress = {"done": done, "total": total, "doing": ""}
            for r, stamp in todo:
                while self.paused() and not self.stopping:
                    await asyncio.sleep(2)
                self.progress = {"done": done, "total": total, "doing": r["name"]}
                n = await self._push(side, r["id"], have.get(r["id"], ("", 0))[1])
                db = self._db()
                db.execute("INSERT INTO docs(media_id, stamp, lines) VALUES (?, ?, ?) ON CONFLICT(media_id) DO UPDATE "
                           "SET stamp = excluded.stamp, lines = excluded.lines", (r["id"], stamp, n))
                done += 1
                if done % 20 == 0:
                    db.commit()
            self._db().commit()
        finally:
            self.progress = {}
        if total:
            self.cache.clear()
            try:
                assert self.control_ch is not None
                await self.control_ch.call("TRIGGER consolidate")  # new words found by spelling and suggested now
            except SonicError as e:
                log.info("sonic: consolidate: %s", e)
        self.seen_rev = rev
        self.full_at = time.time()
        self._set_meta("complete", "1")
        self.ready = True
        self.last_sync = {"at": time.time(), "pushed": len(todo), "removed": len(gone),
                          "seconds": round(time.time() - start, 2)}
        if total:
            log.info("sonic: indexed %d recording(s), took out %d (%.1f s)", len(todo), len(gone), time.time() - start)
        return total

    async def _take_out(self, mid: int, lines: int) -> None:
        assert self.ingest_ch is not None
        cmds = [f"FLUSHO {COLLECTION} {LINES} {mid}:{i}" for i in range(lines)] + [f"FLUSHO {COLLECTION} {RECS} {mid}"]
        await self.ingest_ch.many(cmds)
        db = self._db()
        db.execute("DELETE FROM docs WHERE media_id = ?", (mid,))

    async def _push(self, side: Any, mid: int, old_lines: int) -> int:
        """One recording's lines and details, pushed again (what was there first taken out). Returns its lines."""
        from . import metadata as MD
        ch = self.ingest_ch
        assert ch is not None
        cmds: List[str] = []
        if old_lines:
            cmds += [f"FLUSHO {COLLECTION} {LINES} {mid}:{i}" for i in range(old_lines)]
        cmds.append(f"FLUSHO {COLLECTION} {RECS} {mid}")
        n = 0
        room = max(500, ch.buffer - 200)
        for r in await side._all("SELECT idx, text, translation FROM segments WHERE media_id = ? ORDER BY idx", (mid,)):
            n = max(n, int(r["idx"]) + 1)
            text = clean(f"{r['text'] or ''} {r['translation'] or ''}")
            for part in chunks(text, room):
                cmds.append(f'PUSH {COLLECTION} {LINES} {mid}:{r["idx"]} "{part}" LANG(none)')
        try:
            docs = await MD._docs_for(side, mid)
        except Exception:
            docs = []
        details = clean(" ".join(t for kind, _, _, t in docs if kind != "version"))
        for part in chunks(details, room):
            cmds.append(f'PUSH {COLLECTION} {RECS} {mid} "{part}" LANG(none)')
        answers = await ch.many(cmds)
        bad = [a for a in answers if a.startswith("ERR")]
        if bad:
            log.info("sonic: %d command(s) refused for #%d: %s", len(bad), mid, bad[0][:120])
        return n

    # ------------------------------------------------------------------ asking
    async def _query(self, bucket: str, word: str, most: int) -> List[str]:
        assert self.search_ch is not None
        out: List[str] = []
        for off in range(0, most, PAGE):
            got = (await self.search_ch.call(f'QUERY {COLLECTION} {bucket} "{word}" LIMIT({min(PAGE, most - off)}) '
                                             f'OFFSET({off}) LANG(none)', pending=True)).split()
            out += got
            if len(got) < min(PAGE, most - off):
                break
        return out

    async def find(self, word: str, most: int = 1000) -> Tuple[Dict[int, List[int]], List[int]]:
        """The lines with this word or one like it - {recording: [line, ...]}, best first - and the recordings whose
        details have it. Copies of a recording come with it (their lines are its lines)."""
        w = clean(word).lower()
        if not w or not self.ready or self.search_ch is None:
            return {}, []
        key = ("find", f"{w}|{most}")
        hit = self.cache.get(key)
        if hit and time.time() - hit[0] < 60:
            return hit[1]
        lines: Dict[int, List[int]] = {}
        for obj in await self._query(LINES, w, most):
            mid, _, idx = obj.partition(":")
            if mid.isdigit() and idx.isdigit():
                lines.setdefault(int(mid), []).append(int(idx))
        recs = [int(o) for o in await self._query(RECS, w, 200) if o.isdigit()]
        ids = list(dict.fromkeys(list(lines) + recs))
        if ids:
            copies = await self.store._all(
                "SELECT media_id, reused_from FROM results WHERE reused_from IN (SELECT value FROM json_each(?))",
                (json.dumps(ids),))
            for c in copies:
                src = c["reused_from"]
                if src in lines and c["media_id"] not in lines:
                    lines[c["media_id"]] = list(lines[src])
                if src in recs and c["media_id"] not in recs:
                    recs.append(c["media_id"])
        out = (lines, recs)
        if len(self.cache) > 500:
            self.cache.clear()
        self.cache[key] = (time.time(), out)
        return out

    async def suggest(self, word: str, limit: int = 8) -> List[str]:
        """Words in the transcripts that begin like this one (as you type)."""
        w = clean(word).lower()
        if not w or not self.ready or self.search_ch is None:
            return []
        got = await self.search_ch.call(f'SUGGEST {COLLECTION} {LINES} "{w}" LIMIT({max(1, min(20, limit))})',
                                        pending=True)
        return [x for x in got.split() if x][:limit]

    async def counts(self) -> Dict[str, Optional[int]]:
        out: Dict[str, Optional[int]] = {}
        if self.ingest_ch is None:
            return out
        for bucket in (LINES, RECS):
            try:
                try:
                    r = await self.ingest_ch.call(f"COUNTB {COLLECTION} {bucket}")
                except SonicError:  # (before 1.10: COUNT)
                    r = await self.ingest_ch.call(f"COUNT {COLLECTION} {bucket}")
                out[bucket] = int(r.split()[-1]) if r.startswith("RESULT") else None
            except (SonicError, ValueError):
                out[bucket] = None
        return out

    async def status(self) -> Dict[str, Any]:
        indexed = 0
        try:
            indexed = self._db().execute("SELECT COUNT(*) FROM docs").fetchone()[0]
        except sqlite3.Error:
            pass
        out = {"state": self.state, "ready": self.ready, "error": self.error, "version": self.version,
               "path": self.path or exe(self.cfg), "port": self.port or None, "folder": str(self.dir),
               "pid": self.proc.pid if self.proc is not None and self.proc.returncode is None else None,
               "indexed": indexed, "progress": self.progress or None, "last": self.last_sync or None,
               "restarts": self.restarts, "log": "sonic.log", "engine": getattr(self.cfg, "search_engine", "auto")}
        if self.state == "running":
            out["objects"] = await self.counts()
        return out


def _free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def wanted(cfg: Any) -> bool:
    """Search goes through Sonic: search_engine sonic, or auto and a Sonic is here."""
    engine = (getattr(cfg, "search_engine", "auto") or "auto").lower()
    return engine == "sonic" or (engine == "auto" and bool(exe(cfg)))


def marked(text: str, words: Iterable[str]) -> Tuple[str, List[str]]:
    """A line as HTML with the words like the searched ones in <mark>, and those words."""
    import html
    words = [w.lower() for w in words if w]
    found: List[str] = []
    out: List[str] = []
    pos = 0
    for m in re.finditer(r"[^\W_]+(?:['’][^\W_]+)*", text or ""):
        tok = m.group(0)
        if any(like(w, tok) for w in words):
            out.append(html.escape(text[pos:m.start()]))
            out.append(f"<mark>{html.escape(tok)}</mark>")
            pos = m.end()
            if tok.lower() not in found:
                found.append(tok.lower())
    out.append(html.escape((text or "")[pos:]))
    return "".join(out), found
