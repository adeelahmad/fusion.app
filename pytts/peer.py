"""Talking to other pytts nodes: each has a static X25519 key (its identity; the node ID is derived from it,
Syncthing-style), and nodes talk over TCP inside the Noise protocol (Noise_XX_25519_ChaChaPoly_BLAKE2s):
mutual authentication by those keys, forward secrecy, everything encrypted. A node only talks to nodes whose
keys it was given (by the SSH set-up, or by you).

On the wire: Noise handshake and transport messages framed by a 2-byte length; inside, application messages
framed by a 4-byte length (split over as many Noise messages as they need), JSON. Either side can send a
request ({"rid": n, ...}) and the other answers ({"re": n, ...}), so both pull over one connection."""

import asyncio
import base64
import hashlib
import itertools
import json
import os
import struct
from pathlib import Path
from typing import Any, Awaitable, Callable, Dict, List, Optional, Tuple

PROTOCOL = b"Noise_XX_25519_ChaChaPoly_BLAKE2s"
PROLOGUE = b"pytts-node/1"
MAX_NOISE = 65535 - 16       # a transport message's payload (16: the AEAD tag)
MAX_MESSAGE = 256 * 1024 * 1024


class PeerError(RuntimeError):
    pass


def noise_missing() -> List[str]:
    """The libraries Noise needs that aren't here (noiseprotocol, and the cryptography it runs on)."""
    from . import bootstrap
    return [req for mod, req in bootstrap.FEATURES["nodes"] if not bootstrap.have(mod)]


def noise_ready() -> str:
    """'' when Noise works here, else what's missing and the command that adds it (pytts adds it itself when the
    first node is added, or from the Nodes page)."""
    try:
        import noise.connection  # noqa: F401  (and cryptography under it)
        return ""
    except Exception as e:  # not installed, or a cryptography it can't load with
        lacking = noise_missing()
        if lacking:
            from . import bootstrap
            return f"needs {', '.join(lacking)}: {bootstrap.fix_hint(lacking, 'cpu')}"
        return f"the Noise library didn't load ({type(e).__name__}: {e})"


# X25519 (RFC 7748) for the node's own key, so its identity doesn't wait on cryptography (the Noise sessions
# themselves use cryptography's constant-time X25519). Used when cryptography isn't installed.
_P = 2 ** 255 - 19
_A24 = 121665


def _x25519(k: bytes, u: bytes) -> bytes:
    kb = bytearray(k)
    kb[0] &= 248
    kb[31] &= 127
    kb[31] |= 64
    n = int.from_bytes(kb, "little")
    ub = bytearray(u)
    ub[31] &= 127
    x1 = int.from_bytes(ub, "little") % _P
    x2, z2, x3, z3, swap = 1, 0, x1, 1, 0
    for t in range(254, -1, -1):
        bit = (n >> t) & 1
        if swap ^ bit:
            x2, x3, z2, z3 = x3, x2, z3, z2
        swap = bit
        a, b = (x2 + z2) % _P, (x2 - z2) % _P
        aa, bb = a * a % _P, b * b % _P
        e = (aa - bb) % _P
        c, d = (x3 + z3) % _P, (x3 - z3) % _P
        da, cb = d * a % _P, c * b % _P
        x3, z3 = (da + cb) ** 2 % _P, x1 * (da - cb) ** 2 % _P
        x2, z2 = aa * bb % _P, e * (aa + _A24 * e) % _P
    if swap:
        x2, z2 = x3, z3
    return (x2 * pow(z2, _P - 2, _P) % _P).to_bytes(32, "little")


def public_key(private: bytes) -> bytes:
    """The X25519 public key of a 32-byte private key."""
    if len(private) != 32:
        raise PeerError("a node key is 32 bytes")
    try:
        from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey
        from cryptography.hazmat.primitives import serialization
    except ImportError:
        return _x25519(private, (9).to_bytes(32, "little"))
    return X25519PrivateKey.from_private_bytes(private).public_key().public_bytes(
        serialization.Encoding.Raw, serialization.PublicFormat.Raw)


def new_private_key() -> bytes:
    k = bytearray(os.urandom(32))
    k[0] &= 248
    k[31] &= 127
    k[31] |= 64
    return bytes(k)


