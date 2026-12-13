"""Sending a watched folder's recordings to another node, to be transcribed there (Watched folders > Send to).

The recordings are copied, never moved: they stay where they are. Each goes over the nodes' Noise-encrypted
link in pieces (resumed where it stopped), and is checked on arrival (its size and SHA-256) before it's put in
the other node's inbox: <node_inbox>/<this node's name>/<folder>/<path in the folder>. The inbox is watched
there by itself, with the folder's settings (known voices only, ...). The transcript comes back with the next
sync, and is joined to the recording here (the same audio, by its fingerprint).

What's been sent is kept in the catalogue (node_sends): queued, sending, sent or failed (tried again later, a
little later each time). A recording sent before isn't sent again unless it changed."""

import asyncio
import base64
import hashlib
import json
import os
import re
import shutil
import time
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

SCHEMA = """
CREATE TABLE IF NOT EXISTS node_sends (
  id INTEGER PRIMARY KEY, path TEXT NOT NULL, peer TEXT NOT NULL, watch_uid TEXT, folder TEXT,
  size INTEGER, mtime_ns INTEGER, fp TEXT, sha256 TEXT, status TEXT DEFAULT 'queued', error TEXT,
  tries INTEGER DEFAULT 0, sent_bytes INTEGER DEFAULT 0, remote_path TEXT, queued REAL, at REAL, sent_at REAL,
  UNIQUE(path, peer));
CREATE INDEX IF NOT EXISTS node_sends_fp ON node_sends(fp);
CREATE INDEX IF NOT EXISTS node_sends_status ON node_sends(status);
"""
CHUNK = 1024 * 1024
MARKER = ".pytts-from.json"
Log = Callable[[str], None]


async def ensure(store) -> None:
    if getattr(store, "_sends_ready", False):
        return
    if not await store._one("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'node_sends'"):
        await store.db.executescript(SCHEMA)
    store._sends_ready = True


async def enqueue(store, items: Sequence[Tuple[str, str, str, str, Tuple[int, int]]], again: bool = False) -> int:
    """(path, peer, watch uid, folder, (size, mtime_ns)) to send; one sent before goes again only if it changed
    (or `again`). Returns how many were queued."""
    await ensure(store)
    n, now = 0, time.time()
    for path, peer, uid, folder, (size, mtime_ns) in items:
        if not peer:
            continue
        row = await store._one("SELECT id, size, mtime_ns, status FROM node_sends WHERE path = ? AND peer = ?",
                               (path, peer))
        if row and row["status"] in ("queued", "sending"):
            continue
        if row and row["status"] == "sent" and not again and (row["size"], row["mtime_ns"]) == (size, mtime_ns):
            continue
        if row:
            await store.db.execute("UPDATE node_sends SET status = 'queued', size = ?, mtime_ns = ?, error = NULL, "
                                   "tries = 0, sent_bytes = 0, watch_uid = ?, folder = ?, queued = ? WHERE id = ?",
                                   (size, mtime_ns, uid, folder, now, row["id"]))
        else:
            await store.db.execute("INSERT INTO node_sends(path, peer, watch_uid, folder, size, mtime_ns, status, queued) "
                                   "VALUES (?, ?, ?, ?, ?, ?, 'queued', ?)", (path, peer, uid, folder, size, mtime_ns, now))
        n += 1
    await store.db.commit()
    return n


async def pending(store, limit: int = 100) -> List[Dict[str, Any]]:
    """Queued, and failed ones whose wait is over (a minute, doubling, at most a day)."""
    await ensure(store)
    now = time.time()
    rows = await store._all("SELECT * FROM node_sends WHERE status IN ('queued', 'sending', 'failed') "
                            "ORDER BY status = 'failed', queued LIMIT ?", (limit * 3,))
    out = []
    for r in rows:
        if r["status"] == "failed" and (r["at"] or 0) + min(86400, 60 * 2 ** min(int(r["tries"] or 0), 11)) > now:
            continue
        out.append(r)
    return out[:limit]


