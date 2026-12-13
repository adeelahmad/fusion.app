"""Nodes: other machines running pytts - each a full node (its own catalogue, web app, watched folders and
transcription) that keeps in step with the others whenever they can reach each other.

Add one from the app with SSH details: pytts copies itself there, finds what the machine has (an NVIDIA GPU,
Apple silicon, CPU only), sets the device you choose (auto, cuda, mps, cpu), your environment overrides and
path mappings, gives both nodes each other's keys, and installs it as a service (`pytts serve --watch`), so
it carries on when this machine is off: watching the same folders (through the path mappings, or remotes
in Storage, whose config it gets too) and transcribing. When this machine is back, the two sync.

Sync is replicate.py over peer.py (Noise_XX, keys exchanged over SSH). A file both nodes can see is claimed
by the first that starts on it, so it's transcribed once; `node_defer_minutes` lets a node leave new files
to a faster one (a higher `weight`) seen recently, for that long."""

import asyncio
import hashlib
import json
import os
import shlex
import socket
import subprocess
import sys
import tarfile
import io
import tempfile
import time
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional

from . import peer as P
from . import replicate as R
from . import settings as S

DEFAULT_PORT = 8790
ENV_FILE = "node.env"


def identity() -> P.Identity:
    return P.Identity.load(S.HOME)


def load_env() -> Dict[str, str]:
    """node.env (KEY=VALUE lines: this node's environment overrides) into the environment."""
    p = S.HOME / ENV_FILE
    out = {}
    if p.is_file():
        for line in p.read_text().splitlines():
            line = line.strip()
            if line and not line.startswith("#") and "=" in line:
                k, v = line.split("=", 1)
                out[k.strip()] = v.strip()
                os.environ[k.strip()] = v.strip()
    return out


def write_env(env: Dict[str, str]) -> None:
    p = S.HOME / ENV_FILE
    p.parent.mkdir(parents=True, exist_ok=True)
    bad = [k for k in env if not k.replace("_", "").isalnum() or k[:1].isdigit()]
    if bad:
        raise ValueError(f"not environment variable names: {', '.join(bad)}")
    p.write_text("".join(f"{k}={v}\n" for k, v in env.items()))
    p.chmod(0o600)


# --------------------------------------------------------------------------- #
# Peers
# --------------------------------------------------------------------------- #
async def peers(store) -> List[Dict[str, Any]]:
    await R.ensure(store)
    rows = await store._all("SELECT * FROM peers ORDER BY name")
    for r in rows:
        for k in ("addresses", "options", "info"):
            r[k] = json.loads(r[k]) if r.get(k) else ([] if k == "addresses" else {})
        (r["options"].get("ssh") or {}).pop("password", None)
    return rows


async def add_peer(store, pubkey: str, name: str, addresses: List[str], options: Optional[Dict[str, Any]] = None) -> str:
    await R.ensure(store)
    pub = bytes.fromhex(pubkey.strip())
    if len(pub) != 32:
        raise ValueError("a node's key is 64 hex digits")
    pid = P.node_id(pub)
    if pid == identity().id:
        raise ValueError("that's this node's own key")
    await store.db.execute(
        "INSERT INTO peers(id, name, pubkey, addresses, options, added, status) VALUES (?, ?, ?, ?, ?, ?, 'new') "
        "ON CONFLICT(id) DO UPDATE SET name = excluded.name, addresses = excluded.addresses, "
        "options = excluded.options", (pid, name or pid[:7], pub.hex(), json.dumps(addresses or []),
                                       json.dumps(options or {}), time.time()))
    await store.db.commit()
    return pid


async def update_peer(store, pid: str, **changes: Any) -> None:
    cur = await store._one("SELECT * FROM peers WHERE id = ?", (pid,))
    if not cur:
        raise KeyError(f"no node {pid}")
    sets, args = [], []
    for k in ("name", "addresses", "options"):
        if k in changes:
            sets.append(f"{k} = ?")
            args.append(changes[k] if k == "name" else json.dumps(changes[k]))
    if sets:
        await store.db.execute(f"UPDATE peers SET {', '.join(sets)} WHERE id = ?", (*args, pid))
        await store.db.commit()


async def remove_peer(store, pid: str) -> None:
    await store.db.execute("DELETE FROM peers WHERE id = ?", (pid,))
    await store.db.execute("DELETE FROM node_checkpoints WHERE peer = ?", (pid,))
    await store.db.commit()


