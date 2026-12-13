"""Encrypted backups, and putting them back: the catalogue and its indexes, your settings, the transcript files
and the recordings themselves (each part on or off), to an rclone remote or a folder or drive here, on a schedule
of their own, kept as long as you say, and checked now and then.

How a backup is kept, in <place>/<machine>/ (machine: this computer's name and node id, so computers can share a
place): files cut in 1 MiB pieces, each stored once (a piece every backup has is sent once), named by a keyed hash
of what's in it, compressed and encrypted (AES-256-GCM, its name bound in); a backup's list of files (the
manifest) is encrypted the same way, in snapshots/<time>.bin. Only what changed is sent: the catalogue changes a
page at a time, and a recording seen before isn't read again (its size and time say so).

The key: one random key encrypts everything. It's kept here (backup-key.json, readable by you only), so backups
run by themselves; at each place it's kept twice, locked by your passphrase and by a recovery key shown once
when the passphrase is set (keys.json), so another computer - or this one after its disk dies - opens the
backups with either. Without both, the backups can't be opened: by anyone, pytts included.

Restoring: the newest backup or one you pick, what you pick of it. Recordings and transcript files go back where
they were (or into a folder you name); the catalogue and settings go in place when pytts api starts next (the web
app restarts it), what was there moved aside."""

import base64
import hashlib
import hmac
import json
import os
import random
import secrets
import shutil
import socket
import sqlite3
import time
import zlib
from datetime import datetime, timedelta
from pathlib import Path
from typing import Any, Callable, Dict, Iterable, List, Optional, Sequence, Set, Tuple

from . import settings as S

Log = Callable[[str], None]
FORMAT = 1
CHUNK = 1 << 20
BATCH = 256 << 20       # pieces staged before rclone sends them to a remote
CONTENTS = ("catalogue", "settings", "transcripts", "recordings")
KEEP = {"last": 7, "daily": 7, "weekly": 4, "monthly": 12}
SCHEDULE = {"kind": "daily", "hours": 6, "at": "02:30", "day": 6}
KINDS = ("hours", "daily", "weekly", "manual")
SCRYPT = {"n": 1 << 15, "r": 8, "p": 1}
SETTINGS_FILES = ("config.yml", "secrets.yml", "ask.json", "ask-secrets.json", "notify.json", "backups.json", "mcp.json",
                  "telegram.json", "flows.json", "plugins.json")
SETTINGS_DIRS = ("prompts", "flows")
GC_EVERY = 7 * 86400
PENDING = "restore-pending"


class BackupError(RuntimeError):
    pass


def ready() -> str:
    """'' when backups can be made here, else what's missing and how to add it."""
    try:
        from cryptography.hazmat.primitives.ciphers.aead import AESGCM  # noqa: F401
        return ""
    except Exception:  # not installed, or one that doesn't load
        from . import bootstrap
        return f"needs cryptography: {bootstrap.fix_hint(['cryptography'], 'cpu')}"


# --------------------------------------------------------------------------- the key
def _hkdf(key: bytes, info: bytes) -> bytes:
    """HKDF-SHA256 (RFC 5869), 32 bytes."""
    prk = hmac.new(b"pytts-backup", key, hashlib.sha256).digest()
    return hmac.new(prk, info + b"\x01", hashlib.sha256).digest()


def _seal(key: bytes, data: bytes, aad: bytes) -> bytes:
    from cryptography.hazmat.primitives.ciphers.aead import AESGCM
    nonce = os.urandom(12)
    return nonce + AESGCM(key).encrypt(nonce, data, aad)


def _open(key: bytes, blob: bytes, aad: bytes) -> bytes:
    from cryptography.exceptions import InvalidTag
    from cryptography.hazmat.primitives.ciphers.aead import AESGCM
    try:
        return AESGCM(key).decrypt(blob[:12], blob[12:], aad)
    except (InvalidTag, ValueError):
        raise BackupError("it doesn't open with this key (a wrong passphrase or recovery key, or damaged)") from None


class Keys:
    """The key everything is encrypted with, and the two derived from it."""

    def __init__(self, master: bytes, key_id: str):
        self.master, self.key_id = master, key_id
        self.enc = _hkdf(master, b"pytts-backup pieces")
        self.ids = _hkdf(master, b"pytts-backup names")

    def name(self, data: bytes) -> str:
        return hmac.new(self.ids, data, hashlib.sha256).hexdigest()

    def seal(self, data: bytes, aad: str) -> bytes:
        return _seal(self.enc, zlib.compress(data, 6), aad.encode())

    def open(self, blob: bytes, aad: str) -> bytes:
        return zlib.decompress(_open(self.enc, blob, aad.encode()))


def _passphrase_kek(passphrase: str, salt: bytes, n: int, r: int, p: int) -> bytes:
    return hashlib.scrypt(passphrase.encode("utf-8"), salt=salt, n=n, r=r, p=p, dklen=32, maxmem=256 << 20)


def new_recovery() -> Tuple[str, bytes]:
    """A recovery key: 20 random bytes, shown as 8 groups of 4 letters and digits."""
    raw = os.urandom(20)
    text = base64.b32encode(raw).decode()
    return "-".join(text[i:i + 4] for i in range(0, 32, 4)), raw


def recovery_bytes(text: str) -> bytes:
    clean = "".join(ch for ch in (text or "").upper() if ch.isalnum()).replace("0", "O").replace("1", "I")
    if len(clean) != 32:
        raise BackupError("a recovery key is 32 letters and digits (8 groups of 4)")
    try:
        return base64.b32decode(clean)
    except (ValueError, TypeError):
        raise BackupError("that isn't a recovery key") from None


def key_doc(master: bytes, key_id: str, passphrase: str, recovery: bytes) -> Dict[str, Any]:
    """keys.json: the key, locked by the passphrase and by the recovery key."""
    salt = os.urandom(16)
    aad = f"pytts-backup key {key_id}".encode()
    return {"format": FORMAT, "key_id": key_id,
            "scrypt": {**SCRYPT, "salt": base64.b64encode(salt).decode()},
            "passphrase": base64.b64encode(_seal(_passphrase_kek(passphrase, salt, **SCRYPT), master, aad)).decode(),
            "recovery": base64.b64encode(_seal(_hkdf(recovery, b"pytts-backup recovery"), master, aad)).decode()}


