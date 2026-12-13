"""The catalogue's health: check it, and mend it.

SQLite says "database disk image is malformed" for two different things.

Most often a full-text index (the one search reads, segments_fts, or the one for metadata and notes, extra_fts) has
fallen out of step. The file itself is fine. Rebuilding the index from the lines mends it without losing anything,
and it can be done while pytts runs. The API does it by itself the first time a request meets the error.

Rarely the file itself is damaged, by a crash or a power cut in the middle of a write, or because the catalogue is
kept in a synced or network folder (iCloud Drive, Dropbox, Google Drive, Synology Drive, Qsync, an SMB or NFS share,
a FUSE mount such as JuiceFS or rclone), where SQLite's locking doesn't hold. Then `pytts db repair --salvage` copies
everything still readable into a new file, row by row, and keeps the damaged one aside (pytts stopped)."""

import asyncio
import re
import shutil
import sqlite3
import subprocess
import time
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional

from . import logs as L

CORRUPT = re.compile(r"malformed|corrupt|file is not a database|disk image", re.I)
# the full-text indexes, and whether one is built from another table (an external content index)
INDEXES = (("segments_fts", True), ("extra_fts", False))
# folders where another program copies the file under SQLite's feet
SYNCED = re.compile(r"/(Library/Mobile Documents|Library/CloudStorage|iCloud Drive|Dropbox|Google Drive|GoogleDrive|"
                    r"OneDrive|SynologyDrive|\.Qsync|Qsync|Nextcloud|ownCloud|pCloud Drive|Box)(/|$)", re.I)
NETWORK_FS = {"nfs", "smbfs", "cifs", "afpfs", "webdav", "fuse", "fuseblk", "osxfuse", "macfuse", "juicefs", "sshfs",
              "fuse.juicefs", "fuse.rclone", "fuse.sshfs", "9p", "ceph", "glusterfs"}

Log = Callable[[str], None]


def is_corrupt(e: BaseException) -> bool:
    """SQLite's "database disk image is malformed" (or the file not being a database at all)."""
    return (isinstance(e, sqlite3.DatabaseError) or type(e).__name__ == "DatabaseError") and bool(CORRUPT.search(str(e)))


def _fs_type(path: Path) -> str:
    """The kind of file system the folder is on (macOS and Linux), or ''."""
    try:
        out = subprocess.run(["stat", "-f", "-c", "%T", str(path)], capture_output=True, text=True, timeout=5)
        if out.returncode == 0 and out.stdout.strip():
            return out.stdout.strip().lower()
        out = subprocess.run(["stat", "-f", "%T", str(path)], capture_output=True, text=True, timeout=5)  # BSD / macOS
        return out.stdout.strip().lower() if out.returncode == 0 else ""
    except (OSError, subprocess.SubprocessError):
        return ""


def risky_place(db: Path) -> Optional[str]:
    """Why the catalogue's folder is a bad place for it, or None."""
    p = Path(db).expanduser()
    try:
        p = p.resolve()
    except OSError:
        pass
    m = SYNCED.search(str(p))
    if m:
        return (f"the catalogue is in a synced folder ({m.group(1)}): a program that copies it while pytts writes "
                "damages it. Keep it in a local folder (the default is ~/.config/pytts) and let pytts's own snapshots "
                "copy it (pytts store snapshot).")
    kind = _fs_type(p.parent if not p.is_dir() else p)
    if kind and (kind in NETWORK_FS or kind.startswith("fuse") or "nfs" in kind or "smb" in kind):
        return (f"the catalogue is on a network or FUSE file system ({kind}), where SQLite's locking doesn't hold. "
                "Keep it on a local disk.")
    return None


def _open(db: Path, timeout: float = 30) -> sqlite3.Connection:
    con = sqlite3.connect(str(db), timeout=timeout)
    con.execute(f"PRAGMA busy_timeout={int(timeout * 1000)}")
    return con


def _indexes_here(con: sqlite3.Connection) -> List[str]:
    names = {r[0] for r in con.execute("SELECT name FROM sqlite_master WHERE type = 'table'")}
    return [n for n, _ in INDEXES if n in names]


def _index_check(con: sqlite3.Connection, name: str) -> Optional[str]:
    """None when the index is sound, else what SQLite said. An external content index is checked against its table."""
    external = dict(INDEXES).get(name, False)
    forms = [f"INSERT INTO {name}({name}, rank) VALUES ('integrity-check', 1)"] if external else []
    forms.append(f"INSERT INTO {name}({name}) VALUES ('integrity-check')")
    for k, sql in enumerate(forms):
        try:
            con.execute(sql)
            con.commit()
            return None
        except sqlite3.DatabaseError as e:
            try:
                con.rollback()
            except sqlite3.Error:
                pass
            # an older SQLite that doesn't know the rank form: the plain one (which checks the index itself)
            if k < len(forms) - 1 and not CORRUPT.search(str(e)):
                continue
            return str(e)
    return None