_GPU: Optional[str] = None
# How busy this node's watcher is, for the others (in its hello): {"free": bool, "queued": n, "at": epoch}. A node with
# room takes the next remote recording; a faster one that's busy isn't waited for.
LOAD: Dict[str, Any] = {}


def gpu_name() -> str:
    """This machine's GPU, found once (nvidia-smi, or Apple silicon)."""
    global _GPU
    if _GPU is None:
        gpu = ""
        try:
            r = subprocess.run(["nvidia-smi", "--query-gpu=name,memory.total", "--format=csv,noheader"],
                               capture_output=True, text=True, timeout=5)
            gpu = r.stdout.strip().splitlines()[0] if r.returncode == 0 and r.stdout.strip() else ""
        except (OSError, subprocess.TimeoutExpired):
            pass
        if not gpu and sys.platform == "darwin" and os.uname().machine == "arm64":
            gpu = "Apple silicon (MPS)"
        _GPU = gpu
    return _GPU


def hello_info(cfg: Any) -> Dict[str, Any]:
    from . import __version__
    gpu = gpu_name()
    out = {"version": __version__, "name": getattr(cfg, "node_name", "") or socket.gethostname(),
           "device": cfg.device, "gpu": gpu, "weight": float(getattr(cfg, "node_weight", 0) or 0) or
           (10.0 if "MPS" not in gpu and gpu else 5.0 if gpu else 1.0)}
    if LOAD:
        out["load"] = dict(LOAD)
    return out


