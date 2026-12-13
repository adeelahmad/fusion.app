"""The catalogue and its indexes, kept in the store too: everything pytts knows - the catalogue (recordings,
transcripts, voices, notes, the changes other nodes pull), the index of what recordings sound like (prints), the
search engine's index (Sonic) and the collections' passages (RAG) - as snapshots another machine, or this one
after its disk dies, starts from (`pytts store restore`). The recordings and their transcripts are copied to the
default store already (copies.py), and played from there through rclone's caches when they aren't here.

A snapshot is files cut in 1 MiB chunks, each kept once under its SHA-256 (zlib-compressed) in
<place>/<machine>/chunks/ab/abcd..., and a manifest naming them in <place>/<machine>/snapshots/<time>.json;
<place> is snapshot_store, by default .pytts in the default store, and <machine> this computer's name and node
id. SQLite changes a catalogue in place, a page at a time, so most of its chunks are the last snapshot's and
only what changed is sent; the prints' runs never change (sent once). The catalogue is read with SQLite's backup
API, Sonic's index with its own TRIGGER backup (with what it says it holds), the prints with their writers held
off, so a snapshot is consistent while pytts works. rclone does the sending, with the remotes, transfers and
checks it's configured for (a crypt remote - a secure store - encrypts it all). The web app takes a snapshot when
something changed (snapshot_minutes) and keeps the newest snapshot_keep; chunks no kept snapshot names go."""

import hashlib
import json
import os
import shutil
import socket
import sqlite3
import time
import zlib
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Tuple

from . import settings as S

Log = Callable[[str], None]
CHUNK = 1 << 20
LAYOUT = 1
STATE = "offsite.db"     # in ~/.config/pytts: chunks known to be in each place, the last snapshot
GC_EVERY = 7 * 86400     # chunks no snapshot names: looked for this often (and after a prune)


class OffsiteError(RuntimeError):
    pass


# --------------------------------------------------------------------------- #
# Where
# --------------------------------------------------------------------------- #
def place(cfg: Any) -> str:
    """remote:folder snapshots go to: snapshot_store, else .pytts in the default store; '' when neither is set."""
    own = (getattr(cfg, "snapshot_store", "") or "").strip()
    if own:
        return own.rstrip("/")
    base = (getattr(cfg, "archive_store", "") or "").strip()
    if not base:
        return ""
    return f"{base}.pytts" if base.endswith(":") else f"{base.rstrip('/')}/.pytts"


def _at(where: str, rel: str) -> str:
    return f"{where}{rel}" if where.endswith(":") else f"{where}/{rel}"


def _safe(name: str) -> str:
    return "".join(c if c.isalnum() or c in "-_" else "-" for c in name).strip("-")[:40] or "host"


def machine() -> str:
    """This computer in the place: its name and node id (another machine's snapshots are beside it)."""
    host = _safe(socket.gethostname().split(".")[0])
    try:
        from .nodes import identity
        return f"{host}-{identity().id[:7].lower()}"
    except Exception:
        return host


def mine(cfg: Any) -> str:
    where = place(cfg)
    return _at(where, machine()) if where else ""


def catalogue(cfg: Any) -> Optional[Path]:
    db = getattr(cfg, "db", "") or ""
    return Path(db).expanduser() if db else None


def _state() -> sqlite3.Connection:
    S.HOME.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(str(S.HOME / STATE), timeout=30)
    con.executescript("CREATE TABLE IF NOT EXISTS chunks (place TEXT NOT NULL, hash TEXT NOT NULL, "
                      "PRIMARY KEY (place, hash)) WITHOUT ROWID;"
                      "CREATE TABLE IF NOT EXISTS meta (place TEXT NOT NULL, key TEXT NOT NULL, value TEXT, "
                      "PRIMARY KEY (place, key));")
    return con


def _get(con: sqlite3.Connection, where: str, key: str, default: Any = None) -> Any:
    row = con.execute("SELECT value FROM meta WHERE place = ? AND key = ?", (where, key)).fetchone()
    return json.loads(row[0]) if row and row[0] is not None else default