class Identity:
    def __init__(self, private: bytes):
        self.private = private
        self.public = public_key(private)
        self.id = node_id(self.public)

    @classmethod
    def load(cls, home: Path) -> "Identity":
        """The node's key (made once, readable by you only)."""
        p = home / "node.key"
        if not p.is_file():
            home.mkdir(parents=True, exist_ok=True)
            try:
                fd = os.open(str(p), os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
            except FileExistsError:
                pass  # made by another pytts a moment ago
            else:
                with os.fdopen(fd, "wb") as f:
                    f.write(new_private_key())
        return cls(p.read_bytes())

    @property
    def pubkey(self) -> str:
        return self.public.hex()


def node_id(public: bytes) -> str:
    """ABCDEFG-HIJKLMN-... : base32 of the key's SHA-256, in groups of 7 (like Syncthing's device IDs)."""
    b = base64.b32encode(hashlib.sha256(public).digest()).decode().rstrip("=")[:49]
    return "-".join(b[i:i + 7] for i in range(0, 49, 7))


# --------------------------------------------------------------------------- #
# The channel
# --------------------------------------------------------------------------- #
async def _read_frame(reader: asyncio.StreamReader) -> bytes:
    head = await reader.readexactly(2)
    return await reader.readexactly(struct.unpack(">H", head)[0])


def _frame(b: bytes) -> bytes:
    return struct.pack(">H", len(b)) + b


class Channel:
    def __init__(self, reader, writer, noise, remote: bytes):
        self.reader, self.writer, self.noise, self.remote = reader, writer, noise, remote
        self.buf = bytearray()
        self.lock = asyncio.Lock()

    @property
    def remote_id(self) -> str:
        return node_id(self.remote)

    async def send(self, obj: Dict[str, Any]) -> None:
        data = json.dumps(obj, ensure_ascii=False, separators=(",", ":")).encode()
        if len(data) > MAX_MESSAGE:
            raise PeerError("message too large")
        payload = struct.pack(">I", len(data)) + data
        async with self.lock:
            for i in range(0, len(payload), MAX_NOISE):
                self.writer.write(_frame(self.noise.encrypt(payload[i:i + MAX_NOISE])))
            await self.writer.drain()

    async def recv(self) -> Dict[str, Any]:
        while True:
            if len(self.buf) >= 4:
                n = struct.unpack(">I", self.buf[:4])[0]
                if n > MAX_MESSAGE:
                    raise PeerError("message too large")
                if len(self.buf) >= 4 + n:
                    data = bytes(self.buf[4:4 + n])
                    del self.buf[:4 + n]
                    return json.loads(data)
            self.buf += self.noise.decrypt(await _read_frame(self.reader))

    async def close(self) -> None:
        try:
            self.writer.close()
            await self.writer.wait_closed()
        except Exception:
            pass


async def handshake(reader, writer, ident: Identity, initiator: bool, timeout: float = 15) -> Channel:
    from noise.connection import Keypair, NoiseConnection
    nc = NoiseConnection.from_name(PROTOCOL)
    (nc.set_as_initiator if initiator else nc.set_as_responder)()
    nc.set_prologue(PROLOGUE)
    nc.set_keypair_from_private_bytes(Keypair.STATIC, ident.private)
    nc.start_handshake()

    seen: Dict[str, bytes] = {}

    def remember() -> None:  # the other side's static key, while the handshake state still holds it
        hs = getattr(nc.noise_protocol, "handshake_state", None)
        if hs is not None and getattr(hs, "rs", None) is not None:
            seen["rs"] = hs.rs.public_bytes

    async def run():
        if initiator:
            writer.write(_frame(nc.write_message()))       # -> e
            await writer.drain()
            nc.read_message(await _read_frame(reader))     # <- e, ee, s, es
            remember()
            writer.write(_frame(nc.write_message()))       # -> s, se
            await writer.drain()
        else:
            nc.read_message(await _read_frame(reader))
            writer.write(_frame(nc.write_message()))
            await writer.drain()
            msg = await _read_frame(reader)                # <- s, se: the last read finishes the handshake
            hs = nc.noise_protocol.handshake_state
            orig = hs.read_message

            def keep(message, payload_buffer):
                out = orig(message, payload_buffer)
                if hs.rs is not None:
                    seen["rs"] = hs.rs.public_bytes
                return out
            hs.read_message = keep
            nc.read_message(msg)
    await asyncio.wait_for(run(), timeout)
    if not nc.handshake_finished or "rs" not in seen:
        raise PeerError("handshake didn't finish")
    return Channel(reader, writer, nc, seen["rs"])


async def connect(address: str, ident: Identity, timeout: float = 8) -> Channel:
    host, _, port = address.rpartition(":")
    reader, writer = await asyncio.wait_for(asyncio.open_connection(host.strip("[]"), int(port)), timeout)
    try:
        return await handshake(reader, writer, ident, True)
    except BaseException:
        writer.close()
        raise


# --------------------------------------------------------------------------- #
# Requests both ways over one channel
# --------------------------------------------------------------------------- #
Handler = Callable[[Dict[str, Any]], Awaitable[Dict[str, Any]]]


class Session:
    """Run a channel: requests from the other side go to `handler`; request() sends ours and waits."""

    def __init__(self, ch: Channel, handler: Handler):
        self.ch, self.handler = ch, handler
        self.pending: Dict[int, asyncio.Future] = {}
        self.ids = itertools.count(1)
        self.task: Optional[asyncio.Task] = None
        self.closed = asyncio.Event()
        self.last_asked = ""  # the last request sent (what a timeout was waiting for)

    def start(self) -> "Session":
        self.task = asyncio.ensure_future(self._loop())
        return self

    async def _loop(self) -> None:
        try:
            while True:
                msg = await self.ch.recv()
                if "re" in msg:
                    fut = self.pending.pop(msg["re"], None)
                    if fut and not fut.done():
                        fut.set_result(msg)
                elif "rid" in msg:
                    asyncio.ensure_future(self._answer(msg))
        except (asyncio.IncompleteReadError, ConnectionError, PeerError, OSError):
            pass
        except Exception:
            pass
        finally:
            self.closed.set()
            for fut in self.pending.values():
                if not fut.done():
                    fut.set_exception(PeerError("the other node went away"))

    async def _answer(self, msg: Dict[str, Any]) -> None:
        try:
            out = await self.handler(msg)
        except Exception as e:
            out = {"error": f"{type(e).__name__}: {e}"}
        try:
            await self.ch.send({**out, "re": msg["rid"]})
        except Exception:
            pass

    async def request(self, msg: Dict[str, Any], timeout: float = 120) -> Dict[str, Any]:
        rid = next(self.ids)
        fut = asyncio.get_running_loop().create_future()
        self.pending[rid] = fut
        self.last_asked = f"asked {msg.get('t')!r}, waited {timeout:.0f} s"
        await self.ch.send({**msg, "rid": rid})
        try:
            out = await asyncio.wait_for(fut, timeout)
        except asyncio.TimeoutError:
            raise asyncio.TimeoutError(f"no answer to {msg.get('t')!r} in {timeout:.0f} s") from None
        finally:
            self.pending.pop(rid, None)
        if out.get("error"):
            raise PeerError(out["error"])
        return out

    async def close(self) -> None:
        await self.ch.close()
        if self.task:
            self.task.cancel()


async def serve(host: str, port: int, ident: Identity, trusted: Callable[[bytes], Awaitable[bool]],
                on_session: Callable[[Channel], Awaitable[None]]) -> asyncio.base_events.Server:
    """Listen for nodes: after the handshake, a key that isn't trusted is dropped."""
    async def handle(reader, writer):
        try:
            ch = await handshake(reader, writer, ident, False)
        except Exception:
            writer.close()
            return
        try:
            known = await trusted(ch.remote)
        except Exception:  # (pytts stopping: the catalogue is closed)
            known = False
        if not known:
            await ch.close()
            return
        try:
            await on_session(ch)
        finally:
            await ch.close()
    return await asyncio.start_server(handle, host, port)


def parse_address(addr: str, default_port: int) -> Tuple[str, int]:
    host, sep, port = addr.rpartition(":")
    if not sep or not port.isdigit() or (host.count(":") and not host.startswith("[")):
        return addr.strip("[]"), default_port
    return host.strip("[]"), int(port)