# --------------------------------------------------------------------------- #
# The service: listen, and sync with every node every so often
# --------------------------------------------------------------------------- #
class NodeService:
    def __init__(self, cfg: Any, store, log: Callable[[str], None] = print,
                 on_event: Optional[Callable[[Dict[str, Any]], None]] = None, ident: Optional[P.Identity] = None):
        self.cfg, self.store, self.log = cfg, store, log
        self.on_event = on_event or (lambda e: None)
        self.ident = ident or identity()
        self.server = None
        self.task: Optional[asyncio.Task] = None
        self.wake = asyncio.Event()
        self.syncing: Dict[str, float] = {}
        self.stopping = False
        from .sends import Inbox
        self.inbox = Inbox(cfg, store, self.on_event)
        self.control: Any = None  # this node's pause (the web app's), for other nodes to pause / resume it
        self.not_listening = ""   # why it can't listen (said once; tried again with each sync)
        self.held_by = ""         # who has the node port, when it's taken
        self.next_look = 0.0      # when to look for who has it again

    @property
    def port(self) -> int:
        return int(getattr(self.cfg, "node_port", DEFAULT_PORT) or DEFAULT_PORT)

    async def trusted(self, pub: bytes) -> bool:
        return bool(await self.store._one("SELECT 1 FROM peers WHERE pubkey = ?", (pub.hex(),)))

    async def start(self, listen: Optional[bool] = None) -> None:
        await R.ensure(self.store)
        if listen is None:
            listen = bool(await self.store._one("SELECT 1 FROM peers LIMIT 1"))
        if listen and self.server is None:
            await self.listen()
        if self.task is None:
            self.task = asyncio.ensure_future(self.loop())

    async def listen(self) -> None:
        if self.server is not None:
            return
        host = getattr(self.cfg, "node_host", "0.0.0.0") or "0.0.0.0"
        from . import ports
        for first in (True, False):
            try:
                self.server = await P.serve(host, self.port, self.ident, self.trusted, self.on_session)
                self.log(f"node {self.ident.id[:7]}: listening on {host}:{self.port}")
                self.not_listening = ""
                return
            except OSError as e:
                taken = ports.in_use(e)
                held = None
                if taken and time.time() >= self.next_look:  # who has it (a lookup over every process: not often)
                    self.next_look = time.time() + 300
                    stuck = await asyncio.to_thread(ports.stuck_holder, self.port)
                    if first and stuck and await asyncio.to_thread(ports.stop, stuck["pid"]):
                        self.log(f"node: port {self.port} was held by a pytts that never finished stopping "
                                 f"(pid {stuck['pid']}): stopped it")
                        continue
                    held = stuck or await asyncio.to_thread(ports.holder, self.port)
                    self.held_by = (f"{'pytts ' + held['pytts'] if held['pytts'] else held['name'] or 'a program'} "
                                    f"(pid {held['pid']})") if held else ""
                why = (f"node: can't listen on {host}:{self.port}: "
                       + (f"port {self.port} is taken by {self.held_by}: stop it, or give this node another port "
                          f"(node_port)" if taken and self.held_by else str(e)))
                if why != self.not_listening:  # once (it's tried again with each sync, every node_sync_seconds)
                    self.not_listening = why
                    self.log(why)
                return

    async def stop(self) -> None:
        self.stopping = True
        self.wake.set()
        if self.server is not None:
            self.server.close()
        if self.task:
            self.task.cancel()

    def poke(self) -> None:
        self.wake.set()

    def _handler(self, holder: Dict[str, Any], peer_id: str) -> Callable:
        base = R.handler(self.store, self.ident.id)

        async def handle(msg):
            t = msg.get("t")
            if t == "hello":
                info = hello_info(self.cfg)
                if self.control is not None:
                    info["paused"] = self.control.status()
                return {"node": self.ident.id, "info": info}
            if t in ("pause", "resume", "paused"):  # another node pausing (or resuming) this node's work
                if self.control is None:
                    raise ValueError("this node's work can't be paused from another node here (no pytts serve)")
                by = str(msg.get("by") or "") or f"node {peer_id[:7]}"
                if t == "pause":
                    return {"paused": await self.control.pause(str(msg.get("mode") or "finish"), by=f"from {by}")}
                if t == "resume":
                    return {"paused": await self.control.resume(by=f"from {by}")}
                return {"paused": self.control.status()}
            if t == "workers":  # this node's workers (its schedule, its limit), shown or set from another node
                from . import limit as LM
                change = msg.get("set")
                if isinstance(change, dict):
                    by = f"from {str(change.get('by') or '') or 'node ' + peer_id[:7]}"
                    if "limit" in change:
                        v = change["limit"]
                        LM.save(self.cfg, int(v) if v not in (None, "", 0, False) else None, by=by)
                    if "schedule" in change:
                        LM.save_schedule(self.cfg, change["schedule"], by=by)
                    self.log(f"node: workers set {by}")
                return {"workers": {**LM.view(self.cfg), "name": getattr(self.cfg, "node_name", "") or socket.gethostname()}}
            if t == "pull":  # the other node wants us to take its changes too, over this connection
                notes: List[str] = []
                counts = await self._pull(holder["session"], peer_id, notes)
                return {"counts": counts, **({"busy": notes[0]} if notes else {})}
            if isinstance(t, str) and t.startswith("put."):  # a recording sent here to be transcribed
                return await self.inbox.handle(msg, peer_id)
            if t == "folder":  # is there such a folder here (one to watch on this node)?
                p = Path(str(msg.get("path") or "")).expanduser()
                return {"exists": p.is_dir(), "path": str(p)}
            if t == "remotes":  # a storage remote another node shares (to watch the same folders on it here)
                from . import storage as ST
                got = await asyncio.to_thread(ST.import_remotes, self.cfg, list(msg.get("sections") or []),
                                              bool(msg.get("replace")))
                self.log(f"node: remotes from {peer_id[:7]}: " + ", ".join(f"{k} {v}" for k, v in got.items()))
                return {"results": got}
            return await base(msg)
        return handle

    async def session_to(self, p: Dict[str, Any]) -> "P.Session":
        """A session with a node (its addresses in turn), for requests other than a sync."""
        errors = []
        for addr in p.get("addresses") or []:
            host, port = P.parse_address(addr, DEFAULT_PORT)
            try:
                ch = await P.connect(f"{host}:{port}", self.ident)
            except Exception as e:
                errors.append(f"{addr}: {type(e).__name__}: {e}")
                continue
            if ch.remote.hex() != p["pubkey"]:
                await ch.close()
                errors.append(f"{addr}: a different node answered (its key doesn't match)")
                continue
            holder: Dict[str, Any] = {}
            session = P.Session(ch, self._handler(holder, p["id"])).start()
            holder["session"] = session
            return session
        raise P.PeerError("; ".join(errors) or "no address to try")

    async def ask(self, peer_id: str, msg: Dict[str, Any], timeout: float = 20) -> Dict[str, Any]:
        """One request to one node."""
        p = next((x for x in await peers(self.store) if x["id"] == peer_id), None)
        if p is None:
            raise KeyError("no such node")
        session = await self.session_to(p)
        try:
            return await session.request(msg, timeout)
        finally:
            await session.close()

    async def _pull(self, session, peer_id: str, notes: Optional[List[str]] = None) -> Dict[str, int]:
        p = await self.store._one("SELECT options FROM peers WHERE id = ?", (peer_id,))
        opts = json.loads(p["options"]) if p and p["options"] else {}
        counts = await R.pull(self.store, session, peer_id, self.ident.id, R.PathMap(opts.get("paths") or []),
                              notes=notes)
        if any(k in counts for k in ("take", "take-conflict", "keep-conflict")):
            self.on_event({"type": "node.synced", "peer": peer_id, "counts": counts})
        return counts

    async def on_session(self, ch: P.Channel) -> None:
        pid = ch.remote_id
        holder: Dict[str, Any] = {}
        session = P.Session(ch, self._handler(holder, pid))
        holder["session"] = session
        session.start()
        await self._seen(pid, "online")
        try:
            await asyncio.wait_for(session.closed.wait(), 3600)
        except asyncio.TimeoutError:
            pass

    async def _seen(self, pid: str, status: str, error: str = "", info: Optional[Dict[str, Any]] = None,
                    synced: bool = False) -> None:
        from .store import is_busy
        now = time.time()
        try:
            await self.store.db.execute(
                "UPDATE peers SET status = ?, error = ?, last_seen = CASE WHEN ? = 'offline' THEN last_seen ELSE ? END, "
                "last_sync = CASE WHEN ? THEN ? ELSE last_sync END, info = COALESCE(?, info) WHERE id = ?",
                (status, error, status, now, int(synced), now, json.dumps(info) if info else None, pid))
            await self.store.db.commit()
        except Exception as e:  # a busy catalogue here: the status is written next time
            if not is_busy(e):
                raise
            try:
                await self.store.db.rollback()
            except Exception:
                pass
        self.on_event({"type": "node.status", "peer": pid, "status": status, "error": error})

    async def sync_peer(self, p: Dict[str, Any]) -> Dict[str, Any]:
        """Connect to a node (its addresses in turn), take its changes, and have it take ours."""
        if self.syncing.get(p["id"], 0) > time.time() - 600:
            return {"busy": True}
        self.syncing[p["id"]] = time.time()
        errors = []
        try:
            for addr in p["addresses"] or []:
                host, port = P.parse_address(addr, DEFAULT_PORT)
                try:
                    ch = await P.connect(f"{host}:{port}", self.ident)
                except Exception as e:
                    errors.append(f"{addr}: {type(e).__name__}: {e}")
                    continue
                if ch.remote.hex() != p["pubkey"]:
                    await ch.close()
                    errors.append(f"{addr}: a different node answered (its key doesn't match)")
                    continue
                holder: Dict[str, Any] = {}
                session = P.Session(ch, self._handler(holder, p["id"])).start()
                holder["session"] = session
                hello: Dict[str, Any] = {}
                name = p.get("name") or p["id"][:7]
                try:
                    hello = await session.request({"t": "hello"}, 30)
                    await R.publish(self.store, self.ident.id)
                    notes: List[str] = []
                    got = await self._pull(session, p["id"], notes)
                    reply = await session.request({"t": "pull"}, 3600)
                    gave = reply.get("counts", {})
                    busy = [f"this node: {n}" for n in notes] + ([f"{name}: {reply['busy']}"] if reply.get("busy") else [])
                    if busy:  # it answered: not offline, just not all of it this time
                        msg = "; ".join(busy) + ". The rest comes with the next sync."
                        await self._seen(p["id"], "busy", msg[-500:], hello.get("info"))
                        return {"took": got, "gave": gave, "address": addr, "busy": msg}
                    await self._seen(p["id"], "online", "", hello.get("info"), synced=True)
                    return {"took": got, "gave": gave, "address": addr}
                except Exception as e:
                    from . import __version__
                    from .logs import log
                    from .store import is_busy
                    theirs = (hello.get("info") or {}).get("version")
                    hint = (f" (it runs pytts {theirs}, this node {__version__}: update it - Nodes > Update)"
                            if theirs and theirs != __version__ else "")
                    if isinstance(e, asyncio.TimeoutError) and hello:  # it answered, then not in time
                        msg = (f"{name} didn't answer in time ({getattr(session, 'last_asked', '') or 'a request'}): "
                               f"it's busy (a long write, or a lot to publish); the sync goes on next time{hint}")
                        log.info("sync with %s: %s", name, msg)
                        await self._seen(p["id"], "busy", msg[-500:], hello.get("info"))
                        return {"busy": msg, "address": addr}
                    if is_busy(e):  # its catalogue (an older pytts says it so), or ours, was locked too long
                        where = name if isinstance(e, P.PeerError) else "this node"
                        msg = (f"{where}: its catalogue was busy - another program using it (a transcription run or a "
                               f"pytts command) held it for over a minute; the sync goes on next time{hint}")
                        log.info("sync with %s: %s", name, msg)
                        await self._seen(p["id"], "busy", msg[-500:], hello.get("info"))
                        return {"busy": msg, "address": addr}
                    errors.append(f"{addr}: {type(e).__name__}: {e}{hint}")
                    log.warning("sync with %s at %s: %s: %s%s", name, addr, type(e).__name__, e, hint)
                finally:
                    await session.close()
            await self._seen(p["id"], "offline", "; ".join(errors)[-500:] or "no address to try")
            return {"error": errors}
        finally:
            self.syncing.pop(p["id"], None)

    async def sync_all(self) -> Dict[str, Any]:
        await R.publish(self.store, self.ident.id)
        out = {}
        for p in await peers(self.store):
            out[p["id"]] = await self.sync_peer(p)
        return out

    async def loop(self) -> None:
        every = float(getattr(self.cfg, "node_sync_seconds", 30) or 30)
        while not self.stopping:
            try:
                if await self.store._one("SELECT 1 FROM peers LIMIT 1"):
                    if self.server is None:
                        await self.listen()
                    await self.sync_all()
            except asyncio.CancelledError:
                raise
            except Exception as e:
                self.log(f"node: sync: {type(e).__name__}: {e}")
            self.wake.clear()
            try:
                await asyncio.wait_for(self.wake.wait(), every)
            except asyncio.TimeoutError:
                pass

    def status(self) -> Dict[str, Any]:
        return {"id": self.ident.id, "pubkey": self.ident.pubkey, "port": self.port, "listening": self.server is not None,
                "info": hello_info(self.cfg)}