def _put(con: sqlite3.Connection, where: str, key: str, value: Any) -> None:
    con.execute("INSERT INTO meta(place, key, value) VALUES (?, ?, ?) ON CONFLICT(place, key) DO UPDATE SET "
                "value = excluded.value", (where, key, json.dumps(value)))
    con.commit()


# --------------------------------------------------------------------------- #
# What's in a snapshot
# --------------------------------------------------------------------------- #
def parts(cfg: Any) -> List[Tuple[str, Path]]:
    """(name in the snapshot, where it is here) for what exists: catalog.db, prints/, sonic/, rag/."""
    from . import prints as P
    from . import sonic as SN
    db = catalogue(cfg)
    if db is None or not db.is_file():
        return []
    out = [("catalog.db", db)]
    for name, path in (("prints", P.path_for(str(db))), ("sonic", SN.folder(cfg)), ("rag", S.HOME / "lancedb")):
        if path.is_dir():
            out.append((name, path))
    return out


def signature(cfg: Any) -> str:
    """What the parts look like now (sizes and times): unchanged since the last snapshot -> nothing to take."""
    h = hashlib.sha1()
    for name, path in parts(cfg):
        files = [path, path.with_name(path.name + "-wal")] if path.is_file() else \
            sorted(p for p in path.rglob("*") if p.is_file() and not p.name.endswith((".lock", ".log", "-shm")))
        for f in files:
            try:
                st = f.stat()
            except OSError:
                continue
            if not st.st_size and f.name.endswith("-wal"):
                continue  # (opening a database, even to read it, leaves an empty journal: no change)
            h.update(f"{f}|{st.st_size}|{st.st_mtime_ns}\n".encode())
        h.update(name.encode())
    return h.hexdigest()


def _sqlite_copy(src: Path, dest: Path) -> None:
    """A consistent copy of a database in use (its pages where they are, so unchanged chunks stay the same)."""
    dest.parent.mkdir(parents=True, exist_ok=True)
    a = sqlite3.connect(f"{Path(src).resolve().as_uri()}?mode=ro", uri=True, timeout=60)  # (spaces, # and ? quoted)
    b = sqlite3.connect(str(dest))
    try:
        a.backup(b, pages=4096)
    finally:
        b.close()
        a.close()


def _pin(src: Path, dest: Path) -> None:
    """A file as it is now, for the snapshot: a hard link (no space, and it stays though the original is
    deleted), or a copy across volumes."""
    dest.parent.mkdir(parents=True, exist_ok=True)
    try:
        os.link(src, dest)
    except OSError:
        shutil.copyfile(src, dest)


def freeze(cfg: Any, work: Path, sonic_backup: Optional[Callable[[Path], None]] = None,
           log: Log = lambda m: None) -> List[Tuple[str, Path]]:
    """The files of a snapshot in work/, consistent: databases through SQLite's backup API; the prints with
    their writers held off (the index, its log and its runs as one); Sonic's index through its own backup,
    with the list of what it holds taken at the same moment (left out when Sonic isn't running: it's rebuilt
    from the catalogue); the collections' passages as they are. [(name, path)]"""
    from . import prints as P
    for name, path in parts(cfg):
        if name == "catalog.db":
            _sqlite_copy(path, work / name)
        elif name == "prints":
            if not (path / "index.db").is_file():
                continue
            with P._Lock(path, "write"), P._Lock(path, "merge"):
                _sqlite_copy(path / "index.db", work / "prints" / "index.db")
                if (path / "log.bin").is_file():
                    shutil.copyfile(path / "log.bin", work / "prints" / "log.bin")
                con = sqlite3.connect(str(work / "prints" / "index.db"))
                try:  # closed here: an open one keeps its -wal/-shm beside the copy, gone once it closes
                    listed = [r[0] for r in con.execute("SELECT name FROM runs")]
                finally:
                    con.close()
                for run in listed:
                    for f in P.FILES:
                        if (path / "runs" / run / f).is_file():
                            _pin(path / "runs" / run / f, work / "prints" / "runs" / run / f)
        elif name == "sonic":
            if sonic_backup is None:
                continue
            dest = work / "sonic"
            try:
                sonic_backup(dest)  # dest/kv, dest/fst (Sonic's backup) and dest/state.db (what it holds)
            except Exception as e:  # Sonic's index can be rebuilt from the catalogue: the snapshot goes on
                shutil.rmtree(dest, ignore_errors=True)
                log(f"snapshot: Sonic's index left out ({type(e).__name__}: {e}); it's rebuilt after a restore")
        elif name == "rag":
            for f in sorted(p for p in path.rglob("*") if p.is_file()):
                _pin(f, work / "rag" / f.relative_to(path))
    return [(f.relative_to(work).as_posix(), f) for f in sorted(p for p in work.rglob("*")
                                                              if p.is_file() and not p.name.endswith(SIDECARS))]


