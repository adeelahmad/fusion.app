"""Everything the filesystem says about a recording, kept when it's catalogued: its inode and device (hard links
share them), link count, owner and group (ids and names), permissions, flags (macOS / BSD), times to the
nanosecond, block use, the symlink the path may be and where it really is, its mount point, its extended
attributes (macOS: Finder tags, where it was downloaded from, quarantine; Linux: user.* and the like) and, on
macOS, its Spotlight attributes. A recording fetched from an rclone remote also keeps what the remote says of
it (rclone lsjson --stat --metadata).

One row per recording in media_fs (made when first needed): its inode and device as columns, the rest as JSON."""

import base64
import datetime
import json
import math
import os
import plistlib
import shutil
import stat as S
import subprocess
import sys
import time
from typing import Any, Dict, List, Optional

SCHEMA = """
CREATE TABLE IF NOT EXISTS media_fs (
  media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE, inode INTEGER, device INTEGER,
  data TEXT, at REAL);
CREATE INDEX IF NOT EXISTS media_fs_inode ON media_fs(device, inode);
"""
VALUE_MAX = 65536  # an attribute bigger than this (a resource fork) keeps only its size

FLAGS = [(0x1, "nodump"), (0x2, "uchg"), (0x4, "uappnd"), (0x8, "opaque"), (0x10, "uunlnk"), (0x20, "compressed"),
         (0x40, "tracked"), (0x80, "datavault"), (0x8000, "hidden"), (0x10000, "arch"), (0x20000, "schg"),
         (0x40000, "sappnd"), (0x80000, "restricted"), (0x100000, "sunlnk"), (0x200000, "snapshot"),
         (0x800000, "firmlink"), (0x40000000, "dataless")]


def _kind(mode: int) -> str:
    for test, name in ((S.S_ISREG, "file"), (S.S_ISDIR, "directory"), (S.S_ISLNK, "symlink"), (S.S_ISSOCK, "socket"),
                       (S.S_ISFIFO, "fifo"), (S.S_ISBLK, "block device"), (S.S_ISCHR, "char device")):
        if test(mode):
            return name
    return "other"


def _user(uid: int) -> Optional[str]:
    try:
        import pwd
        return pwd.getpwuid(uid).pw_name
    except (KeyError, ImportError, OverflowError):
        return None


def _group(gid: int) -> Optional[str]:
    try:
        import grp
        return grp.getgrgid(gid).gr_name
    except (KeyError, ImportError, OverflowError):
        return None


def _stat(st: os.stat_result) -> Dict[str, Any]:
    out: Dict[str, Any] = {
        "type": _kind(st.st_mode), "inode": st.st_ino, "device": st.st_dev,
        "device_major": os.major(st.st_dev), "device_minor": os.minor(st.st_dev), "links": st.st_nlink,
        "mode": st.st_mode, "permissions": S.filemode(st.st_mode), "uid": st.st_uid, "user": _user(st.st_uid),
        "gid": st.st_gid, "group": _group(st.st_gid), "size": st.st_size, "blocks": getattr(st, "st_blocks", None),
        "block_size": getattr(st, "st_blksize", None), "rdev": getattr(st, "st_rdev", None),
        "atime_ns": st.st_atime_ns, "mtime_ns": st.st_mtime_ns, "ctime_ns": st.st_ctime_ns}
    if getattr(st, "st_birthtime", None) is not None:
        out["birthtime"] = st.st_birthtime
    flags = getattr(st, "st_flags", None)
    if flags is not None:
        out["flags"] = flags
        out["flag_names"] = [name for bit, name in FLAGS if flags & bit]
    return out


def _plain(v: Any) -> Any:
    """A plist's values as JSON holds them: dates as ISO text (UTC), bytes as base64."""
    if isinstance(v, dict):
        return {str(k): _plain(x) for k, x in v.items()}
    if isinstance(v, (list, tuple)):
        return [_plain(x) for x in v]
    if isinstance(v, (bytes, bytearray)):
        return {"base64": base64.b64encode(bytes(v)).decode()}
    if isinstance(v, datetime.datetime):
        return v.strftime("%Y-%m-%dT%H:%M:%SZ")
    if isinstance(v, plistlib.UID):
        return int(v.data)
    if isinstance(v, float) and not math.isfinite(v):
        return repr(v)
    return v