async def has_peers(store) -> bool:
    """Any nodes to sync with (without setting replication up when there are none)."""
    if not await store._one("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'peers'"):
        return False
    return bool(await store._one("SELECT 1 FROM peers LIMIT 1"))


# --------------------------------------------------------------------------- #
# Claims, for the watcher
# --------------------------------------------------------------------------- #
async def may_transcribe(store, cfg: Any, path: Path, first_seen: float, why: Optional[Dict[str, Any]] = None) -> bool:
    """With nodes: transcribe a file only once among them (a claim), and leave new ones to a faster node seen
    recently for node_defer_minutes. `why` gets the reason when it's no: the node, and until when."""
    if not await has_peers(store):
        return True
    from .audio import content_key
    try:
        fp = await asyncio.to_thread(content_key, path)
    except OSError:
        return True
    return await may_take(store, cfg, fp, first_seen, why)


def remote_fp(uri: str, size: int, modified: float) -> str:
    """A recording on a remote, the same on every node that lists it (its path, size and time: not its bytes, which
    would mean fetching it first)."""
    return "remote:" + hashlib.sha1(f"{uri}|{int(size)}|{int(modified)}".encode("utf-8", "surrogatepass")).hexdigest()


async def held_elsewhere(store, fp: str) -> Optional[Dict[str, Any]]:
    """Another node's live claim on fp (without claiming it): {reason, node, until}, else None."""
    await R.ensure(store)
    c = await store._one("SELECT node, until FROM node_claims WHERE fp = ?", (fp,))
    if not c or c["node"] == identity().id or (c["until"] or 0) <= time.time():
        return None
    p = await store._one("SELECT name FROM peers WHERE id = ?", (c["node"],))
    return {"reason": "claimed", "node": (p or {}).get("name") or c["node"][:7], "until": c["until"]}


