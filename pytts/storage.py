"""Storage through rclone: any of its 70+ backends (Google Drive, S3, B2, SFTP, SMB, WebDAV, ...) as places
recordings live and folders to watch, set up from the app; a secure store - encrypted (crypt) over chunked
(chunker) over any of them - and a cache, so a recording is fetched when it's needed and the least
recently used ones make room.

- rclone: the one on PATH (or `rclone_path`), else pytts fetches the official build into ~/.config/pytts/bin
  (checked against the release's SHA256SUMS). Its config is pytts' own (`rclone_config`, default
  ~/.config/pytts/rclone.conf), so setting remotes up here doesn't touch yours unless you point it there.
- Remotes are made with `rclone config create --non-interactive`: when a backend asks something (an OAuth
  sign-in, a choice), the question comes back and the answer continues it - the app shows each one.
- A secure store "NAME" is two remotes: NAME-chunks (chunker over BASE:path, files in chunk_size pieces)
  and NAME (crypt over NAME-chunks: names and contents encrypted). Its two passwords are generated, kept in
  storage-keys.json (0600) and shown once: without them nothing in the store can be read.
- Remote recordings (remote:path/file.m4a) are fetched to a mirror (remote_cache) to transcribe, their
  outputs copied back next to them if asked; the mirror keeps the recently used ones within
  remote_cache_gb / remote_cache_days. Playing one that isn't in the mirror streams it from
  `rclone serve http` with the VFS cache (vfs_cache_gb, vfs_cache_hours)."""

import hashlib
import json
import os
import platform
import re
import secrets
import shutil
import socket
import subprocess
import threading
import time
import urllib.parse
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence, Set, Tuple

from . import settings as S

KEYS_FILE = "storage-keys.json"
SENSITIVE = re.compile(r"(pass|secret|token|key|credential|auth|cookie|session)", re.I)
REMOTE_RX = re.compile(r"^([A-Za-z0-9_][A-Za-z0-9_. -]*):(.*)$")


class RcloneError(RuntimeError):
    pass


# --------------------------------------------------------------------------- #
# rclone itself
# --------------------------------------------------------------------------- #
def exe(cfg: Any) -> str:
    for cand in (getattr(cfg, "rclone_path", "") or "", os.environ.get("PYTTS_RCLONE", ""), shutil.which("rclone") or "",
                 str(S.HOME / "bin" / ("rclone.exe" if os.name == "nt" else "rclone"))):
        if cand and Path(cand).is_file() and os.access(cand, os.X_OK):
            return cand
    return ""


def conf(cfg: Any) -> Path:
    p = getattr(cfg, "rclone_config", "") or ""
    return Path(p).expanduser() if p else S.HOME / "rclone.conf"


def _platform() -> str:
    osn = {"darwin": "osx", "linux": "linux", "windows": "windows", "freebsd": "freebsd"}.get(platform.system().lower())
    arch = {"x86_64": "amd64", "amd64": "amd64", "arm64": "arm64", "aarch64": "arm64", "armv7l": "arm-v7"}.get(
        platform.machine().lower())
    if not osn or not arch:
        raise RcloneError(f"no rclone build for {platform.system()} {platform.machine()}: install it yourself "
                          "(https://rclone.org/install/) and set rclone_path")
    return f"{osn}-{arch}"


def install(log: Callable[[str], None] = print) -> str:
    """Fetch the official rclone build for this machine into ~/.config/pytts/bin (SHA256 checked)."""
    import io
    import urllib.request
    import zipfile
    from .provision import ssl_context
    ctx = ssl_context()

    def get(url: str) -> bytes:
        with urllib.request.urlopen(url, timeout=120, context=ctx) as r:
            return r.read()
    version = get("https://downloads.rclone.org/version.txt").decode().strip().split()[-1]  # "rclone v1.71.2"
    name = f"rclone-{version}-{_platform()}.zip"
    log(f"pytts: fetching {name}")
    blob = get(f"https://downloads.rclone.org/{version}/{name}")
    sums = get(f"https://downloads.rclone.org/{version}/SHA256SUMS").decode(errors="replace")
    want = next((ln.split()[0] for ln in sums.splitlines() if ln.strip().endswith(name)), None)
    if not want or hashlib.sha256(blob).hexdigest() != want:
        raise RcloneError(f"{name}: its checksum doesn't match the release's SHA256SUMS; not installed")
    with zipfile.ZipFile(io.BytesIO(blob)) as z:
        member = next(n for n in z.namelist() if n.rsplit("/", 1)[-1] in ("rclone", "rclone.exe"))
        dest = S.HOME / "bin" / member.rsplit("/", 1)[-1]
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(z.read(member))
    dest.chmod(0o755)
    return str(dest)