SIDECARS = ("-shm", "-wal", "-journal")  # SQLite's files beside a database in use: never part of a snapshot


# --------------------------------------------------------------------------- #
# Taking one
# --------------------------------------------------------------------------- #
def _chunk_rel(h: str) -> str:
    return f"{h[:2]}/{h}"


def _known(con: sqlite3.Connection, where: str, hashes: List[str]) -> set:
    have = set()
    uniq = sorted(set(hashes))
    for i in range(0, len(uniq), 900):
        part = uniq[i:i + 900]
        have.update(r[0] for r in con.execute(f"SELECT hash FROM chunks WHERE place = ? AND hash IN "
                                              f"({','.join('?' * len(part))})", [where, *part]))
    return have


class _Busy:
    """One snapshot or restore at a time on this machine."""

    def __init__(self):
        self.path = S.HOME / "offsite.lock"

    def __enter__(self):
        import fcntl
        S.HOME.mkdir(parents=True, exist_ok=True)
        self.f = open(self.path, "a")
        try:
            fcntl.flock(self.f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            self.f.close()
            raise OffsiteError("a snapshot (or a restore) is under way already") from None
        return self

    def __exit__(self, *exc):
        import fcntl
        fcntl.flock(self.f, fcntl.LOCK_UN)
        self.f.close()


def take(cfg: Any, log: Log = lambda m: None, sonic_backup: Optional[Callable[[Path], None]] = None,
         progress: Optional[Callable[[int, int], None]] = None, force: bool = False) -> Dict[str, Any]:
    """A snapshot now (unless nothing changed since the last one, and not force). Returns what it was."""
    from . import __version__
    from . import storage as ST
    where = mine(cfg)
    if not where:
        raise OffsiteError("no place for snapshots: set the default store (archive_store) or snapshot_store")
    if not parts(cfg):
        raise OffsiteError("there's no catalogue here to take a snapshot of")
    with _Busy():
        con = _state()
        try:
            sig = signature(cfg)
            if not force and _get(con, where, "signature") == sig:
                return {"taken": False, "why": "nothing changed since the last snapshot", "place": where}
            root = S.CACHE_DIR / "offsite"
            work, stage = root / "work", root / "stage"
            for d in (work, stage):
                shutil.rmtree(d, ignore_errors=True)
                d.mkdir(parents=True)
            t0 = time.time()
            try:
                files = freeze(cfg, work, sonic_backup, log)
                made = time.time()
                manifest: Dict[str, Any] = {"layout": LAYOUT, "pytts": __version__, "host": socket.gethostname(),
                                            "machine": machine(), "made": made, "chunk": CHUNK, "files": []}
                sizes = sum(f.stat().st_size for _, f in files)
                total = new = sent = 0
                staged: set = set()
                for name, path in files:
                    hashes: List[str] = []
                    with open(path, "rb") as fh:
                        while True:
                            b = fh.read(CHUNK)
                            if not b:
                                break
                            hashes.append(hashlib.sha256(b).hexdigest())
                    have = _known(con, where, hashes) | staged
                    if any(h not in have for h in hashes):  # a second pass, for the new ones only
                        with open(path, "rb") as fh:
                            for i, h in enumerate(hashes):
                                if h in have:
                                    continue
                                fh.seek(i * CHUNK)
                                b = fh.read(CHUNK)
                                packed = zlib.compress(b, 6)
                                dest = stage / _chunk_rel(h)
                                dest.parent.mkdir(parents=True, exist_ok=True)
                                dest.write_bytes(packed)
                                staged.add(h)
                                have.add(h)
                                new += len(b)
                                sent += len(packed)
                    total += path.stat().st_size
                    if progress:
                        progress(total, sizes)
                    manifest["files"].append({"name": name, "size": path.stat().st_size, "chunks": hashes})
                if staged:
                    log(f"snapshot: sending {len(staged)} new chunk{'s' * (len(staged) != 1)} ({sent / 1e6:.1f} MB) "
                        f"to {where}")
                    ST.run(cfg, "copy", str(stage), _at(where, "chunks"), "--no-traverse", "--transfers", "8",
                           "--checkers", "16", timeout=24 * 3600, tag="snapshot")
                    con.executemany("INSERT OR IGNORE INTO chunks(place, hash) VALUES (?, ?)",
                                    [(where, h) for h in sorted(staged)])
                    con.commit()
                name = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(made)) + ".json"
                manifest.update({"bytes": total, "new": new, "sent": sent, "seconds": round(time.time() - t0, 1)})
                mf = root / name
                mf.write_text(json.dumps(manifest))
                ST.run(cfg, "copyto", str(mf), _at(where, f"snapshots/{name}"), timeout=3600, tag="snapshot")
                mf.unlink(missing_ok=True)
                last = {"name": name, "at": made, "bytes": total, "sent": sent, "files": len(files),
                        "seconds": manifest["seconds"], "sonic": any(n.startswith("sonic/") for n, _ in files)}
                _put(con, where, "signature", sig)
                _put(con, where, "last", last)
                _put(con, where, "error", None)
                try:
                    pruned = prune(cfg, con, where, log)
                except Exception as e:  # the snapshot is there: old ones go next time
                    log(f"snapshot: couldn't remove old snapshots ({type(e).__name__}: {e})")
                    pruned = 0
                return {"taken": True, "place": where, **last, "pruned": pruned}
            except Exception as e:
                _put(con, where, "error", {"at": time.time(), "error": f"{type(e).__name__}: {e}"[:500]})
                raise
            finally:
                shutil.rmtree(work, ignore_errors=True)
                shutil.rmtree(stage, ignore_errors=True)
        finally:
            con.close()