async def may_take(store, cfg: Any, fp: str, first_seen: float, why: Optional[Dict[str, Any]] = None,
                   hours: float = 6.0) -> bool:
    """A claim on fp (a file's content key, or a remote recording's remote_fp) for this node, so only one node takes
    it; a new one is left to a faster node seen recently for node_defer_minutes, unless that node says it's busy."""
    if not await has_peers(store):
        return True
    await R.ensure(store)
    defer = float(getattr(cfg, "node_defer_minutes", 0) or 0)
    if defer > 0 and time.time() - first_seen < defer * 60:
        mine = hello_info(cfg)["weight"]
        for p in await peers(store):
            info = p.get("info") or {}
            load = info.get("load") or {}
            busy = load.get("free") is False and (load.get("at") or 0) > time.time() - 900
            if (p.get("last_seen") or 0) > time.time() - 900 and float(info.get("weight") or 0) > mine and not busy:
                if why is not None:
                    why.update(reason="deferred", node=p.get("name") or p["id"][:7], until=first_seen + defer * 60)
                return False  # a faster node is about (and not busy): give it the first go
    if await R.claim(store, fp, identity().id, hours):
        return True
    if why is not None:
        c = await store._one("SELECT node, until FROM node_claims WHERE fp = ?", (fp,))
        p = await store._one("SELECT name FROM peers WHERE id = ?", (c["node"],)) if c else None
        why.update(reason="claimed", node=(p or {}).get("name") or (c or {}).get("node", "")[:7],
                   until=(c or {}).get("until"))
    return False