def unlock(doc: Dict[str, Any], passphrase: str = "", recovery: str = "") -> Keys:
    """The key from keys.json, with the passphrase or the recovery key."""
    if not passphrase and not recovery:
        raise BackupError("the passphrase or the recovery key is needed to open these backups")
    key_id = str(doc.get("key_id") or "")
    aad = f"pytts-backup key {key_id}".encode()
    if passphrase:
        sc = doc.get("scrypt") or {}
        kek = _passphrase_kek(passphrase, base64.b64decode(sc.get("salt", "")), int(sc.get("n", SCRYPT["n"])),
                              int(sc.get("r", SCRYPT["r"])), int(sc.get("p", SCRYPT["p"])))
        try:
            return Keys(_open(kek, base64.b64decode(doc["passphrase"]), aad), key_id)
        except BackupError:
            if not recovery:
                raise BackupError("that passphrase doesn't open these backups") from None
    try:
        return Keys(_open(_hkdf(recovery_bytes(recovery), b"pytts-backup recovery"),
                          base64.b64decode(doc["recovery"]), aad), key_id)
    except BackupError:
        raise BackupError("that recovery key doesn't open these backups") from None


def key_file() -> Path:
    return S.HOME / "backup-key.json"


def local() -> Optional[Dict[str, Any]]:
    """{key_id, master, doc} kept here, or None (no passphrase set yet)."""
    try:
        d = json.loads(key_file().read_text())
        return d if d.get("master") and d.get("doc") else None
    except (OSError, ValueError):
        return None


def local_keys() -> Optional[Keys]:
    d = local()
    return Keys(base64.b64decode(d["master"]), d["key_id"]) if d else None