# --------------------------------------------------------------------------- #
# The snapshots there
# --------------------------------------------------------------------------- #
def _ls(cfg: Any, target: str, *flags: str) -> List[Dict[str, Any]]:
    from . import storage as ST
    try:
        return ST.run(cfg, "lsjson", target, *flags, json_out=True, timeout=3600) or []
    except ST.RcloneError as e:
        if "not found" in str(e).lower():
            return []
        raise


def listing(cfg: Any, where: Optional[str] = None) -> List[Dict[str, Any]]:
    """The snapshots of one machine's folder (default: this one's), newest first."""
    where = where or mine(cfg)
    if not where:
        return []
    rows = _ls(cfg, _at(where, "snapshots"), "--files-only")
    out = [{"name": r.get("Name") or r.get("Path"), "size": r.get("Size")} for r in rows
           if str(r.get("Name") or r.get("Path") or "").endswith(".json")]
    return sorted(out, key=lambda r: r["name"], reverse=True)


def everywhere(cfg: Any) -> List[Dict[str, Any]]:
    """Every machine's snapshots in the place, newest first: {machine, name, size}."""
    where = place(cfg)
    if not where:
        return []
    out = []
    for r in _ls(cfg, where, "--dirs-only"):
        m = r.get("Name") or r.get("Path")
        if m:
            out += [{"machine": m, **s} for s in listing(cfg, _at(where, m))]
    return sorted(out, key=lambda r: r["name"], reverse=True)