def _value(raw: bytes) -> Dict[str, Any]:
    out: Dict[str, Any] = {"size": len(raw)}
    if len(raw) > VALUE_MAX:
        return out
    if raw.startswith(b"bplist00"):
        try:
            out["plist"] = _plain(plistlib.loads(raw))
            return out
        except Exception:
            pass
    try:
        text = raw.decode("utf-8")
        if "\x00" not in text:
            out["text"] = text
            return out
    except UnicodeDecodeError:
        pass
    out["base64"] = base64.b64encode(raw).decode()
    return out


def _mac_xattrs(path: str) -> Dict[str, bytes]:
    """macOS: listxattr / getxattr from libc (Python's os has them on Linux only)."""
    import ctypes
    libc = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
    libc.listxattr.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_size_t, ctypes.c_int]
    libc.listxattr.restype = ctypes.c_ssize_t
    libc.getxattr.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_uint32,
                              ctypes.c_int]
    libc.getxattr.restype = ctypes.c_ssize_t
    p = os.fsencode(path)
    n = libc.listxattr(p, None, 0, 0)
    if n <= 0:
        return {}
    buf = ctypes.create_string_buffer(n)
    n = libc.listxattr(p, buf, n, 0)
    out: Dict[str, bytes] = {}
    for name in buf.raw[:max(0, n)].split(b"\x00"):
        if not name:
            continue
        size = libc.getxattr(p, name, None, 0, 0, 0)
        if size < 0:
            continue
        if size > VALUE_MAX:
            out[os.fsdecode(name)] = b"\x00" * size  # (only its size is kept)
            continue
        val = ctypes.create_string_buffer(max(1, size))
        got = libc.getxattr(p, name, val, size, 0, 0)
        if got >= 0:
            out[os.fsdecode(name)] = val.raw[:got]
    return out


def _xattrs(path: str) -> Dict[str, bytes]:
    if hasattr(os, "listxattr"):
        out = {}
        for name in os.listxattr(path):
            try:
                out[name] = os.getxattr(path, name)
            except OSError:
                continue
        return out
    if sys.platform == "darwin":
        return _mac_xattrs(path)
    return {}


def _spotlight(path: str) -> Optional[Dict[str, Any]]:
    """macOS: every Spotlight attribute of the file (mdls)."""
    if sys.platform != "darwin" or not shutil.which("mdls"):
        return None
    try:
        p = subprocess.run(["mdls", "-plist", "-", path], capture_output=True, timeout=15, stdin=subprocess.DEVNULL)
        if p.returncode != 0 or not p.stdout.strip():
            return None
        return _plain(plistlib.loads(p.stdout))
    except (OSError, subprocess.TimeoutExpired, plistlib.InvalidFileException, ValueError):
        return None


def _mount(path: str) -> str:
    p = os.path.realpath(path)
    dev = os.stat(p).st_dev
    while True:
        parent = os.path.dirname(p)
        if parent == p:
            return p
        try:
            if os.stat(parent).st_dev != dev:
                return p
        except OSError:
            return p
        p = parent


def capture(path: Any) -> Dict[str, Any]:
    """What the filesystem says about the file at path (following a symlink to it; the link is told too)."""
    path = os.fspath(path)
    lst = os.lstat(path)
    st = os.stat(path) if S.S_ISLNK(lst.st_mode) else lst
    out: Dict[str, Any] = {"path": path, "realpath": os.path.realpath(path), **_stat(st)}
    if S.S_ISLNK(lst.st_mode):
        out["link"] = {"target": os.readlink(path), **_stat(lst)}
    try:
        out["mount"] = _mount(path)
    except OSError:
        pass
    try:
        attrs = _xattrs(path)
    except OSError as e:
        attrs, out["xattr_error"] = {}, str(e)
    out["xattrs"] = {k: _value(v) for k, v in sorted(attrs.items())}
    for name, key in (("com.apple.metadata:kMDItemWhereFroms", "where_from"),
                      ("com.apple.metadata:_kMDItemUserTags", "finder_tags")):
        got = out["xattrs"].get(name, {}).get("plist")
        if isinstance(got, list):
            out[key] = [x.split("\n")[0] if key == "finder_tags" and isinstance(x, str) else x for x in got]
    q = out["xattrs"].get("com.apple.quarantine", {}).get("text")
    if q:
        parts = q.split(";")
        out["quarantine"] = {"flags": parts[0], "agent": parts[2] if len(parts) > 2 else None,
                             "id": parts[3] if len(parts) > 3 else None}
        try:
            out["quarantine"]["when"] = int(parts[1], 16)
        except (IndexError, ValueError):
            pass
    spot = _spotlight(path)
    if spot is not None:
        out["spotlight"] = spot
    out["captured"] = time.time()
    return out