# rclone processes going, by what started them (tag): so a pause can stop the copies to the default store
_RUNNING: Dict[str, Set[subprocess.Popen]] = {}
_RUNNING_LOCK = threading.Lock()


def stop_running(tag: str) -> int:
    """Stop the rclone processes started with this tag (they end as if they failed); how many there were."""
    with _RUNNING_LOCK:
        procs = list(_RUNNING.get(tag, ()))
    for p in procs:
        try:
            p.terminate()
        except OSError:
            pass
    return len(procs)


def run(cfg: Any, *args: str, timeout: float = 300, check: bool = True, json_out: bool = False,
        tag: Optional[str] = None) -> Any:
    rc = exe(cfg)
    if not rc:
        raise RcloneError("rclone isn't installed: Storage > Install rclone, or install it yourself and set rclone_path")
    c = conf(cfg)
    c.parent.mkdir(parents=True, exist_ok=True)
    from . import logs
    t = time.monotonic()
    proc = subprocess.Popen([rc, "--config", str(c), *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            stdin=subprocess.DEVNULL, text=True)
    if tag:
        with _RUNNING_LOCK:
            _RUNNING.setdefault(tag, set()).add(proc)
    try:
        out, err = proc.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.communicate()
        logs.log.warning("rclone %s: still running after %.0f s, stopped", logs.command_line(list(args[:3])), timeout)
        raise RcloneError(f"rclone {args[0]} took longer than {timeout:.0f}s") from None
    finally:
        if tag:
            with _RUNNING_LOCK:
                _RUNNING.get(tag, set()).discard(proc)
    p = subprocess.CompletedProcess(proc.args, proc.returncode, out, err)
    logs.ran([rc, *args], time.monotonic() - t, p.returncode, p.stderr)
    if check and p.returncode != 0:
        raise RcloneError(_failure(args, p))
    if json_out:
        try:
            return json.loads(p.stdout or "null")
        except ValueError:
            raise RcloneError(f"rclone {args[0]}: unexpected output {p.stdout[:200]!r}") from None
    return p


# rclone's own log prefix ("2026/11/30 09:03:44 NOTICE: "): left out of what pytts says, so the same failure reads
# the same each time (and is said once)
_STAMP = re.compile(r"^\d{4}/\d{2}/\d{2} \d{2}:\d{2}:\d{2}(?:\.\d+)? (?:[A-Z]+\s*: )?")
_LIST_ERROR = re.compile(r"ERROR : (.*?): error listing: (.*)$")
_ERRORS = re.compile(r"Failed to \w+ with (\d+) errors")


def _failure(args: Sequence[str], p: subprocess.CompletedProcess) -> str:
    err = (p.stderr or p.stdout or "").strip().splitlines()
    return f"rclone {' '.join(args[:2])}: {_STAMP.sub('', err[-1]) if err else f'exit {p.returncode}'}"


def _partial(out: str) -> List[Dict[str, Any]]:
    """What `rclone lsjson` wrote before it failed (it stops before the closing bracket): the entries, or []."""
    text = (out or "").strip()
    if not text.startswith("["):
        return []
    for attempt in (text, text.rstrip(",") + "\n]"):
        try:
            v = json.loads(attempt)
        except ValueError:
            continue
        return [x for x in v if isinstance(x, dict)] if isinstance(v, list) else []
    return []


def listing(cfg: Any, *args: str, timeout: float = 120, tag: Optional[str] = None) -> Tuple[List[Dict[str, Any]], str]:
    """`rclone lsjson ...`: (entries, a note). Where some folders can't be read (a NAS's system folders: permission
    denied), rclone still writes what it could list and then fails: that listing stands, and the note says which
    folders it couldn't read. Nothing listed at all (the folder isn't there, the remote can't be reached): the
    error."""
    p = run(cfg, *args, timeout=timeout, check=False, tag=tag)
    if p.returncode == 0:
        try:
            return json.loads(p.stdout or "null") or [], ""
        except ValueError:
            raise RcloneError(f"rclone {args[0]}: unexpected output {p.stdout[:200]!r}") from None
    items = _partial(p.stdout)
    if not items:
        raise RcloneError(_failure(args, p))
    bad: List[Tuple[str, str]] = []
    for line in (p.stderr or "").splitlines():
        m = _LIST_ERROR.search(line)
        if m and m.group(1) not in [b[0] for b in bad]:
            bad.append((m.group(1), m.group(2).strip()))
    m = _ERRORS.search(p.stderr or "")
    n = max(len(bad), int(m.group(1)) if m else 0) or 1
    why = bad[-1][1].rsplit(": ", 1)[-1] if bad else _failure(args, p).rsplit(": ", 1)[-1]
    names = [b[0] for b in bad]
    shown = (": " + ", ".join(names[:3]) + (", …" if len(names) > 3 else "")) if names else ""
    return items, f"{n} folder{'s' if n != 1 else ''} couldn't be read ({why}){shown}; the rest was listed"


def user_config(cfg: Any) -> Optional[Dict[str, Any]]:
    """Your own rclone config (rclone's default, ~/.config/rclone/rclone.conf), when it isn't the one pytts uses and
    has remotes: {path, remotes} - the app offers to use it (rclone_config), so remotes set up with rclone itself
    work here as they are."""
    rc = exe(cfg)
    if not rc:
        return None
    try:
        p = subprocess.run([rc, "config", "file"], capture_output=True, text=True, timeout=20)
        lines = [l.strip() for l in (p.stdout or "").splitlines() if l.strip()]
        path = Path(lines[-1]).expanduser() if lines else None
        if path is None or not path.is_file() or path.resolve() == conf(cfg).expanduser().resolve():
            return None
        q = subprocess.run([rc, "--config", str(path), "listremotes"], capture_output=True, text=True, timeout=20)
        names = [l.strip().rstrip(":") for l in (q.stdout or "").splitlines() if l.strip()]
    except (OSError, subprocess.SubprocessError):
        return None
    return {"path": str(path), "remotes": names} if names else None


def version(cfg: Any) -> str:
    try:
        first = run(cfg, "version", timeout=20).stdout.splitlines()
        return first[0].strip() if first else ""
    except RcloneError:
        return ""


# --------------------------------------------------------------------------- #
# Remotes (the config, from the app)
# --------------------------------------------------------------------------- #
_PROVIDERS: Dict[str, Any] = {}
# The backends most people want, first in the app's list (the rest follow by name)
POPULAR = ["drive", "s3", "onedrive", "dropbox", "sftp", "smb", "webdav", "b2", "box", "pcloud", "mega", "ftp",
           "azureblob", "google cloud storage", "protondrive", "koofr", "jottacloud", "seafile", "http", "local"]
KINDS = {  # what each kind of backend is, for the app's grouping
    "Cloud drives": {"drive", "onedrive", "dropbox", "box", "pcloud", "mega", "protondrive", "koofr", "jottacloud",
                     "yandex", "mailru", "putio", "pikpak", "premiumizeme", "seafile", "sharefile", "sugarsync", "zoho",
                     "hidrive", "iclouddrive", "filefabric", "opendrive", "quatrix", "linkbox", "gofile", "pixeldrain",
                     "ulozto", "uptobox", "internetarchive", "google photos", "fichier", "filescom", "imagekit",
                     "cloudinary"},
    "Object storage (buckets)": {"s3", "b2", "google cloud storage", "azureblob", "azurefiles", "swift",
                                 "oracleobjectstorage", "qingstor", "storj", "sia", "netstorage"},
    "Servers and NAS": {"sftp", "smb", "ftp", "webdav", "http", "hdfs", "local"},
    "Built on another remote": {"crypt", "chunker", "compress", "hasher", "union", "combine", "alias", "cache"},
}
KEEP = "__pytts_keep__"  # an edited remote's secret left as it is


def kind_of(name: str) -> str:
    for k, names in KINDS.items():
        if name in names:
            return k
    return "More"


def providers(cfg: Any) -> List[Dict[str, Any]]:
    """rclone's backends and their options: which are needed, which are secrets, which only some providers of a
    backend have (S3's provider: AWS, Cloudflare R2, MinIO, Wasabi... each its own options and endpoints)."""
    key = exe(cfg)
    if key not in _PROVIDERS:
        raw = run(cfg, "config", "providers", json_out=True) or []
        rank = {n: i for i, n in enumerate(POPULAR)}
        _PROVIDERS[key] = sorted([{
            "name": p["Name"], "description": p.get("Description", ""), "prefix": p.get("Prefix", p["Name"]),
            "kind": kind_of(p["Name"]), "popular": rank.get(p["Name"]),
            "options": [{"name": o["Name"], "help": (o.get("Help") or "").strip(), "default": o.get("Default"),
                         "required": bool(o.get("Required")), "password": bool(o.get("IsPassword")),
                         "sensitive": bool(o.get("Sensitive") or o.get("IsPassword")), "advanced": bool(o.get("Advanced")),
                         "exclusive": bool(o.get("Exclusive")), "type": o.get("Type", "string"),
                         "provider": o.get("Provider") or "",
                         "examples": [{"value": e.get("Value"), "help": e.get("Help", ""), "provider": e.get("Provider") or ""}
                                      for e in o.get("Examples") or []]}
                        for o in p.get("Options") or [] if not o.get("Hide")]}
            for p in raw], key=lambda p: (p["popular"] is None, p["popular"] or 0, p["description"].lower()))
    return _PROVIDERS[key]


def _redact(name: str, value: Any, secret_names: set) -> Any:
    return "***" if (name in secret_names or SENSITIVE.search(name)) and value not in ("", None) else value


def remotes(cfg: Any) -> List[Dict[str, Any]]:
    """The remotes in pytts' rclone config, secrets hidden."""
    if not exe(cfg) or not conf(cfg).is_file():
        return []
    dump = run(cfg, "config", "dump", json_out=True) or {}
    secret = {o["name"] for p in (providers(cfg) if dump else []) for o in p["options"] if o["sensitive"]}
    keys = _keys()
    out = []
    for name, opts in sorted(dump.items()):
        opts = dict(opts)
        kind = opts.pop("type", "")
        out.append({"name": name, "type": kind, "options": {k: _redact(k, v, secret) for k, v in opts.items()},
                    "store": name in keys, "part_of": next((s for s, k in keys.items() if name == f"{s}-chunks"), None)})
    return out


def _params(params: Dict[str, Any]) -> List[str]:
    out = []
    for k, v in (params or {}).items():
        if not re.fullmatch(r"[A-Za-z0-9_]+", str(k)):
            raise ValueError(f"{k!r} isn't an rclone option name")
        if v is None or v == "":
            continue
        out.append(f"{k}={str(v).lower() if isinstance(v, bool) else v}")
    return out


def _state(raw: Any) -> Dict[str, Any]:
    """rclone's answer to a non-interactive config step: done, or the next question."""
    raw = raw or {}
    if not raw.get("State"):
        return {"done": True, "error": raw.get("Error") or ""}
    o = raw.get("Option") or {}
    return {"done": False, "state": raw["State"], "error": raw.get("Error") or "",
            "question": {"name": o.get("Name", ""), "help": (o.get("Help") or "").strip(), "default": o.get("Default"),
                         "type": o.get("Type", "string"), "password": bool(o.get("IsPassword")),
                         "required": bool(o.get("Required")), "exclusive": bool(o.get("Exclusive")),
                         "examples": [{"value": e.get("Value"), "help": e.get("Help", "")} for e in o.get("Examples") or []]}}


def check_name(name: str) -> str:
    name = (name or "").strip()
    if not re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.-]{0,62}", name):
        raise ValueError("a remote's name: letters, digits, _ . - (no spaces or colons)")
    return name