def manifest(cfg: Any, name: str, where: Optional[str] = None) -> Dict[str, Any]:
    from . import storage as ST
    where = where or mine(cfg)
    raw = ST.run(cfg, "cat", _at(where, f"snapshots/{name}"), timeout=600).stdout
    try:
        m = json.loads(raw)
    except ValueError:
        raise OffsiteError(f"snapshot {name} can't be read") from None
    if m.get("layout") != LAYOUT:
        raise OffsiteError(f"snapshot {name} was made by a newer pytts (layout {m.get('layout')})")
    return m


def prune(cfg: Any, con: sqlite3.Connection, where: str, log: Log = lambda m: None) -> int:
    """Keep the newest snapshot_keep snapshots; chunks none of them names go (after a prune, and weekly)."""
    from . import storage as ST
    keep = max(1, int(getattr(cfg, "snapshot_keep", 14) or 14))
    snaps = listing(cfg, where)
    gone = snaps[keep:]
    for s in gone:
        ST.run(cfg, "deletefile", _at(where, f"snapshots/{s['name']}"), timeout=600, check=False, tag="snapshot")
    if not (gone or time.time() - float(_get(con, where, "gc_at", 0) or 0) > GC_EVERY):
        return len(gone)
    named = set()
    for s in snaps[:keep]:
        for f in manifest(cfg, s["name"], where)["files"]:
            named.update(f["chunks"])
    there = {Path(str(r.get("Path"))).name: r.get("Path") for r in _ls(cfg, _at(where, "chunks"), "-R", "--files-only")}
    extra = [p for h, p in there.items() if h not in named]
    if extra and named:  # (never everything: an empty answer about what's named isn't a reason)
        lst = S.CACHE_DIR / "offsite" / "unused.txt"
        lst.parent.mkdir(parents=True, exist_ok=True)
        lst.write_text("\n".join(extra) + "\n")
        ST.run(cfg, "delete", _at(where, "chunks"), "--files-from", str(lst), timeout=24 * 3600, tag="snapshot")
        lst.unlink(missing_ok=True)
        log(f"snapshot: {len(extra)} chunk{'s' * (len(extra) != 1)} no kept snapshot uses removed")
    # what's known to be there is what's there now (a chunk deleted by hand is sent again when it's needed)
    con.execute("DELETE FROM chunks WHERE place = ?", (where,))
    con.executemany("INSERT OR IGNORE INTO chunks(place, hash) VALUES (?, ?)",
                    [(where, h) for h in there if h in named])
    con.commit()
    _put(con, where, "gc_at", time.time())
    return len(gone)


def status(cfg: Any) -> Dict[str, Any]:
    where = mine(cfg)
    out: Dict[str, Any] = {"place": place(cfg), "folder": where, "machine": machine(),
                           "every_minutes": getattr(cfg, "snapshot_minutes", 60),
                           "keep": getattr(cfg, "snapshot_keep", 14), "last": None, "error": None, "changed": None}
    if not where:
        return out
    con = _state()
    try:
        out["last"] = _get(con, where, "last")
        out["error"] = _get(con, where, "error")
        out["changed"] = _get(con, where, "signature") != signature(cfg)
        out["chunks"] = con.execute("SELECT COUNT(*) FROM chunks WHERE place = ?", (where,)).fetchone()[0]
    finally:
        con.close()
    return out