# --------------------------------------------------------------------------- #
# Setting a node up over SSH
# --------------------------------------------------------------------------- #
def project_root() -> Path:
    return Path(__file__).resolve().parent.parent


def _ssh_base(spec: Dict[str, Any], askpass: Optional[str]) -> List[str]:
    cmd = ["ssh", "-p", str(int(spec.get("port") or 22)), "-o", "StrictHostKeyChecking=accept-new",
           "-o", "ConnectTimeout=15", "-o", "ServerAliveInterval=30"]
    if spec.get("key"):
        cmd += ["-i", str(Path(spec["key"]).expanduser())]
    if not askpass:
        cmd += ["-o", "BatchMode=yes"]
    user = spec.get("user")
    return cmd + [f"{user}@{spec['host']}" if user else spec["host"]]


def _ssh_env(spec: Dict[str, Any], tmp: Path) -> Optional[Dict[str, str]]:
    """A password, when given, goes to ssh through SSH_ASKPASS (never on a command line or on disk for long)."""
    if not spec.get("password"):
        return None
    helper = tmp / "askpass.sh"
    helper.write_text('#!/bin/sh\nprintf "%s\\n" "$PYTTS_SSH_PASSWORD"\n')
    helper.chmod(0o700)
    return {**os.environ, "SSH_ASKPASS": str(helper), "SSH_ASKPASS_REQUIRE": "force", "DISPLAY": os.environ.get("DISPLAY", ":0"),
            "PYTTS_SSH_PASSWORD": spec["password"]}


async def _run(cmd: List[str], env: Optional[Dict[str, str]], emit: Callable, stdin: Optional[bytes] = None,
               timeout: float = 3600) -> str:
    proc = await asyncio.create_subprocess_exec(*cmd, stdin=asyncio.subprocess.PIPE if stdin is not None else
                                                asyncio.subprocess.DEVNULL, stdout=asyncio.subprocess.PIPE,
                                                stderr=asyncio.subprocess.STDOUT, env=env)
    if stdin is not None:
        proc.stdin.write(stdin)
        await proc.stdin.drain()
        proc.stdin.close()
    lines = []

    async def read():
        async for raw in proc.stdout:
            line = raw.decode(errors="replace").rstrip()
            lines.append(line)
            if line:
                emit({"type": "log", "message": line[:300]})
    await asyncio.wait_for(read(), timeout)
    code = await proc.wait()
    if code != 0:
        tail = [x for x in lines if x.strip()][-3:]
        raise RuntimeError(f"{' '.join(cmd[:1])} exited {code}: {' / '.join(tail)}")
    return "\n".join(lines)


def _bundle() -> bytes:
    """pytts as it is here (code, launcher, the built web app), to unpack on the node."""
    root = project_root()
    if not (root / "bin" / "pytts").is_file():
        raise RuntimeError("setting nodes up needs pytts from a source copy or release zip (with bin/pytts)")
    buf = io.BytesIO()
    skip = {"__pycache__", ".pytest_cache", "node_modules", ".git", "whisper.cpp", "runs", "build", ".aladdin"}
    with tarfile.open(fileobj=buf, mode="w:gz") as tar:
        for name in ("pytts", "bin", "pyproject.toml", "README.md", "CHANGES.md"):
            p = root / name
            if p.exists():
                tar.add(p, arcname=name, filter=lambda ti: None if set(Path(ti.name).parts) & skip else ti)
    return buf.getvalue()