def check(db: Path, thorough: bool = False) -> Dict[str, Any]:
    """{ok, file: 'ok' or [problems], indexes: {name: 'ok' or problem}, place: warning or None, bytes}.
    quick_check reads every page (seconds for a big catalogue); integrity_check also checks the indexes' order."""
    db = Path(db).expanduser()
    out: Dict[str, Any] = {"db": str(db), "bytes": db.stat().st_size if db.exists() else 0, "place": risky_place(db),
                           "file": "ok", "indexes": {}, "checked": time.time()}
    if not db.exists():
        out.update(ok=False, file=["there's no catalogue here"])
        return out
    con = _open(db)
    try:
        try:
            rows = [r[0] for r in con.execute(f"PRAGMA {'integrity_check' if thorough else 'quick_check'}(50)")]
            out["file"] = "ok" if rows == ["ok"] else rows
        except sqlite3.DatabaseError as e:
            out["file"] = [str(e)]
        if out["file"] == "ok" or not thorough:
            for name in _indexes_here(con):
                problem = _index_check(con, name)
                out["indexes"][name] = problem or "ok"
    finally:
        con.close()
    out["ok"] = out["file"] == "ok" and all(v == "ok" for v in out["indexes"].values())
    # damage that's only in an index reads as damage to the file to quick_check: say which it is
    out["only_indexes"] = not out["ok"] and any(v != "ok" for v in out["indexes"].values()) and (
        out["file"] == "ok" or all(re.search(r"_fts|fts5", str(x)) for x in out["file"]))
    return out


def rebuild_indexes(db: Path, names: Optional[List[str]] = None, log: Log = L.log.info) -> Dict[str, str]:
    """Each full-text index built again from what it indexes (pytts may be running: it waits its turn to write).
    {name: 'rebuilt' or what went wrong}."""
    con = _open(Path(db).expanduser(), timeout=120)
    done: Dict[str, str] = {}
    try:
        for name in names or _indexes_here(con):
            t = time.monotonic()
            try:
                con.execute(f"INSERT INTO {name}({name}) VALUES ('rebuild')")
                con.commit()
                problem = _index_check(con, name)
                done[name] = "rebuilt" if problem is None else f"rebuilt, but still: {problem}"
                log(f"catalogue: rebuilt the {name} index in {time.monotonic() - t:.1f} s")
            except sqlite3.DatabaseError as e:
                con.rollback()
                done[name] = str(e)
                log(f"catalogue: couldn't rebuild {name}: {e}")
    finally:
        con.close()
    return done


def side_dbs(db: Path) -> List[tuple]:
    """The other databases beside the catalogue, each made again from the catalogue or the web when it's gone:
    [(what, path)]."""
    db = Path(db).expanduser()
    return [("The DBpedia cache", db.with_name(db.stem + ".dbpedia.db")),
            ("The audio fingerprints' index", db.with_name(db.stem + ".prints") / "index.db"),
            ("Sonic's search state", db.with_name(db.stem + ".sonic") / "state.db")]


def check_side(db: Path) -> List[Dict[str, Any]]:
    """Each side database that's there: [{what, path, ok, problem}]."""
    out = []
    for what, path in side_dbs(db):
        if not path.exists():
            continue
        try:
            con = sqlite3.connect(f"{path.resolve().as_uri()}?mode=ro", uri=True, timeout=10)
            try:
                rows = [r[0] for r in con.execute("PRAGMA quick_check(10)")]
            finally:
                con.close()
            out.append({"what": what, "path": str(path), "ok": rows == ["ok"], "problem": None if rows == ["ok"] else "; ".join(rows)[:300]})
        except sqlite3.DatabaseError as e:
            out.append({"what": what, "path": str(path), "ok": False, "problem": str(e)})
    return out


# ---------------------------------------------------------------------------------------------- healing while running
_HEAL: Dict[str, Any] = {"task": None, "last": None, "at": 0.0}


def last_heal() -> Optional[Dict[str, Any]]:
    return _HEAL["last"]


def heal_soon(db: Path) -> bool:
    """After a request met "malformed": look at the indexes and rebuild the damaged ones, in the background (once at
    a time, at most every five minutes). True when a look has started."""
    t = _HEAL.get("task")
    if t is not None and not t.done():
        return False
    if time.time() - _HEAL["at"] < 300:
        return False
    _HEAL["at"] = time.time()
    try:
        loop = asyncio.get_running_loop()
    except RuntimeError:
        return False
    _HEAL["task"] = loop.create_task(_heal(Path(db).expanduser()))
    return True