def due(cfg: Any) -> bool:
    """Time for a snapshot (snapshot_minutes since the last one) and something changed."""
    every = float(getattr(cfg, "snapshot_minutes", 60) or 0)
    where = mine(cfg)
    if every <= 0 or not where or not parts(cfg):
        return False
    con = _state()
    try:
        last = _get(con, where, "last") or {}
        err = _get(con, where, "error") or {}
        if time.time() - float(err.get("at") or 0) < min(every * 60, 3600):
            return False  # failed lately: not again at once
        return time.time() - float(last.get("at") or 0) >= every * 60 and _get(con, where, "signature") != signature(cfg)
    finally:
        con.close()


# --------------------------------------------------------------------------- #
# Restoring
# --------------------------------------------------------------------------- #
def in_use(db: Path) -> List[str]:
    """Other processes with the catalogue open (the web app, a run): what they are."""
    out = []
    try:
        import psutil
        names = {str(db), str(db) + "-wal"}
        for p in psutil.process_iter(["pid", "name", "cmdline"]):
            if p.pid == os.getpid():
                continue
            try:
                if any(f.path in names for f in p.open_files()):
                    out.append(" ".join((p.info.get("cmdline") or [p.info.get("name") or str(p.pid)])[:4]))
            except (psutil.AccessDenied, psutil.NoSuchProcess, OSError):
                continue
    except ImportError:
        pass
    return out


def restore(cfg: Any, name: str = "", source: str = "", force: bool = False, log: Log = print) -> Dict[str, Any]:
    """The catalogue and its indexes as they were in a snapshot (the newest of any machine, or of `source`, or the
    one named), put in place here. What's here already is moved aside (<name>.before-restore-<time>): only with
    force."""
    from . import prints as P
    from . import sonic as SN
    from . import storage as ST
    where0 = place(cfg)
    db = catalogue(cfg)
    if not where0:
        raise OffsiteError("no place for snapshots: set the default store (archive_store) or snapshot_store")
    if db is None:
        raise OffsiteError("no catalogue path (db) is set")
    if db.exists() and not force:
        raise OffsiteError(f"there's a catalogue here already ({db}): --force moves it aside and restores over it")
    users = in_use(db)
    if users:
        raise OffsiteError(f"the catalogue is open in {users[0]}: stop it first (pytts serve, a run)")
    snaps = listing(cfg, _at(where0, source)) if source else everywhere(cfg)
    if source:
        snaps = [{"machine": source, **s} for s in snaps]
    if not snaps:
        raise OffsiteError(f"no snapshots in {where0}" + (f"/{source}" if source else ""))
    pick = next((s for s in snaps if s["name"] in (name, name + ".json")), None) if name else snaps[0]
    if pick is None:
        raise OffsiteError(f"no snapshot {name} in {where0} (pytts store snapshots lists them)")
    where = _at(where0, pick["machine"])
    with _Busy():
        m = manifest(cfg, pick["name"], where)
        tmp = S.CACHE_DIR / "offsite" / "restore"
        shutil.rmtree(tmp, ignore_errors=True)
        (tmp / "chunks").mkdir(parents=True)
        needed = sorted({h for f in m["files"] for h in f["chunks"]})
        lst = tmp / "chunks.txt"
        lst.write_text("\n".join(_chunk_rel(h) for h in needed) + "\n")
        log(f"restore: fetching {len(needed)} chunks of {pick['machine']}/{pick['name']} from {where0}")
        ST.run(cfg, "copy", _at(where, "chunks"), str(tmp / "chunks"), "--files-from", str(lst), "--no-traverse",
               "--transfers", "8", timeout=24 * 3600, tag="snapshot")
        files = tmp / "files"
        for f in m["files"]:
            dest = files / f["name"]
            dest.parent.mkdir(parents=True, exist_ok=True)
            with open(dest, "wb") as out:
                for h in f["chunks"]:
                    try:
                        b = zlib.decompress((tmp / "chunks" / _chunk_rel(h)).read_bytes())
                    except (OSError, zlib.error):
                        raise OffsiteError(f"chunk {h[:12]} of {f['name']} is missing or damaged in {where}") from None
                    if hashlib.sha256(b).hexdigest() != h:
                        raise OffsiteError(f"chunk {h[:12]} of {f['name']} doesn't match its hash")
                    out.write(b)
            if dest.stat().st_size != f["size"]:
                raise OffsiteError(f"{f['name']} came back {dest.stat().st_size} bytes, not {f['size']}")
        stamp = time.strftime("%Y%m%d-%H%M%S")
        aside: List[str] = []

        def away(target: Path) -> Path:
            moved, n = target.with_name(f"{target.name}.before-restore-{stamp}"), 2
            while moved.exists() or moved.is_symlink():
                moved, n = target.with_name(f"{target.name}.before-restore-{stamp}-{n}"), n + 1
            os.replace(target, moved)
            return moved

        def put(src: Path, target: Path) -> None:
            if not src.exists():
                return
            if target.exists() or target.is_symlink():
                aside.append(str(away(target)))
            target.parent.mkdir(parents=True, exist_ok=True)
            os.replace(src, target)

        for suffix in ("-wal", "-shm"):  # the old catalogue's journal must not be applied to the restored one
            j = db.with_name(db.name + suffix)
            if j.exists():
                away(j)
        put(files / "catalog.db", db)
        put(files / "prints", P.path_for(str(db)))
        so = SN.folder(cfg)
        if (files / "sonic" / "state.db").exists():
            put(files / "sonic" / "state.db", so / "state.db")
            if (files / "sonic").exists() and any((files / "sonic").iterdir()):
                put(files / "sonic", so / "restore")  # Sonic takes its index in when it next starts
        elif (so / "state.db").exists():  # no Sonic index in the snapshot: built again from the catalogue
            aside.append(str(away(so / "state.db")))
        if (files / "rag").exists():
            put(files / "rag", S.HOME / "lancedb")
        shutil.rmtree(tmp, ignore_errors=True)
        return {"restored": pick["name"], "machine": pick["machine"], "place": where0, "files": len(m["files"]),
                "bytes": m.get("bytes"), "made": m.get("made"), "host": m.get("host"), "moved_aside": aside}