def local_address(host: str, port: int) -> str:
    """This machine's address as the node will see it."""
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
            s.connect((socket.gethostbyname(host), 9))
            return f"{s.getsockname()[0]}:{port}"
    except OSError:
        return f"{socket.gethostname()}:{port}"


def json_in(text: str, key: str) -> Dict[str, Any]:
    """The last JSON object with `key` in a command's output, printed compact or over several lines, after
    whatever else it printed."""
    import re
    dec = json.JSONDecoder()
    for m in reversed(list(re.finditer(r"(?m)^[ \t]*\{", text))):
        try:
            obj, _ = dec.raw_decode(text, text.index("{", m.start()))
        except ValueError:
            continue
        if isinstance(obj, dict) and key in obj:
            return obj
    tail = text.strip().splitlines()[-3:] if text.strip() else ["nothing"]
    raise RuntimeError(f"pytts node init there didn't answer as expected (it said: {' / '.join(tail)})")


async def setup_node(cfg: Any, store, spec: Dict[str, Any], emit: Callable[[Dict[str, Any]], None],
                     service: Optional[NodeService] = None) -> Dict[str, Any]:
    """Install pytts on a machine over SSH, make it a node that trusts this one (and the other way), start it."""
    if not spec.get("host"):
        raise ValueError("which machine? (host)")
    if P.noise_ready():
        raise RuntimeError(f"nodes talk over Noise: {P.noise_ready()}")
    me = identity()
    install = spec.get("dir") or "~/pytts"
    port = int(spec.get("node_port") or DEFAULT_PORT)
    device = spec.get("device") or "auto"
    if device not in ("auto", "cuda", "mps", "cpu"):
        raise ValueError("device: auto, cuda, mps or cpu")
    with tempfile.TemporaryDirectory(prefix="pytts_node_") as t:
        env = _ssh_env(spec, Path(t))
        ssh = _ssh_base(spec, env and env.get("SSH_ASKPASS"))

        def step(name: str, done: int):
            emit({"type": "progress", "step": name, "done": done, "total": 6})
        step("connecting", 0)
        probe = await _run(ssh + ["uname -sm; command -v python3 || echo no-python3; "
                                  "(nvidia-smi --query-gpu=name,memory.total --format=csv,noheader 2>/dev/null | head -1) "
                                  "|| true; nproc 2>/dev/null || sysctl -n hw.ncpu"], env, emit, timeout=60)
        gpu = next((ln for ln in probe.splitlines() if "MiB" in ln), "")
        if device == "cuda" and not gpu:
            emit({"type": "note", "text": "no NVIDIA GPU answered nvidia-smi there; cuda is set anyway, as you asked"})
        step("copying pytts", 1)
        q = shlex.quote
        target = install if install.startswith("/") else install.replace("~/", "$HOME/", 1)
        await _run(ssh + [f"mkdir -p \"{target}\" && tar xzf - -C \"{target}\""], env, emit, stdin=_bundle(), timeout=1800)
        for name in ("rclone.conf", "storage-keys.json"):  # its remotes and stores, so the same paths work there
            src = S.HOME / name
            if src.is_file():
                await _run(ssh + [f"mkdir -p \"$HOME/.config/pytts\" && umask 077 && cat > \"$HOME/.config/pytts/{name}\""],
                           env, emit, stdin=src.read_bytes(), timeout=120)
        step("installing (its first run sets up Python and the models' libraries)", 2)
        ours = spec.get("this_address") or local_address(spec["host"], int(getattr(cfg, "node_port", DEFAULT_PORT)))
        back = [{"there": m["here"], "here": m["there"]} for m in spec.get("paths") or [] if m.get("here") and m.get("there")]
        init = [f"\"{target}/bin/pytts\"", "node", "init", "--name", q(spec.get("name") or spec["host"]),
                "--port", str(port), "--device", device, "--trust-pubkey", me.pubkey,
                "--trust-name", q(getattr(cfg, "node_name", "") or socket.gethostname()),
                "--trust-address", q(ours), "--paths", q(json.dumps(back)), "--json"]
        for k, v in (spec.get("env") or {}).items():
            init += ["--env", q(f"{k}={v}")]
        out = await _run(ssh + [" ".join(init)], env, emit, timeout=3600)
        info = json_in(out, "pubkey")
        step("starting it as a service", 3)
        if spec.get("service", True):
            watch = "" if spec.get("transcribe", True) else " --no-watch"  # sync only: it keeps a copy, transcribes nothing
            await _run(ssh + [f"\"{target}/bin/pytts\" service install{watch} && "
                              f"(loginctl enable-linger \"$USER\" 2>/dev/null || true)"], env, emit, timeout=300)
        step("trusting it here", 4)
        opts = {"ssh": {k: spec.get(k) for k in ("host", "user", "port", "key") if spec.get(k)}, "dir": install,
                "device": device, "env": spec.get("env") or {}, "paths": spec.get("paths") or [],
                "transcribe": bool(spec.get("transcribe", True))}
        pid = await add_peer(store, info["pubkey"], spec.get("name") or spec["host"], [f"{spec['host']}:{port}"], opts)
        if info["id"] != pid:
            raise RuntimeError("the node's id doesn't match its key")
    step("first sync", 5)
    result: Dict[str, Any] = {"id": pid, "gpu": gpu or info.get("gpu", ""), "device": device}
    if service is not None:
        await service.start(listen=True)
        p = next(x for x in await peers(store) if x["id"] == pid)
        for _ in range(12):  # its service may take a little while to come up
            res = await service.sync_peer(p)
            if "error" not in res:
                result["sync"] = res
                break
            await asyncio.sleep(10)
        else:
            result["sync"] = {"error": "not answering yet: it will sync when it's up"}
    step("done", 6)
    return result