async def _heal(db: Path) -> None:
    def work() -> Dict[str, Any]:
        found = check(db)
        broken = [n for n, v in found["indexes"].items() if v != "ok"]
        out: Dict[str, Any] = {"at": time.time(), "before": found, "rebuilt": {}, "side": check_side(db)}
        if broken:
            out["rebuilt"] = rebuild_indexes(db, broken)
            out["after"] = check(db)
        else:
            out["after"] = found
        return out
    try:
        res = await asyncio.get_running_loop().run_in_executor(None, work)
        after = res["after"]
        if res["rebuilt"]:
            L.log.warning("catalogue: the search index was damaged; rebuilt %s from the transcripts (%s)",
                          ", ".join(res["rebuilt"]), "all sound now" if after["ok"] else f"still: {after['file']}")
        if after["file"] != "ok":
            L.log.error("catalogue: the file itself is damaged (%s): stop pytts and run `pytts db repair --salvage`",
                        "; ".join(map(str, after["file"]))[:400])
        if after.get("place"):
            L.log.warning("catalogue: %s", after["place"])
        for side in res["side"]:
            if not side["ok"]:
                L.log.error("%s is damaged (%s): stop pytts and delete %s; pytts makes it again", side["what"],
                            side["problem"], side["path"])
        _HEAL["last"] = res
    except Exception as e:  # a look that fails says so in the log; the request that set it off already answered
        L.log.error("catalogue: couldn't check it: %s", e, exc_info=True)
        _HEAL["last"] = {"at": time.time(), "error": str(e)}


def explain(db: Path) -> str:
    """What to tell someone whose request met "malformed"."""
    last = _HEAL["last"]
    bad_side = [s for s in (last or {}).get("side", []) if not s["ok"]]
    if bad_side and (last or {}).get("after", {}).get("ok"):
        s = bad_side[0]
        return (f"{s['what']} is damaged; the catalogue itself is sound. Stop pytts, delete {s['path']} and start it "
                "again: pytts makes it again.")
    if last and last.get("rebuilt") and last.get("after", {}).get("ok"):
        return ("The catalogue's search index was damaged and has been rebuilt from the transcripts, with nothing lost. "
                "Try again.")
    if last and last.get("after", {}).get("file") not in (None, "ok"):
        return ("The catalogue file itself is damaged. Stop pytts, then run `pytts db repair --salvage`: it copies "
                "everything readable into a new catalogue and keeps the damaged one aside (System › Catalogue says more).")
    return ("The catalogue reported damage (database disk image is malformed). pytts is checking it now and rebuilds "
            "the search index if that's where it is, which loses nothing: try again in a minute. System › Catalogue "
            "shows what it found.")