async def ensure_schema(store) -> None:
    await store.db.executescript(SCHEMA)


async def save(store, media_id: int, data: Dict[str, Any], commit: bool = True) -> None:
    """The file's filesystem facts (a remote's own, under "source", are kept when a new capture comes)."""
    await ensure_schema(store)
    old = await store._one("SELECT data FROM media_fs WHERE media_id = ?", (media_id,))
    if old and old["data"] and "source" not in data:
        try:
            src = json.loads(old["data"]).get("source")
        except (ValueError, AttributeError):
            src = None
        if src:
            data = {**data, "source": src}
    await store.db.execute(
        "INSERT INTO media_fs(media_id, inode, device, data, at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(media_id) DO "
        "UPDATE SET inode = excluded.inode, device = excluded.device, data = excluded.data, at = excluded.at",
        (media_id, data.get("inode"), data.get("device"), json.dumps(data, ensure_ascii=False), time.time()))
    if commit:
        await store.db.commit()


async def save_source(store, media_id: int, source: Dict[str, Any], commit: bool = True) -> None:
    """What a remote says of the recording (kept with the mirror copy's facts)."""
    await ensure_schema(store)
    old = await store._one("SELECT data FROM media_fs WHERE media_id = ?", (media_id,))
    try:
        data = json.loads(old["data"]) if old and old["data"] else {}
    except ValueError:
        data = {}
    data["source"] = source
    await store.db.execute(
        "INSERT INTO media_fs(media_id, inode, device, data, at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(media_id) DO "
        "UPDATE SET data = excluded.data, at = excluded.at",
        (media_id, data.get("inode"), data.get("device"), json.dumps(data, ensure_ascii=False), time.time()))
    if commit:
        await store.db.commit()


async def get(store, media_id: int, capture_now: bool = False) -> Dict[str, Any]:
    """A recording's filesystem facts; capture_now: read them again from the file (when it's here)."""
    m = await store._one("SELECT id, path, remote FROM media WHERE id = ?", (media_id,))
    if not m:
        raise KeyError("no such file")
    await ensure_schema(store)
    row = await store._one("SELECT data, at FROM media_fs WHERE media_id = ?", (media_id,))
    if capture_now:
        if not os.path.exists(m["path"]):
            raise LookupError(f"{m['path']} isn't here to read")
        await save(store, media_id, capture(m["path"]))
        row = await store._one("SELECT data, at FROM media_fs WHERE media_id = ?", (media_id,))
    data = None
    if row and row["data"]:
        try:
            data = json.loads(row["data"])
        except ValueError:
            data = None
    return {"media_id": media_id, "path": m["path"], "remote": m["remote"], "at": row["at"] if row else None,
            "fs": data}


def remote_stat(cfg: Any, uri: str) -> Optional[Dict[str, Any]]:
    """What an rclone remote says of one file (its metadata too, where the backend keeps any)."""
    from . import storage as ST
    try:
        got = ST.run(cfg, "lsjson", "--stat", "--metadata", uri, timeout=120, json_out=True)
    except Exception as e:
        return {"uri": uri, "error": str(e).strip().splitlines()[-1] if str(e).strip() else type(e).__name__,
                "captured": time.time()}
    return {"uri": uri, "stat": got, "captured": time.time()}