def create(cfg: Any, name: str, kind: str, params: Dict[str, Any]) -> Dict[str, Any]:
    name = check_name(name)
    if any(r["name"] == name for r in remotes(cfg)):
        raise ValueError(f"there's already a remote called {name}")
    return _state(run(cfg, "config", "create", name, kind, *_params(params), "--non-interactive", "--obscure",
                      json_out=True, timeout=600))


def answer(cfg: Any, name: str, state: str, result: Any) -> Dict[str, Any]:
    """Continue a remote's set-up with the answer to its question (an OAuth sign-in waits for the browser)."""
    return _state(run(cfg, "config", "update", check_name(name), "--continue", "--state", str(state),
                      "--result", "" if result is None else str(result).lower() if isinstance(result, bool) else str(result),
                      "--non-interactive", json_out=True, timeout=900))


def detail(cfg: Any, name: str) -> Dict[str, Any]:
    """One remote as set, to edit it: its options with secrets left out (`secret_set` names those that have a value:
    left empty in the app, they're kept)."""
    name = check_name(name)
    dump = run(cfg, "config", "dump", json_out=True) or {}
    if name not in dump:
        raise KeyError(f"no remote called {name}")
    opts = dict(dump[name])
    kind = opts.pop("type", "")
    secret = {o["name"] for p in providers(cfg) if p["name"] == kind for o in p["options"] if o["sensitive"]}
    hidden = [k for k, v in opts.items() if (k in secret or SENSITIVE.search(k)) and v not in ("", None)]
    return {"name": name, "type": kind, "options": {k: v for k, v in opts.items() if k not in hidden},
            "secret_set": sorted(hidden), "store": name in _keys()}