# --------------------------------------------------------------------------- #
# In the web app
# --------------------------------------------------------------------------- #
class Snapshotter:
    """In the web app: a snapshot when one is due (snapshot_minutes since the last, and something changed), and
    one on demand. Sonic's index goes in through the running engine (engine(): the Sonic engine, or None)."""

    def __init__(self, cfg: Any, log: Log, engine: Callable[[], Any] = lambda: None,
                 paused: Callable[[], bool] = lambda: False, every: float = 60):
        self.cfg, self.log, self.engine, self.paused, self.every = cfg, log, engine, paused, every
        self.task: Any = None
        self.taking = False
        self.last: Dict[str, Any] = {}

    def start(self) -> None:
        import asyncio
        if self.task is None or self.task.done():
            self.task = asyncio.ensure_future(self.loop())

    async def stop(self) -> None:
        import asyncio
        from . import storage as ST
        ST.stop_running("snapshot")  # a snapshot being sent ends (it's taken again later)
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

    async def now(self, force: bool = True, log: Optional[Log] = None,
                  progress: Optional[Callable[[int, int], None]] = None) -> Dict[str, Any]:
        import asyncio
        loop = asyncio.get_running_loop()
        say = log or self.log

        def safe(m: str) -> None:  # (the snapshot is taken in a thread; its notes go to the loop's side)
            loop.call_soon_threadsafe(say, m)
        self.taking = True
        try:
            self.last = await asyncio.to_thread(take, self.cfg, safe, self._sonic(loop), progress, force)
            return self.last
        finally:
            self.taking = False

    async def loop(self) -> None:
        import asyncio
        while True:
            try:
                if not self.paused() and not self.taking and await asyncio.to_thread(due, self.cfg):
                    await self.now(force=False)
            except asyncio.CancelledError:
                raise
            except Exception as e:  # noted in the status (offsite.db), tried again after a while
                self.log(f"snapshot: {type(e).__name__}: {e}")
            await asyncio.sleep(self.every)
