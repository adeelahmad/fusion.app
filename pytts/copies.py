"""The default store (archive_store): every transcribed recording, with its transcripts, copied to one rclone
remote - a secure store like vault, a drive, S3 - so other machines and your nodes can play it from there,
through the caches. rclone checks each copy (an unchanged file isn't sent again); transcripts go again when
they change; the recordings here stay where they are. Copies run in the background with the web app (its own
connection to the catalogue), and on demand (Storage > Copy what's missing now, or `pytts store copy`)."""

import asyncio
import json
import os
import re
import time
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional

Log = Callable[[str], None]
STORE_RX = re.compile(r"^[A-Za-z0-9_][A-Za-z0-9_. -]*:")


def store_of(cfg: Any) -> str:
    """The default store as set (remote: or remote:folder), '' when there's none."""
    s = (getattr(cfg, "archive_store", "") or "").strip()
    if s and not STORE_RX.match(s):
        raise ValueError(f"the default store is remote: or remote:folder, not {s!r}")
    return s


def _join(store: str, rel: str) -> str:
    return f"{store}{rel}" if store.endswith((":", "/")) else f"{store}/{rel}"


def relative(cfg: Any, row: Dict[str, Any]) -> str:
    """Where a recording goes in the store, by archive_layout."""
    from datetime import datetime
    name = row["name"] or Path(row["path"]).name
    stem, ext = os.path.splitext(name)
    d = datetime.fromtimestamp(row.get("dated") or time.time())
    vals = {"year": f"{d.year:04d}", "month": f"{d.month:02d}", "day": f"{d.day:02d}", "name": name, "stem": stem,
            "ext": ext.lstrip("."), "folder": Path(row["path"]).parent.name or "recordings",
            "key": (row.get("content_key") or "")[:12]}
    try:
        rel = (getattr(cfg, "archive_layout", "") or "{year}/{month}/{name}").format(**vals)
    except (KeyError, IndexError, ValueError) as e:
        raise ValueError(f"archive_layout: {e} isn't one of {', '.join('{' + k + '}' for k in vals)}") from None
    parts = [p for p in rel.replace("\\", "/").split("/") if p not in ("", ".", "..")]
    if not parts or not os.path.splitext(parts[-1])[1]:
        parts.append(name)  # a layout that names only folders: the file keeps its name
    return "/".join(parts)


# A copy of a file catalogued before (the same bytes, its transcript reused) isn't copied to the store again
FIRST_COPY = ("NOT EXISTS (SELECT 1 FROM media o JOIN results ro ON ro.media_id = o.id WHERE o.content_key = "
              "m.content_key AND o.id < m.id AND ro.kind = 'ok')")


async def pending(store, cfg: Any, limit: int = 100) -> List[Dict[str, Any]]:
    """Transcribed recordings not in the default store yet, or whose transcripts changed since they were copied;
    ones that failed lately wait a while (longer each time). Another copy of a file already there isn't."""
    s = store_of(cfg)
    if not s:
        return []
    now = time.time()
    rows = await store._all(
        "SELECT m.id, m.path, m.name, m.dated, m.content_key, m.size, m.remote, r.outputs, COALESCE(r.outputs_at, "
        "r.updated, 0) AS outputs_at, c.path AS copied, c.outputs_at AS copied_outputs, c.at AS tried, "
        "c.error, COALESCE(c.tries, 0) AS tries FROM media m JOIN results r ON r.media_id = m.id "
        "LEFT JOIN copies c ON c.media_id = m.id AND c.store = ? WHERE r.kind = 'ok' AND " + FIRST_COPY +
        " AND (c.path IS NULL OR c.error IS NOT NULL OR (? AND COALESCE(r.outputs_at, r.updated, 0) > "
        "COALESCE(c.outputs_at, 0))) "
        "ORDER BY m.dated DESC LIMIT ?", (s, 1 if getattr(cfg, "archive_outputs", True) else 0, limit * 3))
    out = []
    for r in rows:
        if r["error"] and now - (r["tried"] or 0) < min(86400, 300 * 2 ** min(r["tries"], 8)):
            continue
        out.append(r)
        if len(out) >= limit:
            break
    return out