def update(cfg: Any, name: str, params: Dict[str, Any], clear: Sequence[str] = ()) -> Dict[str, Any]:
    """Change a remote's options (a secret given as KEEP, or empty, stays as it is; `clear`: options to empty)."""
    params = {k: v for k, v in (params or {}).items() if v != KEEP}
    args = _params(params) + [f"{k}=" for k in clear if re.fullmatch(r"[A-Za-z0-9_]+", str(k)) and k not in params]
    if not args:
        return {"done": True, "error": ""}
    return _state(run(cfg, "config", "update", check_name(name), *args, "--non-interactive", "--obscure",
                      json_out=True, timeout=600))


_BUILT_ON = ("remote", "upstreams")  # options naming the remotes a remote is built on (crypt, chunker, alias, union...)


def _bases(opts: Dict[str, Any]) -> List[str]:
    out = []
    for k in _BUILT_ON:
        for part in str(opts.get(k) or "").split():
            part = part.split("=", 1)[-1] if "=" in part.split(":", 1)[0] else part  # combine: dir=remote:path
            m = REMOTE_RX.match(part)
            if m:
                out.append(m.group(1))
    return out


def export_remote(cfg: Any, name: str) -> List[Dict[str, Any]]:
    """A remote and the ones it's built on, as rclone keeps them (secrets obscured, as in its config), to set up
    on another node. A folder on this computer (local) isn't: its paths mean nothing there."""
    dump = run(cfg, "config", "dump", json_out=True) or {}
    out: List[Dict[str, Any]] = []
    todo, seen = [check_name(name)], set()
    while todo:
        n = todo.pop()
        if n in seen:
            continue
        seen.add(n)
        if n not in dump:
            raise KeyError(f"no remote called {n}")
        opts = dict(dump[n])
        kind = opts.pop("type", "")
        if kind == "local":
            raise ValueError(f"{n} is a folder on this computer: set it up on each node itself (its paths are this "
                             "computer's)")
        out.append({"name": n, "type": kind, "options": opts})
        todo += _bases(opts)
    return out