def _write_private(path: Path, data: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    fd = os.open(str(tmp), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        f.write(data)
    os.replace(tmp, path)


def set_passphrase(passphrase: str, old: str = "", recovery: str = "") -> Dict[str, Any]:
    """The first time: a new key, and its recovery key (returned, shown once). Later: the passphrase changed (the
    old one, or the recovery key, says it's you); the key and the recovery key stay."""
    if len(passphrase or "") < 8:
        raise BackupError("a passphrase is at least 8 characters")
    have = local()
    if have is None:
        key_id = secrets.token_hex(8)
        master = os.urandom(32)
        text, raw = new_recovery()
        doc = key_doc(master, key_id, passphrase, raw)
        _write_private(key_file(), json.dumps({"key_id": key_id, "master": base64.b64encode(master).decode(),
                                               "doc": doc, "made": time.time()}))
        return {"key_id": key_id, "recovery_key": text, "new": True}
    unlock(have["doc"], old, recovery)  # (raises when neither opens it)
    master = base64.b64decode(have["master"])
    doc = dict(have["doc"])
    salt = os.urandom(16)
    aad = f"pytts-backup key {have['key_id']}".encode()
    doc["scrypt"] = {**SCRYPT, "salt": base64.b64encode(salt).decode()}
    doc["passphrase"] = base64.b64encode(_seal(_passphrase_kek(passphrase, salt, **SCRYPT), master, aad)).decode()
    _write_private(key_file(), json.dumps({**have, "doc": doc, "changed": time.time()}))
    return {"key_id": have["key_id"], "new": False}


# --------------------------------------------------------------------------- the places
def _safe(name: str) -> str:
    return "".join(c if c.isalnum() or c in "-_" else "-" for c in name).strip("-")[:40] or "host"


def machine() -> str:
    from .offsite import machine as m
    return m()


def is_remote(where: str) -> bool:
    """remote:path (rclone), not a folder here (C:\\ is a drive, not a remote)."""
    if not where or where.startswith(("/", "~", ".")):
        return False
    head = where.split(":", 1)[0]
    return ":" in where and len(head) > 1 and "/" not in head and "\\" not in head


class Target:
    """A place backups go: a folder here, or rclone's remote:path. Paths in it are relative ("chunks/ab/abcd")."""

    def __init__(self, cfg: Any, where: str):
        self.cfg = cfg
        self.where = where.rstrip("/") if where not in ("/",) else where
        self.remote = is_remote(where)
        if not self.remote:
            self.where = str(Path(where).expanduser())

    def at(self, rel: str) -> str:
        if self.remote:
            return f"{self.where}{rel}" if self.where.endswith(":") else f"{self.where}/{rel}"
        return str(Path(self.where) / rel)

    def _rc(self, *args: str, timeout: float = 3600, check: bool = True) -> Any:
        from . import storage as ST
        try:
            return ST.run(self.cfg, *args, timeout=timeout, check=check, tag="backup")
        except ST.RcloneError as e:
            raise BackupError(str(e)) from None

    def read(self, rel: str) -> Optional[bytes]:
        if not self.remote:
            try:
                return Path(self.at(rel)).read_bytes()
            except FileNotFoundError:
                return None
            except OSError as e:
                raise BackupError(f"{self.at(rel)}: {e}") from None
        tmp = S.CACHE_DIR / "backup" / f"read-{secrets.token_hex(4)}"
        tmp.parent.mkdir(parents=True, exist_ok=True)
        try:
            p = self._rc("copyto", self.at(rel), str(tmp), timeout=1800, check=False)
            if p.returncode != 0:
                if "not found" in (p.stderr or "").lower() or "doesn't exist" in (p.stderr or "").lower():
                    return None
                raise BackupError(f"rclone copyto: {(p.stderr or '').strip()[-300:]}")
            return tmp.read_bytes() if tmp.exists() else None
        finally:
            tmp.unlink(missing_ok=True)

    def write(self, rel: str, data: bytes) -> None:
        if not self.remote:
            dest = Path(self.at(rel))
            try:
                dest.parent.mkdir(parents=True, exist_ok=True)
                tmp = dest.with_name(dest.name + ".part")
                tmp.write_bytes(data)
                os.replace(tmp, dest)
            except OSError as e:
                raise BackupError(f"{dest}: {e}") from None
            return
        tmp = S.CACHE_DIR / "backup" / f"write-{secrets.token_hex(4)}"
        tmp.parent.mkdir(parents=True, exist_ok=True)
        try:
            tmp.write_bytes(data)
            self._rc("copyto", str(tmp), self.at(rel), timeout=3600)
        finally:
            tmp.unlink(missing_ok=True)

    def files(self, rel: str) -> List[str]:
        """The files under rel, as paths relative to it."""
        if not self.remote:
            root = Path(self.at(rel))
            if not root.is_dir():
                return []
            return sorted(p.relative_to(root).as_posix() for p in root.rglob("*")
                          if p.is_file() and not p.name.endswith(".part"))
        from . import storage as ST
        try:
            rows = ST.run(self.cfg, "lsjson", self.at(rel), "-R", "--files-only", json_out=True, timeout=3600) or []
        except ST.RcloneError as e:
            if "not found" in str(e).lower() or "doesn't exist" in str(e).lower():
                return []
            raise BackupError(str(e)) from None
        return sorted(str(r.get("Path") or r.get("Name")) for r in rows)

    def dirs(self) -> List[str]:
        if not self.remote:
            root = Path(self.where)
            return sorted(p.name for p in root.iterdir() if p.is_dir()) if root.is_dir() else []
        from . import storage as ST
        try:
            rows = ST.run(self.cfg, "lsjson", self.where, "--dirs-only", json_out=True, timeout=600) or []
        except ST.RcloneError as e:
            if "not found" in str(e).lower() or "doesn't exist" in str(e).lower():
                return []
            raise BackupError(str(e)) from None
        return sorted(str(r.get("Name") or r.get("Path")) for r in rows)

    def delete(self, rel: str, names: Sequence[str]) -> None:
        if not names:
            return
        if not self.remote:
            for n in names:
                try:
                    Path(self.at(rel), n).unlink()
                except FileNotFoundError:
                    pass
            return
        lst = S.CACHE_DIR / "backup" / f"delete-{secrets.token_hex(4)}.txt"
        lst.parent.mkdir(parents=True, exist_ok=True)
        try:
            lst.write_text("\n".join(names) + "\n")
            self._rc("delete", self.at(rel), "--files-from", str(lst), timeout=24 * 3600)
        finally:
            lst.unlink(missing_ok=True)

    def send(self, stage: Path, rel: str) -> None:
        """Everything in stage/ to rel/ (only for a remote: a folder here is written directly)."""
        self._rc("copy", str(stage), self.at(rel), "--no-traverse", "--transfers", "8", "--checkers", "16",
                 timeout=24 * 3600)

    def fetch(self, rel: str, names: Sequence[str], dest: Path) -> None:
        """These files of rel/ into dest/ (a remote's, through rclone)."""
        lst = S.CACHE_DIR / "backup" / f"fetch-{secrets.token_hex(4)}.txt"
        lst.parent.mkdir(parents=True, exist_ok=True)
        try:
            lst.write_text("\n".join(names) + "\n")
            self._rc("copy", self.at(rel), str(dest), "--files-from", str(lst), "--no-traverse", "--transfers", "8",
                     timeout=24 * 3600)
        finally:
            lst.unlink(missing_ok=True)


def _piece(name: str) -> str:
    return f"{name[:2]}/{name}"


# --------------------------------------------------------------------------- what's set
def _settings_path() -> Path:
    return S.HOME / "backups.json"


def clean_destination(d: Dict[str, Any], keep_id: bool = True) -> Dict[str, Any]:
    if not isinstance(d, dict):
        raise BackupError("a backup place is an object")
    target = str(d.get("target") or "").strip()
    if not target:
        raise BackupError("where backups go: a folder here (/Volumes/Backup/pytts) or an rclone remote:path")
    contents = d.get("contents")
    if isinstance(contents, dict):
        contents = [k for k in CONTENTS if contents.get(k)]
    contents = [c for c in (contents if isinstance(contents, list) else CONTENTS) if c in CONTENTS] or ["catalogue"]
    sch = {**SCHEDULE, **(d.get("schedule") if isinstance(d.get("schedule"), dict) else {})}
    if sch["kind"] not in KINDS:
        raise BackupError(f"schedule: {sch['kind']!r} isn't one of {', '.join(KINDS)}")
    try:
        sch["hours"] = max(1, min(24 * 7, int(sch["hours"])))
        sch["day"] = max(0, min(6, int(sch["day"])))
        h, m = str(sch["at"]).split(":")
        sch["at"] = f"{int(h):02d}:{int(m):02d}"
        if not (0 <= int(h) < 24 and 0 <= int(m) < 60):
            raise ValueError
    except (ValueError, TypeError):
        raise BackupError("schedule: hours a number, at a time like 02:30, day 0 (Monday) to 6 (Sunday)") from None
    keep = {**KEEP, **(d.get("keep") if isinstance(d.get("keep"), dict) else {})}
    try:
        keep = {k: max(0, min(10000, int(keep[k]))) for k in KEEP}
    except (ValueError, TypeError):
        raise BackupError("keep: numbers of backups (last, daily, weekly, monthly)") from None
    if not any(keep.values()):
        keep["last"] = 1
    try:
        verify_days = max(0, min(365, int(d.get("verify_days", 30))))
    except (ValueError, TypeError):
        verify_days = 30
    out = {"id": str(d.get("id") or secrets.token_hex(4)) if keep_id else secrets.token_hex(4),
           "name": str(d.get("name") or "").strip()[:80] or os.path.basename(target.rstrip("/:")) or target,
           "target": target, "contents": contents, "schedule": sch, "keep": keep, "verify_days": verify_days,
           "enabled": bool(d.get("enabled", True))}
    return out


def destinations() -> List[Dict[str, Any]]:
    try:
        raw = json.loads(_settings_path().read_text()).get("destinations") or []
    except (OSError, ValueError, AttributeError):
        return []
    out = []
    for d in raw:
        try:
            out.append(clean_destination(d))
        except BackupError:
            continue
    return out


def save_destinations(ds: List[Dict[str, Any]]) -> None:
    p = _settings_path()
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_suffix(".tmp")
    tmp.write_text(json.dumps({"destinations": ds}, indent=2, ensure_ascii=False))
    os.replace(tmp, p)


def destination(dest_id: str) -> Dict[str, Any]:
    d = next((x for x in destinations() if x["id"] == dest_id), None)
    if d is None:
        raise LookupError(f"no backup place {dest_id}")
    return d


# --------------------------------------------------------------------------- state here
def _state() -> sqlite3.Connection:
    S.HOME.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(str(S.HOME / "backup.db"), timeout=30)
    con.executescript(
        "CREATE TABLE IF NOT EXISTS pieces (dest TEXT NOT NULL, name TEXT NOT NULL, PRIMARY KEY (dest, name)) "
        "WITHOUT ROWID;"
        "CREATE TABLE IF NOT EXISTS files (key_id TEXT NOT NULL, path TEXT NOT NULL, size INTEGER, mtime_ns INTEGER, "
        "pieces TEXT, PRIMARY KEY (key_id, path));"
        "CREATE TABLE IF NOT EXISTS meta (dest TEXT NOT NULL, key TEXT NOT NULL, value TEXT, PRIMARY KEY (dest, key));")
    return con


def _get(con: sqlite3.Connection, dest: str, key: str, default: Any = None) -> Any:
    row = con.execute("SELECT value FROM meta WHERE dest = ? AND key = ?", (dest, key)).fetchone()
    return json.loads(row[0]) if row and row[0] is not None else default


def _put(con: sqlite3.Connection, dest: str, key: str, value: Any) -> None:
    con.execute("INSERT INTO meta(dest, key, value) VALUES (?, ?, ?) ON CONFLICT(dest, key) DO UPDATE SET "
                "value = excluded.value", (dest, key, json.dumps(value)))
    con.commit()


def _known(con: sqlite3.Connection, dest: str, names: Iterable[str]) -> Set[str]:
    have: Set[str] = set()
    uniq = sorted(set(names))
    for i in range(0, len(uniq), 900):
        part = uniq[i:i + 900]
        have.update(r[0] for r in con.execute(
            f"SELECT name FROM pieces WHERE dest = ? AND name IN ({','.join('?' * len(part))})", [dest, *part]))
    return have


class _Busy:
    """One backup or restore at a time on this machine."""

    def __init__(self):
        self.path = S.HOME / "backup.lock"

    def __enter__(self):
        import fcntl
        S.HOME.mkdir(parents=True, exist_ok=True)
        self.f = open(self.path, "a")
        try:
            fcntl.flock(self.f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            self.f.close()
            raise BackupError("a backup (or a restore) is under way already") from None
        return self

    def __exit__(self, *exc):
        import fcntl
        fcntl.flock(self.f, fcntl.LOCK_UN)
        self.f.close()


# --------------------------------------------------------------------------- what goes in
def _catalogue_path(cfg: Any) -> Optional[Path]:
    db = getattr(cfg, "db", "") or ""
    return Path(db).expanduser() if db else None


def gather(cfg: Any, contents: Sequence[str], work: Path, sonic_backup: Optional[Callable[[Path], None]] = None,
           log: Log = lambda m: None) -> List[Dict[str, Any]]:
    """What a backup holds: [{name, kind, src (here, to read), path (where it goes back: files), size, mtime_ns}].
    The catalogue and settings are copied as they are now (consistent); files are read where they are."""
    out: List[Dict[str, Any]] = []
    db = _catalogue_path(cfg)
    if "catalogue" in contents and db is not None and db.is_file():
        from . import offsite
        for name, f in offsite.freeze(cfg, work / "catalogue", sonic_backup, log):
            st = f.stat()
            out.append({"name": f"catalogue/{name}", "kind": "catalogue", "src": f, "size": st.st_size,
                        "mtime_ns": st.st_mtime_ns})
    if "settings" in contents:
        where = work / "settings"
        picked: List[Tuple[str, Path]] = [(n, S.HOME / n) for n in SETTINGS_FILES]
        if S.CONFIG_FILE.parent != S.HOME:
            picked.append(("config.yml", S.CONFIG_FILE))
        for d in SETTINGS_DIRS:
            if (S.HOME / d).is_dir():
                picked += [(f.relative_to(S.HOME).as_posix(), f) for f in sorted((S.HOME / d).rglob("*")) if f.is_file()]
        for rel, f in picked:
            if f.is_file():
                dest = where / rel
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(f, dest)
                st = dest.stat()
                out.append({"name": f"settings/{rel}", "kind": "settings", "src": dest, "size": st.st_size,
                            "mtime_ns": st.st_mtime_ns})
    if db is not None and db.is_file() and ("transcripts" in contents or "recordings" in contents):
        con = sqlite3.connect(f"{db.resolve().as_uri()}?mode=ro", uri=True, timeout=60)
        try:
            files: List[Tuple[str, str]] = []
            if "recordings" in contents:
                files += [("recordings", r[0]) for r in con.execute("SELECT path FROM media ORDER BY id")]
            if "transcripts" in contents:
                for (raw,) in con.execute("SELECT outputs FROM results WHERE outputs IS NOT NULL AND outputs != ''"):
                    try:
                        files += [("transcripts", str(p)) for p in json.loads(raw) or []]
                    except (ValueError, TypeError):
                        continue
        finally:
            con.close()
        seen: Set[str] = set()
        for kind, path in files:
            if not path or path in seen or not path.startswith("/"):
                continue
            seen.add(path)
            try:
                st = os.stat(path)
            except OSError:
                continue  # (on a remote, or gone: what's here is backed up)
            if not os.path.isfile(path):
                continue
            out.append({"name": f"{kind}/{len(seen)}", "kind": kind, "src": Path(path), "path": path,
                        "size": st.st_size, "mtime_ns": st.st_mtime_ns})
    return out


# --------------------------------------------------------------------------- making one
def _ensure_place(t: Target, keys_doc: Dict[str, Any], key_id: str, folder: str) -> None:
    """The place's marker and keys: written when missing; a place with other keys is refused."""
    raw = t.read(f"{folder}/keys.json")
    if raw is not None:
        try:
            there = json.loads(raw)
        except ValueError:
            raise BackupError(f"{t.at(folder)}/keys.json can't be read") from None
        if there.get("key_id") != key_id:
            raise BackupError(f"{t.at(folder)} holds backups made with another key: pick another place, or restore "
                              "from it with its passphrase")
        if there == keys_doc:
            return
    t.write(f"{folder}/keys.json", json.dumps(keys_doc, indent=1).encode())
    t.write(f"{folder}/pytts-backup.json", json.dumps({"format": FORMAT, "key_id": key_id, "machine": machine(),
                                                      "host": socket.gethostname()}).encode())


def take(cfg: Any, dest: Dict[str, Any], log: Log = lambda m: None,
         sonic_backup: Optional[Callable[[Path], None]] = None,
         progress: Optional[Callable[[int, int], None]] = None) -> Dict[str, Any]:
    """A backup to this place now: what's new is sent, the list of what it holds is written, old backups go as
    the place keeps them. Returns what it was."""
    from . import __version__
    if ready():
        raise BackupError(ready())
    have = local()
    keys = local_keys()
    if have is None or keys is None:
        raise BackupError("set a passphrase first (Backups): the backups are encrypted with a key it locks")
    t = Target(cfg, dest["target"])
    folder = machine()
    with _Busy():
        con = _state()
        did = dest["id"]
        try:
            _ensure_place(t, have["doc"], keys.key_id, folder)
            root = S.CACHE_DIR / "backup" / did
            work, stage = root / "work", root / "stage"
            for d in (work, stage):
                shutil.rmtree(d, ignore_errors=True)
                d.mkdir(parents=True)
            t0 = time.time()
            try:
                entries = gather(cfg, dest["contents"], work, sonic_backup, log)
                made = time.time()
                total_bytes = sum(e["size"] for e in entries)
                done = new = sent = 0
                staged_bytes = 0
                staged: Set[str] = set()
                sent_names: List[str] = []

                def flush() -> None:
                    nonlocal staged_bytes
                    if t.remote and staged:
                        t.send(stage, f"{folder}/chunks")
                        shutil.rmtree(stage, ignore_errors=True)
                        stage.mkdir(parents=True)
                    if staged:
                        con.executemany("INSERT OR IGNORE INTO pieces(dest, name) VALUES (?, ?)",
                                        [(did, n) for n in sorted(staged)])
                        con.commit()
                        sent_names.extend(staged)
                        staged.clear()
                    staged_bytes = 0

                listed: List[Dict[str, Any]] = []
                for e in entries:
                    names: Optional[List[str]] = None
                    reusable = e["kind"] in ("recordings", "transcripts")
                    if reusable:
                        row = con.execute("SELECT size, mtime_ns, pieces FROM files WHERE key_id = ? AND path = ?",
                                          (keys.key_id, e["path"])).fetchone()
                        if row and row[0] == e["size"] and row[1] == e["mtime_ns"]:
                            names = json.loads(row[2])
                            if _known(con, did, names) != set(names):
                                names = None  # (some aren't at this place yet: read it again)
                    if names is None:
                        names = []
                        try:
                            with open(e["src"], "rb") as fh:
                                while True:
                                    b = fh.read(CHUNK)
                                    if not b:
                                        break
                                    n = keys.name(b)
                                    names.append(n)
                                    if n in staged or _known(con, did, [n]):
                                        continue
                                    blob = keys.seal(b, n)
                                    if t.remote:
                                        p = stage / _piece(n)
                                        p.parent.mkdir(parents=True, exist_ok=True)
                                        p.write_bytes(blob)
                                    else:
                                        t.write(f"{folder}/chunks/{_piece(n)}", blob)
                                    staged.add(n)
                                    staged_bytes += len(blob)
                                    new += len(b)
                                    sent += len(blob)
                                    if staged_bytes >= BATCH:
                                        flush()
                        except OSError as ex:
                            if e["kind"] in ("catalogue", "settings"):
                                raise BackupError(f"{e['src']}: {ex}") from None
                            log(f"backup: {e['src']} left out ({ex})")
                            continue
                        if reusable:
                            con.execute("INSERT INTO files(key_id, path, size, mtime_ns, pieces) VALUES (?, ?, ?, ?, ?) "
                                        "ON CONFLICT(key_id, path) DO UPDATE SET size = excluded.size, "
                                        "mtime_ns = excluded.mtime_ns, pieces = excluded.pieces",
                                        (keys.key_id, e["path"], e["size"], e["mtime_ns"], json.dumps(names)))
                    done += e["size"]
                    if progress:
                        progress(done, total_bytes)
                    item = {k: e[k] for k in ("name", "kind", "size", "mtime_ns") if k in e}
                    if e.get("path"):
                        item["path"] = e["path"]
                    item["chunks"] = names
                    listed.append(item)
                flush()
                con.commit()
                taken = set(snapshots(cfg, dest["target"], folder))
                while time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(made)) in taken:
                    made += 1  # (two in the same second: the second's name is the next second's)
                name = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(made))
                counts = {k: sum(1 for x in listed if x["kind"] == k) for k in CONTENTS}
                manifest = {"format": FORMAT, "pytts": __version__, "host": socket.gethostname(), "machine": folder,
                            "made": made, "chunk": CHUNK, "contents": list(dest["contents"]), "counts": counts,
                            "bytes": total_bytes, "new": new, "sent": sent, "seconds": round(time.time() - t0, 1),
                            "files": listed}
                t.write(f"{folder}/snapshots/{name}.bin", keys.seal(json.dumps(manifest).encode(), f"manifest {name}"))
                last = {"name": name, "at": made, "bytes": total_bytes, "sent": sent, "new": new,
                        "files": len(listed), "counts": counts, "seconds": manifest["seconds"]}
                _put(con, did, "last", last)
                _put(con, did, "error", None)
                try:
                    pruned = prune(cfg, dest, con, log)
                except Exception as ex:  # the backup is there: old ones go next time
                    log(f"backup: couldn't remove old backups ({type(ex).__name__}: {ex})")
                    pruned = 0
                return {"taken": True, "place": t.at(folder), **last, "pruned": pruned}
            except Exception as ex:
                _put(con, did, "error", {"at": time.time(), "error": f"{type(ex).__name__}: {ex}"[:500]})
                raise
            finally:
                shutil.rmtree(root, ignore_errors=True)
        finally:
            con.close()


# --------------------------------------------------------------------------- the backups there
def snapshots(cfg: Any, target: str, folder: str = "") -> List[str]:
    """The backups of a machine's folder at a place (default: this one's), newest first."""
    t = Target(cfg, target)
    folder = folder or machine()
    return sorted((f[:-4] for f in t.files(f"{folder}/snapshots") if f.endswith(".bin") and "/" not in f),
                  reverse=True)


def machines(cfg: Any, target: str) -> List[Dict[str, Any]]:
    """The computers with backups at a place: [{machine, host, newest}]."""
    t = Target(cfg, target)
    out = []
    for d in t.dirs():
        raw = t.read(f"{d}/pytts-backup.json")
        if raw is None:
            continue
        try:
            info = json.loads(raw)
        except ValueError:
            continue
        names = snapshots(cfg, target, d)
        out.append({"machine": d, "host": info.get("host") or d, "key_id": info.get("key_id"),
                    "newest": names[0] if names else None, "count": len(names)})
    return out


def open_place(cfg: Any, target: str, folder: str = "", passphrase: str = "", recovery: str = "") -> Keys:
    """The key for a machine's backups at a place: this computer's own when it's the same, else the passphrase's
    or the recovery key's."""
    t = Target(cfg, target)
    folder = folder or machine()
    raw = t.read(f"{folder}/keys.json")
    if raw is None:
        raise BackupError(f"no backups at {t.at(folder)}")
    doc = json.loads(raw)
    mine = local_keys()
    if mine is not None and mine.key_id == doc.get("key_id") and not passphrase and not recovery:
        return mine
    return unlock(doc, passphrase, recovery)


def manifest(cfg: Any, target: str, name: str, keys: Keys, folder: str = "") -> Dict[str, Any]:
    t = Target(cfg, target)
    folder = folder or machine()
    raw = t.read(f"{folder}/snapshots/{name}.bin")
    if raw is None:
        raise BackupError(f"no backup {name} at {t.at(folder)}")
    m = json.loads(keys.open(raw, f"manifest {name}"))
    if m.get("format") != FORMAT:
        raise BackupError(f"backup {name} was made by a newer pytts (format {m.get('format')})")
    return m


def _stamp(name: str) -> datetime:
    return datetime.strptime(name, "%Y%m%dT%H%M%SZ")


def kept(names: Sequence[str], keep: Dict[str, int], now: Optional[datetime] = None) -> Set[str]:
    """Which backups stay: the last N, and the newest of each of the last days, weeks and months."""
    names = sorted(names, reverse=True)
    out: Set[str] = set(names[:keep.get("last", 0)])
    for period, n in (("daily", keep.get("daily", 0)), ("weekly", keep.get("weekly", 0)),
                      ("monthly", keep.get("monthly", 0))):
        buckets: List[str] = []
        for name in names:
            d = _stamp(name)
            b = (d.strftime("%Y-%m-%d") if period == "daily" else
                 "%d-%02d" % d.isocalendar()[:2] if period == "weekly" else d.strftime("%Y-%m"))
            if b not in buckets:
                buckets.append(b)
                if len(buckets) > n:
                    break
                out.add(name)
    return out or set(names[:1])


def prune(cfg: Any, dest: Dict[str, Any], con: sqlite3.Connection, log: Log = lambda m: None) -> int:
    """Old backups go as the place keeps them; pieces no kept backup names go (after a prune, and weekly)."""
    keys = local_keys()
    t = Target(cfg, dest["target"])
    folder = machine()
    names = snapshots(cfg, dest["target"], folder)
    stay = kept(names, dest["keep"])
    gone = [n for n in names if n not in stay]
    t.delete(f"{folder}/snapshots", [f"{n}.bin" for n in gone])
    did = dest["id"]
    if keys is None or not (gone or time.time() - float(_get(con, did, "gc_at", 0) or 0) > GC_EVERY):
        return len(gone)
    named: Set[str] = set()
    for n in stay:
        for f in manifest(cfg, dest["target"], n, keys, folder)["files"]:
            named.update(f["chunks"])
    there = {Path(p).name: p for p in t.files(f"{folder}/chunks")}
    extra = [p for h, p in there.items() if h not in named]
    if extra and named:  # (never everything: an empty answer about what's named isn't a reason)
        t.delete(f"{folder}/chunks", extra)
        log(f"backup: {len(extra)} piece{'s' * (len(extra) != 1)} no kept backup uses removed")
    con.execute("DELETE FROM pieces WHERE dest = ?", (did,))
    con.executemany("INSERT OR IGNORE INTO pieces(dest, name) VALUES (?, ?)", [(did, h) for h in there if h in named])
    con.commit()
    _put(con, did, "gc_at", time.time())
    return len(gone)


def verify(cfg: Any, dest: Dict[str, Any], sample: Optional[int] = 50, log: Log = lambda m: None) -> Dict[str, Any]:
    """The newest backup checked: every piece it names is there, and `sample` of them (None: all) open and match
    their names. Kept in the status; a problem raises."""
    keys = local_keys()
    if keys is None:
        raise BackupError("set a passphrase first")
    t = Target(cfg, dest["target"])
    folder = machine()
    con = _state()
    did = dest["id"]
    try:
        names = snapshots(cfg, dest["target"], folder)
        if not names:
            raise BackupError("no backups there yet")
        m = manifest(cfg, dest["target"], names[0], keys, folder)
        needed = sorted({h for f in m["files"] for h in f["chunks"]})
        there = {Path(p).name for p in t.files(f"{folder}/chunks")}
        missing = [h for h in needed if h not in there]
        pick = needed if sample is None else random.sample(needed, min(sample, len(needed)))
        bad: List[str] = []
        tmp = S.CACHE_DIR / "backup" / f"verify-{did}"
        shutil.rmtree(tmp, ignore_errors=True)
        tmp.mkdir(parents=True)
        try:
            for i in range(0, len(pick), 500):
                part = [h for h in pick[i:i + 500] if h in there]
                if t.remote and part:
                    t.fetch(f"{folder}/chunks", [_piece(h) for h in part], tmp)
                for h in part:
                    src = (tmp / _piece(h)) if t.remote else Path(t.at(f"{folder}/chunks/{_piece(h)}"))
                    try:
                        if keys.name(keys.open(src.read_bytes(), h)) != h:
                            bad.append(h)
                    except (OSError, BackupError, zlib.error):
                        bad.append(h)
                shutil.rmtree(tmp, ignore_errors=True)
                tmp.mkdir(parents=True)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
        result = {"at": time.time(), "backup": names[0], "pieces": len(needed), "checked": len(pick),
                  "missing": len(missing), "damaged": len(bad), "full": sample is None,
                  "ok": not missing and not bad}
        _put(con, did, "verify", result)
        if missing or bad:  # forgotten here, so the next backup sends them again
            con.executemany("DELETE FROM pieces WHERE dest = ? AND name = ?", [(did, h) for h in missing + bad])
            con.commit()
            raise BackupError(f"backup {names[0]} at {t.at(folder)}: {len(missing)} pieces missing, {len(bad)} damaged "
                              "(the next backup sends them again)")
        return result
    finally:
        con.close()


def status(cfg: Any) -> Dict[str, Any]:
    """The key, and each place: when it last backed up, what it sent, when it's next, the last check."""
    con = _state()
    try:
        out = []
        for d in destinations():
            out.append({**d, "last": _get(con, d["id"], "last"), "error": _get(con, d["id"], "error"),
                        "verify": _get(con, d["id"], "verify"), "next": next_at(d, _get(con, d["id"], "last")),
                        "remote": is_remote(d["target"])})
    finally:
        con.close()
    have = local()
    return {"ready": ready(), "key": {"set": have is not None, "key_id": have.get("key_id") if have else None},
            "machine": machine(), "destinations": out, "pending": pending()}


def next_at(dest: Dict[str, Any], last: Optional[Dict[str, Any]], now: Optional[float] = None) -> Optional[float]:
    """When this place's next backup is due (None: only when you say)."""
    sch = dest["schedule"]
    if not dest.get("enabled", True) or sch["kind"] == "manual":
        return None
    after = float((last or {}).get("at") or 0)
    now = now or time.time()
    if sch["kind"] == "hours":
        return after + sch["hours"] * 3600 if after else now
    h, m = map(int, sch["at"].split(":"))
    base = datetime.fromtimestamp(max(after, now - 7 * 86400) if after else now)
    when = base.replace(hour=h, minute=m, second=0, microsecond=0)
    if sch["kind"] == "weekly":
        when += timedelta(days=(sch["day"] - when.weekday()) % 7)
        step = timedelta(days=7)
    else:
        step = timedelta(days=1)
    while when.timestamp() <= after:
        when += step
    return when.timestamp()


def due(dest: Dict[str, Any], now: Optional[float] = None) -> bool:
    con = _state()
    try:
        last, err = _get(con, dest["id"], "last"), _get(con, dest["id"], "error") or {}
    finally:
        con.close()
    now = now or time.time()
    if now - float(err.get("at") or 0) < 3600:
        return False  # failed lately: not again at once
    at = next_at(dest, last, now)
    return at is not None and at <= now


def verify_due(dest: Dict[str, Any], now: Optional[float] = None) -> bool:
    if not dest.get("verify_days"):
        return False
    con = _state()
    try:
        last, v = _get(con, dest["id"], "last"), _get(con, dest["id"], "verify") or {}
    finally:
        con.close()
    return bool(last) and (now or time.time()) - float(v.get("at") or 0) >= dest["verify_days"] * 86400


# --------------------------------------------------------------------------- restoring
def restore(cfg: Any, target: str, keys: Keys, name: str = "", folder: str = "",
            what: Sequence[str] = CONTENTS, to: str = "", overwrite: bool = False,
            log: Log = lambda m: None, progress: Optional[Callable[[int, int], None]] = None) -> Dict[str, Any]:
    """A backup (the newest, or the one named) put back: recordings and transcript files where they were (or
    under `to`: its folders as they were), the ones there left alone unless overwrite; the catalogue and settings
    made ready to go in place when pytts api next starts (pending()), or now with `now_in_place`."""
    folder = folder or machine()
    names = snapshots(cfg, target, folder)
    if not names:
        raise BackupError(f"no backups at {Target(cfg, target).at(folder)}")
    pick = name or names[0]
    if pick not in names:
        raise BackupError(f"no backup {pick} there (newest: {names[0]})")
    m = manifest(cfg, target, pick, keys, folder)
    t = Target(cfg, target)
    chosen = [f for f in m["files"] if f["kind"] in what]
    staging = S.HOME / PENDING
    whole = S.CACHE_DIR / "backup" / "restore"
    shutil.rmtree(whole, ignore_errors=True)
    if any(f["kind"] in ("catalogue", "settings") for f in chosen):
        shutil.rmtree(staging, ignore_errors=True)
    put = skipped = 0
    total = sum(f["size"] for f in chosen)
    done = 0
    with _Busy():
        for f in chosen:
            if f["kind"] in ("catalogue", "settings"):
                dest = staging / f["name"]
            else:
                original = Path(f["path"])
                dest = (Path(to).expanduser() / original.relative_to("/")) if to else original
                if dest.exists() and not overwrite:
                    try:
                        st = dest.stat()
                        if st.st_size == f["size"]:
                            skipped += 1
                            done += f["size"]
                            continue
                    except OSError:
                        pass
                    skipped += 1
                    done += f["size"]
                    log(f"restore: {dest} is there already, left as it is")
                    continue
            dest.parent.mkdir(parents=True, exist_ok=True)
            part = dest.with_name(dest.name + ".restoring")
            with open(part, "wb") as out:
                for i in range(0, len(f["chunks"]), 256):
                    batch = f["chunks"][i:i + 256]
                    if t.remote:
                        whole.mkdir(parents=True, exist_ok=True)
                        need = [h for h in dict.fromkeys(batch) if not (whole / _piece(h)).exists()]
                        if need:
                            t.fetch(f"{folder}/chunks", [_piece(h) for h in need], whole)
                    for h in batch:
                        src = (whole / _piece(h)) if t.remote else Path(t.at(f"{folder}/chunks/{_piece(h)}"))
                        try:
                            b = keys.open(src.read_bytes(), h)
                        except FileNotFoundError:
                            raise BackupError(f"a piece of {f.get('path') or f['name']} is missing at the place") from None
                        if keys.name(b) != h:
                            raise BackupError(f"a piece of {f.get('path') or f['name']} doesn't match its name")
                        out.write(b)
            got = part.stat().st_size
            if got != f["size"]:
                part.unlink(missing_ok=True)
                raise BackupError(f"{f.get('path') or f['name']} came back {got} bytes, not {f['size']}")
            os.replace(part, dest)
            if f.get("mtime_ns"):
                try:
                    os.utime(dest, ns=(f["mtime_ns"], f["mtime_ns"]))
                except OSError:
                    pass
            put += 1
            done += f["size"]
            if progress:
                progress(done, total)
        shutil.rmtree(whole, ignore_errors=True)
    staged = [f["name"] for f in chosen if f["kind"] in ("catalogue", "settings")]
    if staged:
        (staging / "restore.json").write_text(json.dumps({"backup": pick, "machine": folder, "target": target,
                                                          "at": time.time(), "files": staged}))
    return {"restored": pick, "machine": folder, "files": put, "skipped": skipped, "bytes": total,
            "pending": bool(staged), "made": m.get("made"), "host": m.get("host")}


def pending() -> Optional[Dict[str, Any]]:
    """A restored catalogue or settings waiting to go in place (when pytts api starts)."""
    try:
        return json.loads((S.HOME / PENDING / "restore.json").read_text())
    except (OSError, ValueError):
        return None


def apply_pending(cfg: Any, log: Log = lambda m: None) -> Optional[Dict[str, Any]]:
    """Put a restored catalogue and settings in place (pytts api starting: nothing has the catalogue open). What
    was there is moved aside (<name>.before-restore-<time>)."""
    from . import prints as P
    from . import sonic as SN
    info = pending()
    if info is None:
        return None
    staging = S.HOME / PENDING
    db = _catalogue_path(cfg)
    stamp = time.strftime("%Y%m%d-%H%M%S")
    aside: List[str] = []

    def away(target: Path) -> None:
        moved, n = target.with_name(f"{target.name}.before-restore-{stamp}"), 2
        while moved.exists() or moved.is_symlink():
            moved, n = target.with_name(f"{target.name}.before-restore-{stamp}-{n}"), n + 1
        os.replace(target, moved)
        aside.append(str(moved))

    def put(src: Path, target: Path) -> None:
        if not src.exists():
            return
        if target.exists() or target.is_symlink():
            away(target)
        target.parent.mkdir(parents=True, exist_ok=True)
        os.replace(src, target)

    cat = staging / "catalogue"
    if (cat / "catalog.db").exists() and db is not None:
        for suffix in ("-wal", "-shm"):
            j = db.with_name(db.name + suffix)
            if j.exists():
                away(j)
        put(cat / "catalog.db", db)
        put(cat / "prints", P.path_for(str(db)))
        so = SN.folder(cfg)
        if (cat / "sonic" / "state.db").exists():
            put(cat / "sonic" / "state.db", so / "state.db")
            put(cat / "sonic", so / "restore")
        elif (so / "state.db").exists():
            away(so / "state.db")
        put(cat / "rag", S.HOME / "lancedb")
    conf = staging / "settings"
    if conf.is_dir():
        for f in sorted(p for p in conf.rglob("*") if p.is_file()):
            rel = f.relative_to(conf)
            put(f, S.CONFIG_FILE if rel.as_posix() == "config.yml" else S.HOME / rel)
    shutil.rmtree(staging, ignore_errors=True)
    log(f"restore: backup {info.get('backup')} put in place" + (f"; moved aside: {', '.join(aside)}" if aside else ""))
    return {**info, "moved_aside": aside}


# --------------------------------------------------------------------------- in the web app
class Backups:
    """In the web app: each place's backup when it's due, its check when that's due, and either on demand. `tell`
    gets (kind, title, body) for the notifications."""

    def __init__(self, cfg: Any, log: Log, engine: Callable[[], Any] = lambda: None,
                 paused: Callable[[], bool] = lambda: False,
                 tell: Callable[[str, str, str], None] = lambda kind, title, body: None, every: float = 60):
        self.cfg, self.log, self.engine, self.paused, self.tell, self.every = cfg, log, engine, paused, tell, every
        self.task: Any = None
        self.running: Optional[str] = None

    def start(self) -> None:
        import asyncio
        if self.task is None or self.task.done():
            self.task = asyncio.ensure_future(self.loop())

    async def stop(self) -> None:
        import asyncio
        from . import storage as ST
        ST.stop_running("backup")
        if self.task is not None and not self.task.done():
            self.task.cancel()
            try:
                await self.task
            except (asyncio.CancelledError, Exception):
                pass

    def _sonic(self, loop: Any) -> Optional[Callable[[Path], None]]:
        import asyncio
        eng = self.engine()
        if eng is None or getattr(eng, "state", "") != "running":
            return None

        def backup(dest: Path) -> None:
            asyncio.run_coroutine_threadsafe(eng.backup(dest), loop).result(timeout=1800)
        return backup

    async def now(self, dest: Dict[str, Any], log: Optional[Log] = None,
                  progress: Optional[Callable[[int, int], None]] = None) -> Dict[str, Any]:
        import asyncio
        loop = asyncio.get_running_loop()
        say = log or self.log

        def safe(m: str) -> None:
            loop.call_soon_threadsafe(say, m)
        self.running = dest["id"]
        try:
            r = await asyncio.to_thread(take, self.cfg, dest, safe, self._sonic(loop), progress)
            mb = r.get("sent", 0) / 1e6
            self.tell("backup_done", f"Backed up to {dest['name']}",
                      f"{r.get('files', 0)} files, {mb:.1f} MB sent" + (f", {r['pruned']} old ones removed"
                                                                       if r.get("pruned") else ""))
            return r
        except Exception as e:
            self.tell("backup_failed", f"The backup to {dest['name']} failed", f"{e}"[:300])
            raise
        finally:
            self.running = None

    async def check(self, dest: Dict[str, Any], full: bool = False) -> Dict[str, Any]:
        import asyncio
        try:
            return await asyncio.to_thread(verify, self.cfg, dest, None if full else 50)
        except Exception as e:
            self.tell("backup_failed", f"The check of {dest['name']}'s backups found a problem", f"{e}"[:300])
            raise

    async def loop(self) -> None:
        import asyncio
        while True:
            try:
                if not self.paused() and self.running is None and local() is not None and not ready():
                    for d in destinations():
                        if await asyncio.to_thread(due, d):
                            try:
                                await self.now(d)
                            except Exception as e:  # noted in the status, told, tried again in an hour
                                self.log(f"backup to {d['name']}: {type(e).__name__}: {e}")
                        elif await asyncio.to_thread(verify_due, d):
                            try:
                                await self.check(d)
                            except Exception as e:
                                self.log(f"checking {d['name']}: {type(e).__name__}: {e}")
            except asyncio.CancelledError:
                raise
            except Exception as e:  # noqa: BLE001
                self.log(f"backups: {type(e).__name__}: {e}")
            await asyncio.sleep(self.every)