def _outputs(row: Dict[str, Any], src: Path) -> List[Path]:
    """The transcript files written next to the recording (here, or next to its copy in the mirror)."""
    found: List[Path] = []
    try:
        listed = json.loads(row.get("outputs") or "[]")
        listed = listed if isinstance(listed, list) else [x for v in listed.values() for x in (v if isinstance(v, list) else [v])]
    except (ValueError, AttributeError):
        listed = []
    for o in listed:
        p = Path(str(o))
        if p.is_file() and p not in found:
            found.append(p)
    import glob as _glob
    from .pipeline import output_base
    for p in src.parent.glob(_glob.escape(output_base(src)) + ".transcription.*"):
        if p.is_file() and p not in found and not p.name.endswith((".partial", ".deferred")):
            found.append(p)
    return found


def copy_one(cfg: Any, row: Dict[str, Any], dest: str, outputs_only: bool = False) -> Dict[str, Any]:
    """Copy a recording (unless only its transcripts changed) and its transcripts to dest in the store."""
    from . import storage as ST
    src = Path(row["path"])
    if not outputs_only:
        if src.is_file():
            ST.run(cfg, "copyto", str(src), dest, timeout=24 * 3600, tag="copy")
        elif row.get("remote"):
            ST.run(cfg, "copyto", row["remote"], dest, timeout=24 * 3600, tag="copy")  # from where it lives, remote to remote
        else:
            raise FileNotFoundError("the recording isn't here any more (moved, or its volume isn't mounted)")
    sent = 0
    if getattr(cfg, "archive_outputs", True):
        remote, rel = dest.split(":", 1)
        folder, _, base = rel.rpartition("/")
        prefix = f"{remote}:{folder}/" if folder else f"{remote}:"
        for p in _outputs(row, src):
            suffix = p.name[len(src.name):] if p.name.startswith(src.name) else ""
            if suffix:  # next to the copy, named after it: <copy name>.transcription.txt ...
                ST.run(cfg, "copyto", str(p), prefix + base + suffix, timeout=3600, tag="copy")
                sent += 1
    return {"path": dest, "size": src.stat().st_size if src.is_file() else row.get("size"), "outputs": sent}


async def _place(store, cfg: Any, row: Dict[str, Any]) -> str:
    """Where this recording goes: its layout path, made unique when another recording already has it."""
    s = store_of(cfg)
    if row.get("copied") and not row.get("error"):
        return row["copied"]
    dest = _join(s, relative(cfg, row))
    other = await store._one("SELECT m.content_key FROM copies c JOIN media m ON m.id = c.media_id WHERE c.store = ? "
                             "AND c.path = ? AND c.media_id != ?", (s, dest, row["id"]))
    if other and other["content_key"] != row.get("content_key"):
        stem, ext = os.path.splitext(dest)
        dest = f"{stem}-{(row.get('content_key') or str(row['id']))[:8]}{ext}"
    return dest


async def record(store, s: str, mid: int, **kw: Any) -> None:
    await store.db.execute(
        "INSERT INTO copies(media_id, store, path, size, outputs_at, at, error, tries) VALUES (?, ?, ?, ?, ?, ?, ?, ?) "
        "ON CONFLICT(media_id, store) DO UPDATE SET path = COALESCE(excluded.path, copies.path), "
        "size = COALESCE(excluded.size, copies.size), outputs_at = COALESCE(excluded.outputs_at, copies.outputs_at), "
        "at = excluded.at, error = excluded.error, tries = excluded.tries",
        (mid, s, kw.get("path"), kw.get("size"), kw.get("outputs_at"), time.time(), kw.get("error"), kw.get("tries", 0)))
    await store.db.commit()


async def run(store, cfg: Any, log: Log = lambda m: None, limit: int = 100,
              progress: Optional[Callable[[int, int], None]] = None,
              halted: Optional[Callable[[], bool]] = None,
              doing: Optional[Callable[[Optional[str]], None]] = None) -> Dict[str, Any]:
    """Copy what's missing (up to limit recordings); returns copied / transcripts updated / failed counts.
    `halted`: asked before each recording (a pause: the copy going finishes, no new one starts); `doing`: told
    the name of the recording being copied, and None after."""
    s = store_of(cfg)
    if not s:
        return {"store": "", "copied": 0, "updated": 0, "failed": 0}
    rows = await pending(store, cfg, limit)
    out = {"store": s, "copied": 0, "updated": 0, "failed": 0, "errors": []}
    for i, row in enumerate(rows):
        if halted is not None and halted():
            out["halted"] = True
            break
        if progress:
            progress(i, len(rows))
        only = bool(row["copied"]) and not row["error"]
        try:
            if doing is not None:
                doing(row["name"])
            dest = await _place(store, cfg, row)
            res = await asyncio.to_thread(copy_one, cfg, row, dest, only)
            await record(store, s, row["id"], path=res["path"], size=res["size"], outputs_at=row["outputs_at"])
            out["updated" if only else "copied"] += 1
        except Exception as e:  # rclone, a missing file, a bad layout: noted, tried again later
            if halted is not None and halted():  # stopped by a pause (or failed during one): copied after Resume
                out["halted"] = True
                break
            why = f"{type(e).__name__}: {e}" if not isinstance(e, (OSError, ValueError, RuntimeError)) else str(e)
            await record(store, s, row["id"], error=why[:500], tries=row["tries"] + 1)
            out["failed"] += 1
            out["errors"].append({"name": row["name"], "error": why[:300]})
            log(f"default store: {row['name']}: {why}")
        finally:
            if doing is not None:
                doing(None)
    if progress:
        progress(len(rows), len(rows))
    return out