def import_remotes(cfg: Any, sections: List[Dict[str, Any]], replace: bool = False) -> Dict[str, str]:
    """Remotes another node shares (export_remote's): each made here as it is there: made, same (already here
    as it is), different (there's another one of that name here: kept, unless replace)."""
    kinds = {p["name"] for p in providers(cfg)}
    dump = (run(cfg, "config", "dump", json_out=True) or {}) if conf(cfg).is_file() else {}
    out: Dict[str, str] = {}
    for sec in reversed(sections or []):  # what it's built on first
        name, kind = check_name(str(sec.get("name") or "")), str(sec.get("type") or "")
        opts = {str(k): str(v) for k, v in (sec.get("options") or {}).items()}
        if kind not in kinds or kind == "local":
            raise ValueError(f"{name}: a {kind or '?'} remote can't be shared")
        for k in _BUILT_ON:
            for part in opts.get(k, "").split():
                if not REMOTE_RX.match(part.split("=", 1)[-1] if "=" in part.split(":", 1)[0] else part):
                    raise ValueError(f"{name}: built on {part!r}, not on another remote")
        have = dump.get(name)
        if have is not None:
            if {"type": kind, **opts} == {k: str(v) for k, v in have.items()}:
                out[name] = "same"
                continue
            if not replace:
                out[name] = "different"
                continue
            run(cfg, "config", "delete", name)
        run(cfg, "config", "create", name, kind, *_params(opts), "--non-interactive", "--no-obscure", json_out=True,
            timeout=120)
        out[name] = "made"
    return out


def about(cfg: Any, remote: str) -> Optional[Dict[str, Any]]:
    """How much room a remote has (total, used, free bytes), when its backend says (not all do)."""
    target = remote if ":" in remote else f"{check_name(remote)}:"
    try:
        got = run(cfg, "about", target, "--json", json_out=True, timeout=45) or {}
    except RcloneError:
        return None
    return {k: got.get(k) for k in ("total", "used", "free", "trashed", "other", "objects") if got.get(k) is not None} or None


def delete(cfg: Any, name: str) -> None:
    run(cfg, "config", "delete", check_name(name))
    keys = _keys()
    if name in keys:
        keys.pop(name)
        _write_keys(keys)


def test(cfg: Any, remote: str, room: bool = False) -> Dict[str, Any]:
    """Can it be reached: what's at its top (and with room, how much space it has)."""
    target = remote if ":" in remote else f"{check_name(remote)}:"
    t = time.time()
    try:
        items = run(cfg, "lsjson", target, "--max-depth", "1", "--no-mimetype", json_out=True, timeout=60) or []
    except RcloneError as e:
        return {"ok": False, "error": str(e), "seconds": round(time.time() - t, 2)}
    out: Dict[str, Any] = {"ok": True, "entries": len(items), "folders": sum(1 for i in items if i.get("IsDir")),
                           "seconds": round(time.time() - t, 2)}
    if room:
        out["about"] = about(cfg, target.split(":", 1)[0] + ":")
    return out