async def update_node(cfg: Any, store, p: Dict[str, Any], emit: Callable[[Dict[str, Any]], None],
                      password: str = "", service: Optional["NodeService"] = None) -> Dict[str, Any]:
    """Bring a node set up from here to this node's pytts: copy it over SSH again and restart its service."""
    from . import __version__
    opts = p.get("options") or {}
    ssh_opts = {k: v for k, v in (opts.get("ssh") or {}).items() if v}
    if not ssh_opts.get("host"):
        raise ValueError("this node wasn't set up from here (no SSH details kept): update it there - unzip the new "
                         "pytts over the old one and restart pytts serve (or its service)")
    spec = {**ssh_opts, "password": password}
    install = opts.get("dir") or "~/pytts"
    target = install if install.startswith("/") else install.replace("~/", "$HOME/", 1)
    with tempfile.TemporaryDirectory(prefix="pytts_node_") as t:
        env = _ssh_env(spec, Path(t))
        ssh = _ssh_base(spec, env and env.get("SSH_ASKPASS"))

        def step(name: str, done: int):
            emit({"type": "progress", "step": name, "done": done, "total": 4})
        step("connecting", 0)
        await _run(ssh + ["uname -sm"], env, emit, timeout=60)
        step(f"copying pytts {__version__}", 1)
        await _run(ssh + [f"mkdir -p \"{target}\" && tar xzf - -C \"{target}\""], env, emit, stdin=_bundle(), timeout=1800)
        step("restarting it", 2)
        watch = "" if opts.get("transcribe", True) else " --no-watch"
        await _run(ssh + [f"\"{target}/bin/pytts\" service install{watch} && (systemctl --user restart pytts.service "
                          f"2>/dev/null || true) && (loginctl enable-linger \"$USER\" 2>/dev/null || true)"],
                   env, emit, timeout=1800)
    step("syncing", 3)
    result: Dict[str, Any] = {"id": p["id"], "version": __version__}
    if service is not None:
        for _ in range(18):  # its first start may set Python up again
            res = await service.sync_peer(p)
            if "error" not in res:
                result["sync"] = res
                break
            await asyncio.sleep(10)
        else:
            result["sync"] = {"error": "not answering yet: it will sync when it's up"}
    step("done", 4)
    return result


async def init_here(cfg: Any, store, name: str, port: int, device: str, env: Dict[str, str], trust_pubkey: str,
                    trust_name: str, trust_address: str, paths: List[Dict[str, str]]) -> Dict[str, Any]:
    """`pytts node init` on a new node: its settings and key, and trust in the node that set it up."""
    values = {"node_name": name, "node_port": port}
    if device:
        values["device"] = device
    S.set_config_values(values)
    if env:
        write_env(env)
    ident = identity()
    if trust_pubkey:
        await add_peer(store, trust_pubkey, trust_name, [trust_address] if trust_address else [],
                       {"paths": paths or [], "set_us_up": True})
    return {"id": ident.id, "pubkey": ident.pubkey, "name": name, "port": port, "gpu": hello_info(cfg)["gpu"]}