async def status(store, cfg: Any) -> Dict[str, Any]:
    s = (getattr(cfg, "archive_store", "") or "").strip()
    total = (await store._one("SELECT COUNT(*) AS n FROM results r JOIN media m ON m.id = r.media_id WHERE "
                              "r.kind = 'ok' AND " + FIRST_COPY))["n"]
    if not s:
        return {"store": "", "transcribed": total, "copied": 0, "failing": 0, "errors": []}
    copied = (await store._one("SELECT COUNT(*) AS n FROM copies c JOIN results r ON r.media_id = c.media_id AND "
                               "r.kind = 'ok' WHERE c.store = ? AND c.path IS NOT NULL AND c.error IS NULL", (s,)))["n"]
    errors = await store._all("SELECT m.name, c.error, c.at FROM copies c JOIN media m ON m.id = c.media_id WHERE "
                              "c.store = ? AND c.error IS NOT NULL ORDER BY c.at DESC LIMIT 5", (s,))
    failing = (await store._one("SELECT COUNT(*) AS n FROM copies WHERE store = ? AND error IS NOT NULL", (s,)))["n"]
    return {"store": s, "transcribed": total, "copied": copied, "failing": failing, "errors": errors}


async def where(store, media_id: int, cfg: Any) -> Optional[str]:
    """A copy of this recording to play from (the default store's first, then any other)."""
    s = (getattr(cfg, "archive_store", "") or "").strip()
    row = await store._one("SELECT path FROM copies WHERE media_id = ? AND path IS NOT NULL AND error IS NULL "
                           "ORDER BY store = ? DESC, at DESC LIMIT 1", (media_id, s))
    return row["path"] if row else None


class Copier:
    """In the web app: copies what's missing every few minutes, and soon after a watched run."""

    def __init__(self, cfg: Any, log: Log, every: float = 300):
        self.cfg, self.log, self.every = cfg, log, every
        self.task: Optional[asyncio.Task] = None
        self.wake = asyncio.Event()
        self.last: Dict[str, Any] = {}
        self.paused = False                 # (a pause of this node's work) no new copy starts
        self.copying: Optional[str] = None  # the recording being copied now

    def _doing(self, name: Optional[str]) -> None:
        self.copying = name

    def poke(self) -> None:
        self.wake.set()
        if self.paused:
            return
        if self.task is None or self.task.done():
            self.task = asyncio.ensure_future(self.loop())

    def pause(self, now: bool = False) -> None:
        """No new copy; `now`: the one going stops too (it's copied again after Resume)."""
        self.paused = True
        if now:
            from . import storage as ST
            ST.stop_running("copy")
            if self.task is not None and not self.task.done():
                self.task.cancel()
            self.copying = None

    def resume(self) -> None:
        self.paused = False
        self.poke()

    async def loop(self) -> None:
        from .store import Store
        st = None
        try:
            while store_of(self.cfg) and not self.paused:
                if st is None:
                    st = await Store(self.cfg.db).open()  # its own connection: waiting to write holds up nothing else
                try:
                    self.last = await run(st, self.cfg, self.log, limit=50, halted=lambda: self.paused, doing=self._doing)
                except Exception as e:
                    self.log(f"default store: {type(e).__name__}: {e}")
                if self.paused:
                    break
                if self.last.get("copied") or self.last.get("updated"):
                    continue  # more may be waiting
                self.wake.clear()
                try:
                    await asyncio.wait_for(self.wake.wait(), self.every)
                except asyncio.TimeoutError:
                    pass
        except ValueError as e:  # a store that isn't remote:path
            self.log(str(e))
        finally:
            if st is not None:
                await st.close()

    async def stop(self) -> None:
        if self.task is not None and not self.task.done():
            self.task.cancel()
            try:
                await self.task
            except (asyncio.CancelledError, Exception):
                pass