# ---------------------------------------------------------------------------------------------- salvage (pytts stopped)
def _cli_recover(src: Path, dest: Path, log: Log) -> bool:
    """SQLite's own .recover (the sqlite3 program, 3.29 or newer), into dest. False when it isn't there or fails."""
    exe = shutil.which("sqlite3")
    if not exe:
        return False
    try:
        dump = subprocess.Popen([exe, str(src), ".recover"], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        load = subprocess.run([exe, str(dest)], stdin=dump.stdout, capture_output=True, timeout=6 * 3600)
        dump.wait(timeout=60)
        if load.returncode != 0 or dump.returncode != 0 or not dest.exists():
            log(f"sqlite3 .recover didn't finish ({(load.stderr or b'').decode(errors='replace')[:200]}): "
                "copying row by row instead")
            dest.unlink(missing_ok=True)
            return False
        return True
    except (OSError, subprocess.SubprocessError) as e:
        log(f"sqlite3 .recover: {e}: copying row by row instead")
        dest.unlink(missing_ok=True)
        return False


def _copy_rows(src: Path, dest: Path, log: Log) -> Dict[str, Any]:
    """Every readable row of every table into dest (made with pytts's schema first), skipping only rows that can't
    be read: a table is tried whole, then in runs of rowids, halving a run that fails down to single rows."""
    from .store import Store
    asyncio.run(_make_schema(Store, dest))
    con = sqlite3.connect(str(dest))
    con.execute("PRAGMA foreign_keys=OFF")
    con.execute("ATTACH DATABASE ? AS old", (str(src),))
    shadow = re.compile(r"_fts(_data|_idx|_docsize|_config|_content)?$")
    stats: Dict[str, Any] = {"tables": 0, "rows": 0, "lost": 0, "skipped_tables": []}
    try:
        old_tables = [r[0] for r in con.execute("SELECT name FROM old.sqlite_master WHERE type = 'table' AND name NOT "
                                                "LIKE 'sqlite_%'")]
    except sqlite3.DatabaseError as e:
        raise RuntimeError(f"its table list can't be read ({e}): only sqlite3's .recover can get anything back") from e
    new_tables = {r[0] for r in con.execute("SELECT name FROM main.sqlite_master WHERE type = 'table'")}
    for t in old_tables:
        if shadow.search(t) or t not in new_tables:
            if not shadow.search(t):
                stats["skipped_tables"].append(t)
            continue
        cols_new = [r[1] for r in con.execute(f'PRAGMA main.table_info("{t}")')]
        try:
            cols_old = [r[1] for r in con.execute(f'PRAGMA old.table_info("{t}")')]
        except sqlite3.DatabaseError:
            stats["skipped_tables"].append(t)
            continue
        cols = [c for c in cols_new if c in cols_old]
        if not cols:
            continue
        names = ", ".join(f'"{c}"' for c in cols)
        con.execute(f'DELETE FROM main."{t}"')  # (rows the fresh schema seeded: the old ones win)
        stats["tables"] += 1
        try:
            n = con.execute(f'INSERT OR IGNORE INTO main."{t}" ({names}) SELECT {names} FROM old."{t}"').rowcount
            con.commit()
            stats["rows"] += max(0, n)
            continue
        except sqlite3.DatabaseError:
            con.rollback()
        # the table has damaged pages: take it in runs of rowids
        try:
            lo, hi = con.execute(f'SELECT MIN(rowid), MAX(rowid) FROM old."{t}"').fetchone()
        except sqlite3.DatabaseError:
            lo, hi = None, None
        if lo is None:
            lo, hi = 1, 50_000_000
        got = lost = 0

        def take(a: int, b: int) -> None:
            nonlocal got, lost
            try:
                n = con.execute(f'INSERT OR IGNORE INTO main."{t}" ({names}) SELECT {names} FROM old."{t}" '
                                f'WHERE rowid BETWEEN ? AND ?', (a, b)).rowcount
                con.commit()
                got += max(0, n)
            except sqlite3.DatabaseError:
                con.rollback()
                if a == b:
                    lost += 1
                    return
                mid = (a + b) // 2
                take(a, mid)
                take(mid + 1, b)
        step = 2000
        for a in range(lo, hi + 1, step):
            take(a, min(hi, a + step - 1))
        stats["rows"] += got
        stats["lost"] += lost
        log(f"  {t}: {got} rows kept, {lost} unreadable")
    con.commit()
    con.execute("DETACH DATABASE old")
    con.close()
    return stats


async def _make_schema(Store: Any, dest: Path) -> None:
    st = await Store(dest).open()
    await st.close()


def salvage(db: Path, force: bool = False, log: Log = print) -> Dict[str, Any]:
    """Everything readable into a new catalogue, which takes the damaged one's place; the damaged one is kept as
    <name>.damaged-<time> (with its journal). pytts must not be using it."""
    from .offsite import in_use
    db = Path(db).expanduser()
    if not db.exists():
        raise RuntimeError(f"there's no catalogue at {db}")
    users = in_use(db)
    if users and not force:
        raise RuntimeError(f"the catalogue is open in {users[0]}: stop it first (pytts serve, a run, the service: "
                           "launchctl bootout gui/$(id -u)/com.pytts.serve on a Mac)")
    stamp = time.strftime("%Y%m%d-%H%M%S")
    work = db.with_name(f"{db.name}.salvage-{stamp}")
    log(f"pytts: copying what can be read from {db} …")
    used = "sqlite3 .recover" if _cli_recover(db, work, log) else ""
    stats: Dict[str, Any] = {}
    if not used:
        stats = _copy_rows(db, work, log)
        used = "row by row"
    # the indexes, built again from what came back
    rebuilt = rebuild_indexes(work, log=log)
    after = check(work)
    if after["file"] != "ok":
        raise RuntimeError(f"the copy isn't sound either ({after['file']}): kept as {work}; the damaged one is untouched")
    aside = db.with_name(f"{db.name}.damaged-{stamp}")
    db.replace(aside)
    for suffix in ("-wal", "-shm"):
        j = db.with_name(db.name + suffix)
        if j.exists():
            j.replace(aside.with_name(aside.name + suffix))
    work.replace(db)
    log(f"pytts: the catalogue is mended ({used}); the damaged one is kept as {aside.name}")
    return {"db": str(db), "how": used, "damaged_kept_as": str(aside), "indexes": rebuilt, **stats}