async def status(store, uid: Optional[str] = None) -> Dict[str, Any]:
    """Counts by folder (watch uid): queued, sending, sent, failed; and the last errors."""
    await ensure(store)
    where, args = ("WHERE watch_uid = ?", (uid,)) if uid else ("", ())
    out: Dict[str, Dict[str, Any]] = {}
    for r in await store._all(f"SELECT watch_uid, peer, status, COUNT(*) AS n, MAX(at) AS at FROM node_sends {where} "
                              "GROUP BY watch_uid, peer, status", args):
        d = out.setdefault(r["watch_uid"] or "", {"peer": r["peer"], "queued": 0, "sending": 0, "sent": 0, "failed": 0})
        d[r["status"]] = r["n"]
    for k, d in out.items():
        bad = await store._all("SELECT path, error, at FROM node_sends WHERE watch_uid = ? AND status = 'failed' "
                               "ORDER BY at DESC LIMIT 3", (k,))
        d["errors"] = [{"file": Path(b["path"]).name, "error": b["error"], "at": b["at"]} for b in bad]
    return out


async def sent_path(store, fp: str) -> Optional[str]:
    """The recording here that was sent elsewhere with this fingerprint (its transcript joins it)."""
    if not await store._one("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'node_sends'"):
        return None
    for r in await store._all("SELECT path FROM node_sends WHERE fp = ? AND status = 'sent' ORDER BY sent_at DESC", (fp,)):
        if Path(r["path"]).is_file():
            return r["path"]
    return None


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(4 * 1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


# --------------------------------------------------------------------------- #
# The inbox: where recordings other nodes send land
# --------------------------------------------------------------------------- #
def inbox_root(cfg: Any) -> Path:
    return Path(getattr(cfg, "node_inbox", "") or "~/pytts-inbox").expanduser()


def _safe(part: str) -> str:
    part = re.sub(r"[^\w .()+,@&'#=-]", "_", part.strip(), flags=re.UNICODE).strip(" .")
    return part[:120] or "_"


def safe_relative(rel: str) -> Path:
    """A path the other node gave, made safe: no absolute parts, no .., every part plain."""
    parts = [p for p in re.split(r"[\\/]+", rel or "") if p not in ("", ".", "..")]
    if parts and re.fullmatch(r"[A-Za-z]:", parts[0]):
        parts = parts[1:]
    return Path(*[_safe(p) for p in parts]) if parts else Path("recording")


def inbox_folders(cfg: Any) -> List[Dict[str, Any]]:
    """The folders other nodes have sent recordings to, as watched folders (with the sending folder's settings)."""
    root = inbox_root(cfg)
    out = []
    if not root.is_dir():
        return out
    for marker in sorted(root.glob(f"*/*/{MARKER}")):
        try:
            info = json.loads(marker.read_text(encoding="utf-8"))
        except (OSError, ValueError):
            info = {}
        opts = {k: info[k] for k in ("only_known_voices",) if info.get(k) is not None}
        out.append({"id": None, "path": str(marker.parent.resolve()), "enabled": 1, "options": opts,
                    "source": "inbox", "from": info.get("from_name") or info.get("from"), "folder": info.get("folder")})
    return out


class Inbox:
    """The receiving side (in the node service): put.begin / put.chunk / put.end from a trusted node."""

    def __init__(self, cfg: Any, store, on_event: Optional[Callable[[Dict[str, Any]], None]] = None):
        self.cfg, self.store = cfg, store
        self.on_event = on_event or (lambda e: None)
        self.open: Dict[str, Dict[str, Any]] = {}

    def _where(self, msg: Dict[str, Any], peer_id: str) -> Tuple[Path, Path]:
        root = inbox_root(self.cfg)
        root.mkdir(parents=True, exist_ok=True)
        folder = root / _safe(str(msg.get("from_name") or peer_id[:7])) / _safe(str(msg.get("folder") or "recordings"))
        dest = folder / safe_relative(str(msg.get("name") or ""))
        if root.resolve() not in dest.resolve().parents:
            raise ValueError("that name leaves the inbox")
        return folder, dest

    async def handle(self, msg: Dict[str, Any], peer_id: str) -> Dict[str, Any]:
        t = msg.get("t")
        if t == "put.begin":
            return await self.begin(msg, peer_id)
        if t == "put.chunk":
            return await asyncio.to_thread(self.chunk, msg)
        if t == "put.end":
            return await self.end(msg, peer_id)
        if t == "put.abort":
            st = self.open.pop(str(msg.get("token")), None)
            if st:
                try:
                    st["part"].unlink()
                except OSError:
                    pass
            return {"ok": True}
        return {"error": f"unknown request {t!r}"}

    async def begin(self, msg: Dict[str, Any], peer_id: str) -> Dict[str, Any]:
        size, sha = int(msg.get("size") or 0), str(msg.get("sha256") or "")
        if not re.fullmatch(r"[0-9a-f]{64}", sha):
            raise ValueError("a SHA-256 is needed")
        folder, dest = self._where(msg, peer_id)
        folder.mkdir(parents=True, exist_ok=True)
        (folder / MARKER).write_text(json.dumps({
            "from": peer_id, "from_name": msg.get("from_name"), "uid": msg.get("uid"), "folder": msg.get("path"),
            "only_known_voices": (msg.get("options") or {}).get("only_known_voices")}, indent=1), encoding="utf-8")
        if dest.is_file() and dest.stat().st_size == size and await asyncio.to_thread(sha256_file, dest) == sha:
            return {"done": True, "path": str(dest), "have": size}
        free = shutil.disk_usage(folder).free
        if free < size + 512 * 1024 * 1024:
            raise ValueError(f"not enough room in {folder} ({free // 2 ** 20} MB free, {size // 2 ** 20} MB needed)")
        dest.parent.mkdir(parents=True, exist_ok=True)
        part = dest.with_name(dest.name + ".pytts-part")
        token = hashlib.sha256(f"{peer_id}|{dest}|{sha}".encode()).hexdigest()[:32]
        have = part.stat().st_size if part.is_file() else 0
        if have > size:
            part.unlink()
            have = 0
        self.open[token] = {"part": part, "dest": dest, "size": size, "sha256": sha, "fp": msg.get("fp"),
                            "mtime_ns": msg.get("mtime_ns"), "peer": peer_id}
        return {"token": token, "have": have}

    def chunk(self, msg: Dict[str, Any]) -> Dict[str, Any]:
        st = self.open.get(str(msg.get("token")))
        if not st:
            raise ValueError("no such transfer (begin again)")
        data = base64.b64decode(msg.get("data") or "")
        at = int(msg.get("at") or 0)
        have = st["part"].stat().st_size if st["part"].is_file() else 0
        if at != have:
            return {"have": have}  # the sender carries on from what's here
        if have + len(data) > st["size"]:
            raise ValueError("more than the size it said")
        with open(st["part"], "ab") as f:
            f.write(data)
        return {"have": have + len(data)}

    async def end(self, msg: Dict[str, Any], peer_id: str) -> Dict[str, Any]:
        token = str(msg.get("token"))
        st = self.open.get(token)
        if not st:
            raise ValueError("no such transfer (begin again)")
        part, dest = st["part"], st["dest"]
        size = part.stat().st_size if part.is_file() else 0
        if size != st["size"]:
            return {"have": size, "error": f"has {size} of {st['size']} bytes"}
        got = await asyncio.to_thread(sha256_file, part)
        if got != st["sha256"]:
            part.unlink()
            self.open.pop(token, None)
            raise ValueError("the copy didn't match the original (SHA-256): sent again from the start")
        os.replace(part, dest)
        if st.get("mtime_ns"):
            try:
                os.utime(dest, ns=(int(st["mtime_ns"]), int(st["mtime_ns"])))
            except OSError:
                pass
        self.open.pop(token, None)
        await self._joined(dest, st.get("fp"))
        from .logs import log
        log.info("inbox: received %s (%d bytes) from %s", dest, size, peer_id[:7])
        self.on_event({"type": "node.received", "path": str(dest), "from": peer_id, "size": size})
        return {"path": str(dest), "have": size}

    async def _joined(self, dest: Path, fp: Optional[str]) -> None:
        """A recording this node knew only from another's catalogue (node:...): now it's here, so it plays here."""
        if not fp or self.store is None:
            return
        try:
            row = await self.store._one("SELECT id, path FROM media WHERE content_key = ?", (fp,))
            if row and str(row["path"]).startswith("node:"):
                st = dest.stat()
                await self.store.db.execute("UPDATE media SET path = ?, dir = ?, size = ?, mtime_ns = ? WHERE id = ?",
                                            (str(dest.resolve()), str(dest.parent.resolve()), st.st_size,
                                             st.st_mtime_ns, row["id"]))
                await self.store.db.commit()
        except Exception as e:  # the file is here either way
            from .logs import log
            log.warning("inbox: couldn't join %s to the catalogue: %s", dest, e)


# --------------------------------------------------------------------------- #
# The sending side (in the API)
# --------------------------------------------------------------------------- #
class Sender:
    """Sends what's queued, node by node, a piece at a time; poked when the watcher queues more."""

    def __init__(self, cfg: Any, nodes_api: Any, log: Log, every: float = 120):
        self.cfg, self.nodes, self.log, self.every = cfg, nodes_api, log, every
        self.task: Optional[asyncio.Task] = None
        self.wake = asyncio.Event()
        self.current: Optional[Dict[str, Any]] = None   # the file going now: path, peer, size, sent
        self.last: Dict[str, Any] = {}
        self.paused = False   # (a pause of this node's work) no new recording is sent

    def poke(self) -> None:
        self.wake.set()
        if self.paused:
            return
        if self.task is None or self.task.done():
            self.task = asyncio.ensure_future(self.loop())

    def pause(self, now: bool = False) -> None:
        """No new recording goes; `now`: the one going stops too (after Resume it carries on from what the other
        node has of it)."""
        self.paused = True
        if now and self.task is not None and not self.task.done():
            self.task.cancel()

    def resume(self) -> None:
        self.paused = False
        self.poke()

    async def stop(self) -> None:
        if self.task is not None and not self.task.done():
            self.task.cancel()
            try:
                await self.task
            except (asyncio.CancelledError, Exception):
                pass

    async def loop(self) -> None:
        from .store import Store
        st = await Store(self.cfg.db).open()  # its own connection
        try:
            while not self.paused:
                rows = await pending(st)
                if rows:
                    self.last = await self.send_all(st, rows)
                    if self.paused:
                        break
                    if self.last.get("sent"):
                        continue
                self.wake.clear()
                try:
                    await asyncio.wait_for(self.wake.wait(), self.every)
                except asyncio.TimeoutError:
                    pass
        finally:
            await st.close()

    async def _fail(self, st, row: Dict[str, Any], error: str) -> None:
        await st.db.execute("UPDATE node_sends SET status = 'failed', error = ?, tries = tries + 1, at = ? WHERE id = ?",
                            (error[:500], time.time(), row["id"]))
        await st.db.commit()

    async def send_all(self, st, rows: List[Dict[str, Any]]) -> Dict[str, Any]:
        from . import nodes as N
        done = {"sent": 0, "failed": 0}
        by_peer: Dict[str, List[Dict[str, Any]]] = {}
        for r in rows:
            by_peer.setdefault(r["peer"], []).append(r)
        for peer_id, items in by_peer.items():
            if self.paused:
                break
            p = next((x for x in await N.peers(st) if x["id"] == peer_id), None)
            if p is None:
                for r in items:
                    await self._fail(st, r, "that node isn't one of this node's any more")
                done["failed"] += len(items)
                continue
            try:
                svc = await self.nodes.ready()
                session = await svc.session_to(p)
            except Exception as e:
                for r in items:
                    await self._fail(st, r, f"can't reach {p.get('name') or peer_id[:7]}: {e}")
                done["failed"] += len(items)
                continue
            try:
                for r in items:
                    if self.paused:  # the one sent finished; the rest wait for Resume
                        break
                    try:
                        await self.send_one(st, session, r, p)
                        done["sent"] += 1
                    except Exception as e:
                        await self._fail(st, r, f"{type(e).__name__}: {e}")
                        done["failed"] += 1
                        if session.closed.is_set():
                            break
            finally:
                await session.close()
        return done

    async def send_one(self, st, session, row: Dict[str, Any], peer: Dict[str, Any]) -> None:
        from . import audio as A
        from .nodes import hello_info
        path = Path(row["path"])
        if not path.is_file():
            raise FileNotFoundError(f"{path} isn't there any more")
        stat = path.stat()
        sha = await asyncio.to_thread(sha256_file, path)
        fp = await asyncio.to_thread(A.content_key, path, stat.st_size)
        await st.db.execute("UPDATE node_sends SET status = 'sending', size = ?, mtime_ns = ?, fp = ?, sha256 = ?, at = ? "
                            "WHERE id = ?", (stat.st_size, stat.st_mtime_ns, fp, sha, time.time(), row["id"]))
        await st.db.commit()
        folder = row.get("folder") or str(path.parent)
        try:
            rel = str(path.relative_to(folder))
        except ValueError:
            rel = path.name
        opts = {}
        w = await st._one("SELECT options FROM watches WHERE uid = ? OR path = ? LIMIT 1",
                          (row.get("watch_uid") or "", row.get("folder") or ""))
        if w and w.get("options"):
            try:
                opts = {k: v for k, v in json.loads(w["options"]).items() if k == "only_known_voices"}
            except ValueError:
                opts = {}
        self.current = {"path": str(path), "peer": peer.get("name") or peer["id"][:7], "size": stat.st_size, "sent": 0}
        try:
            begin = await session.request({"t": "put.begin", "from_name": hello_info(self.cfg)["name"],
                                           "uid": row.get("watch_uid"), "folder": Path(folder).name, "path": folder,
                                           "name": rel, "size": stat.st_size, "sha256": sha, "fp": fp,
                                           "mtime_ns": stat.st_mtime_ns, "options": opts}, 120)
            if not begin.get("done"):
                at = int(begin.get("have") or 0)
                with open(path, "rb") as f:
                    f.seek(at)
                    while at < stat.st_size:
                        data = f.read(CHUNK)
                        if not data:
                            break
                        got = await session.request({"t": "put.chunk", "token": begin["token"], "at": at,
                                                     "data": base64.b64encode(data).decode()}, 300)
                        new = int(got.get("have") or 0)
                        if new != at + len(data):
                            f.seek(new)  # the other side has something else: go on from there
                        at = new
                        self.current["sent"] = at
                        if at - int(row.get("sent_bytes") or 0) > 64 * CHUNK:
                            await st.db.execute("UPDATE node_sends SET sent_bytes = ? WHERE id = ?", (at, row["id"]))
                            await st.db.commit()
                            row["sent_bytes"] = at
                end = await session.request({"t": "put.end", "token": begin["token"]}, 3600)
                if end.get("error"):
                    raise RuntimeError(end["error"])
                where = end.get("path")
            else:
                where = begin.get("path")
        finally:
            self.current = None
        await st.db.execute("UPDATE node_sends SET status = 'sent', error = NULL, sent_bytes = ?, remote_path = ?, "
                            "sent_at = ?, at = ? WHERE id = ?", (stat.st_size, where, time.time(), time.time(), row["id"]))
        await st.db.commit()
        from .logs import log
        log.info("sent %s to %s (%d bytes)", path, peer.get("name") or peer["id"][:7], stat.st_size)
        self.log(f"sent {path.name} to {peer.get('name') or peer['id'][:7]}")