def browse(cfg: Any, path: str, dirs_only: bool = False) -> List[Dict[str, Any]]:
    """One level of a remote path: folders first, then files."""
    m = REMOTE_RX.match(path or "")
    if not m:
        raise ValueError("a remote path, like gdrive:Recordings")
    rows, _note = listing(cfg, "lsjson", path, "--max-depth", "1", "--no-mimetype",
                          *(["--dirs-only"] if dirs_only else []), timeout=120)
    base = path if path.endswith((":", "/")) else path + "/"
    out = [{"name": r["Name"], "path": base + r["Name"], "dir": bool(r.get("IsDir")), "size": r.get("Size"),
            "modified": r.get("ModTime")} for r in rows]
    return sorted(out, key=lambda r: (not r["dir"], r["name"].lower()))


# --------------------------------------------------------------------------- #
# The secure store: crypt over chunker over any remote
# --------------------------------------------------------------------------- #
def _keys() -> Dict[str, Dict[str, str]]:
    p = S.HOME / KEYS_FILE
    try:
        return json.loads(p.read_text()) if p.is_file() else {}
    except ValueError:
        return {}


def _write_keys(keys: Dict[str, Any]) -> None:
    p = S.HOME / KEYS_FILE
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_suffix(".tmp")
    fd = os.open(str(tmp), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(keys, f, indent=1)
    os.replace(tmp, p)
    os.chmod(p, 0o600)


def make_store(cfg: Any, name: str, base: str, chunk_size: str = "64M", password: str = "", salt: str = "",
               hash_type: str = "md5") -> Dict[str, Any]:
    """NAME (crypt) over NAME-chunks (chunker) over BASE (remote:path). Returns the two passwords (keep them)."""
    name = check_name(name)
    if not REMOTE_RX.match(base or ""):
        raise ValueError("where the store's chunks go: a remote path, like gdrive:pytts-store")
    if not re.fullmatch(r"\d+(\.\d+)?[KMG]?", chunk_size or ""):
        raise ValueError("chunk size: like 64M or 1G")
    have = {r["name"] for r in remotes(cfg)}
    if name in have or f"{name}-chunks" in have:
        raise ValueError(f"{name} (or {name}-chunks) is already a remote")
    password = password or secrets.token_urlsafe(24)
    salt = salt or secrets.token_urlsafe(24)
    run(cfg, "config", "create", f"{name}-chunks", "chunker", f"remote={base}", f"chunk_size={chunk_size}",
        f"hash_type={hash_type}", "--non-interactive")
    try:
        run(cfg, "config", "create", name, "crypt", f"remote={name}-chunks:", f"password={password}",
            f"password2={salt}", "filename_encryption=standard", "directory_name_encryption=true",
            "--non-interactive", "--obscure")
    except RcloneError:
        run(cfg, "config", "delete", f"{name}-chunks", check=False)
        raise
    keys = _keys()
    keys[name] = {"password": password, "salt": salt, "base": base, "chunk_size": chunk_size, "made": time.time()}
    _write_keys(keys)
    return {"name": name, "base": base, "chunk_size": chunk_size, "password": password, "salt": salt}


def store_keys(name: str) -> Dict[str, str]:
    k = _keys().get(name)
    if not k:
        raise KeyError(f"{name} isn't a store made here")
    return {"name": name, **{x: k[x] for x in ("password", "salt", "base", "chunk_size")}}


# --------------------------------------------------------------------------- #
# Remote recordings: listing, the mirror (fetch on need, least recently used out), outputs back
# --------------------------------------------------------------------------- #
def is_remote(path: str, names: Optional[Sequence[str]] = None) -> bool:
    m = REMOTE_RX.match(path or "")
    if not m or (len(m.group(1)) == 1 and os.name == "nt"):  # C:\ is a drive
        return False
    return names is None or m.group(1) in names


def looks_remote(path: str) -> bool:
    """remote:path, not a folder here (/..., ~/..., C:\\..., or one that exists)."""
    path = str(path or "")
    if not is_remote(path) or path.startswith(("/", "~")) or re.match(r"^[A-Za-z]:[\\/]", path):
        return False
    try:
        return not Path(path).expanduser().is_dir()
    except OSError:
        return True


def split(uri: str):
    m = REMOTE_RX.match(uri)
    if not m:
        raise ValueError(f"{uri!r} isn't remote:path")
    return m.group(1), m.group(2).lstrip("/")


def _epoch(text: Any) -> float:
    from datetime import datetime
    t = str(text or "")
    m = re.match(r"(.*T\d\d:\d\d:\d\d)(\.\d+)?(.*)$", t)  # (rclone's nanoseconds: Python takes up to 6 digits)
    if m and m.group(2):
        t = m.group(1) + m.group(2)[:7] + m.group(3)
    try:
        return datetime.fromisoformat(t.replace("Z", "+00:00")).timestamp()
    except ValueError:
        return 0.0


def list_folder(cfg: Any, root: str, filt: Any = None, tag: Optional[str] = None) -> Dict[str, Any]:
    """The recordings under a remote folder that its rules take (a watchfilter.FolderFilter; else the file types
    only): {files: [{uri, size, modified}], skipped: {reason: count}, listed: number of files seen}. Folders every
    rule leaves out aren't listed at all (rclone skips them), which spares requests on big remotes."""
    args = ["lsjson", root, "-R", "--files-only", "--no-mimetype", "--fast-list"]
    if filt is not None:
        excludes = filt.rclone_excludes()
        if not getattr(filt, "include_hidden", False) and excludes is not None and not any(
                p.strip().startswith("!") for p in getattr(filt, "ignore", [])):
            excludes = excludes + [".*/**"]
        for ex in excludes:
            args += ["--exclude", ex]
        if excludes:
            args.append("--ignore-case")
    rows, note = listing(cfg, *args, timeout=1800, tag=tag)
    base = root if root.endswith((":", "/")) else root + "/"
    exts = {e.lower().lstrip(".") for e in cfg.extensions}
    out: List[Dict[str, Any]] = []
    skipped: Dict[str, int] = {}
    for r in rows:
        rel = r.get("Path") or r.get("Name") or ""
        size = int(r.get("Size") or 0)
        if filt is not None:
            why = filt.check(rel, size)
        else:
            why = "" if rel.rsplit(".", 1)[-1].lower() in exts and not rel.rsplit("/", 1)[-1].startswith("._") else "type"
        if why:
            skipped[why] = skipped.get(why, 0) + 1
            continue
        out.append({"uri": base + rel, "size": size, "modified": _epoch(r.get("ModTime"))})
    return {"files": out, "skipped": skipped, "listed": len(rows), "note": note}


def list_media(cfg: Any, root: str) -> List[Dict[str, Any]]:
    """Every recording under a remote folder: remote:path/file, size, modified (epoch)."""
    return list_folder(cfg, root)["files"]


def mirror_dir(cfg: Any) -> Path:
    d = getattr(cfg, "remote_cache_dir", "") or ""
    return Path(d).expanduser() if d else S.HOME / "remote_cache"


def mirror_path(cfg: Any, uri: str) -> Path:
    remote, path = split(uri)
    safe = [p for p in path.split("/") if p not in ("", ".", "..")]
    return mirror_dir(cfg) / remote / Path(*safe) if safe else mirror_dir(cfg) / remote


def fetch(cfg: Any, uri: str, size: Optional[int] = None, tag: Optional[str] = None) -> Path:
    """The recording in the mirror (copied when it isn't there or has changed); marked as just used."""
    dest = mirror_path(cfg, uri)
    if not (dest.is_file() and (size is None or dest.stat().st_size == size)):
        dest.parent.mkdir(parents=True, exist_ok=True)
        run(cfg, "copyto", uri, str(dest), timeout=24 * 3600, tag=tag)
    now = time.time()
    os.utime(dest, (now, dest.stat().st_mtime))  # atime: last used (mtime stays the recording's)
    return dest


def arrived(cfg: Any, uri: str) -> int:
    """How much of a recording being fetched is in the mirror so far (rclone writes a .partial first)."""
    dest = mirror_path(cfg, uri)
    best = 0
    try:
        for p in dest.parent.iterdir():
            if p.name == dest.name or (p.name.startswith(dest.name) and p.name.endswith(".partial")):
                best = max(best, p.stat().st_size)
    except OSError:
        pass
    return best


def drop_partial(cfg: Any, uri: str) -> None:
    """What a stopped or failed fetch left in the mirror."""
    dest = mirror_path(cfg, uri)
    try:
        for p in dest.parent.iterdir():
            if p.name.startswith(dest.name) and p.name.endswith(".partial"):
                p.unlink(missing_ok=True)
    except OSError:
        pass


def mirror_free(cfg: Any) -> int:
    """Free space on the mirror's disk (bytes)."""
    d = mirror_dir(cfg)
    d.mkdir(parents=True, exist_ok=True)
    try:
        return shutil.disk_usage(d).free
    except OSError:
        return 1 << 62


def upload_outputs(cfg: Any, local: Path, uri: str, outputs: Sequence[str]) -> List[str]:
    """Copy the files written next to a mirrored recording back next to the remote one."""
    remote, path = split(uri)
    folder = f"{remote}:{path.rsplit('/', 1)[0]}" if "/" in path else f"{remote}:"
    sent = []
    for o in outputs:
        p = Path(o)
        if p.is_file() and p.parent == local.parent:
            run(cfg, "copyto", str(p), f"{folder.rstrip('/')}/{p.name}" if not folder.endswith(":") else f"{folder}{p.name}",
                timeout=3600)
            sent.append(p.name)
    return sent


def evict(cfg: Any, keep: Sequence[str] = (), need: int = 0) -> Dict[str, Any]:
    """Keep the mirror within remote_cache_gb and remote_cache_days (with room for `need` more bytes): recordings
    least recently used go first (the transcripts and subtitles next to them stay; they're small)."""
    root = mirror_dir(cfg)
    if not root.is_dir():
        return {"removed": 0, "freed": 0, "size": 0}
    exts = {"." + e.lower().lstrip(".") for e in cfg.extensions}
    keep_set = {str(Path(k)) for k in keep}
    files = []
    for p in root.rglob("*"):
        if p.is_file() and p.suffix.lower() in exts:
            st = p.stat()
            files.append((max(st.st_atime, st.st_mtime), st.st_size, p))
    total = sum(f[1] for f in files)
    cap = float(getattr(cfg, "remote_cache_gb", 20) or 20) * 1024 ** 3
    max_age = float(getattr(cfg, "remote_cache_days", 30) or 30) * 86400
    now, removed, freed = time.time(), 0, 0
    for used, size, p in sorted(files):
        if str(p) in keep_set:
            continue
        if total + need <= cap and now - used <= max_age:
            break
        p.unlink(missing_ok=True)
        total -= size
        freed += size
        removed += 1
    return {"removed": removed, "freed": freed, "size": total}


def usage(cfg: Any) -> Dict[str, Any]:
    def du(d: Path) -> int:
        return sum(p.stat().st_size for p in d.rglob("*") if p.is_file()) if d.is_dir() else 0
    return {"mirror": {"dir": str(mirror_dir(cfg)), "bytes": du(mirror_dir(cfg)),
                       "limit_gb": getattr(cfg, "remote_cache_gb", 20), "days": getattr(cfg, "remote_cache_days", 30)},
            "vfs": {"dir": str(vfs_dir()), "bytes": du(vfs_dir()), "limit_gb": getattr(cfg, "vfs_cache_gb", 10),
                    "hours": getattr(cfg, "vfs_cache_hours", 72)}}


def clear_cache(cfg: Any) -> int:
    n = 0
    for d in (mirror_dir(cfg), vfs_dir()):
        if d.is_dir():
            n += sum(1 for p in d.rglob("*") if p.is_file())
            shutil.rmtree(d, ignore_errors=True)
    return n


# --------------------------------------------------------------------------- #
# Streaming: rclone serve http with the VFS cache, one per remote, started when first needed
# --------------------------------------------------------------------------- #
def vfs_dir() -> Path:
    return S.HOME / "vfs-cache"


class Served:
    def __init__(self):
        self.procs: Dict[str, Any] = {}

    def url(self, cfg: Any, uri: str) -> str:
        remote, path = split(uri)
        port = self.start(cfg, remote)
        return f"http://127.0.0.1:{port}/" + urllib.parse.quote(path)

    def start(self, cfg: Any, remote: str) -> int:
        cur = self.procs.get(remote)
        if cur and cur[0].poll() is None:
            return cur[1]
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        rc = exe(cfg)
        if not rc:
            raise RcloneError("rclone isn't installed")
        vfs_dir().mkdir(parents=True, exist_ok=True)
        args = [rc, "--config", str(conf(cfg)), "serve", "http", f"{remote}:", "--addr", f"127.0.0.1:{port}",
                "--read-only", "--vfs-cache-mode", "full",
                "--vfs-cache-max-size", f"{float(getattr(cfg, 'vfs_cache_gb', 10) or 10):g}G",
                "--vfs-cache-max-age", f"{float(getattr(cfg, 'vfs_cache_hours', 72) or 72):g}h",
                "--cache-dir", str(vfs_dir()), "--dir-cache-time", "1m", "--vfs-read-chunk-size", "16M"]
        proc = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL)
        deadline = time.time() + 15
        while time.time() < deadline:
            if proc.poll() is not None:
                raise RcloneError(f"rclone serve {remote}: stopped (exit {proc.returncode})")
            try:
                with socket.create_connection(("127.0.0.1", port), timeout=0.5):
                    break
            except OSError:
                time.sleep(0.2)
        self.procs[remote] = (proc, port)
        return port

    def stop(self) -> None:
        for proc, _ in self.procs.values():
            if proc.poll() is None:
                proc.terminate()
        self.procs.clear()


SERVED = Served()
