"""A node's identity needs nothing installed (X25519 in Python when cryptography isn't there), so the Nodes page
works before Noise is: it says what's missing and installs it (here: pretended)."""

import os
import sys

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings, sse  # noqa: F401  (fixtures)

RFC7748 = [  # (scalar, u, X25519(scalar, u)): section 5.2, then Alice's and Bob's keys from section 6.1
    ("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4",
     "e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c",
     "c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552"),
    ("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a", "09" + "00" * 31,
     "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a"),
    ("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb", "09" + "00" * 31,
     "de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f"),
    ("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a",  # Alice with Bob's public key
     "de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f",
     "4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742"),
]


def test_x25519_in_python():
    from pytts import peer as P
    for k, u, out in RFC7748:
        assert P._x25519(bytes.fromhex(k), bytes.fromhex(u)).hex() == out
    crypto = pytest.importorskip("cryptography.hazmat.primitives.asymmetric.x25519")
    from cryptography.hazmat.primitives import serialization
    for _ in range(20):  # the same public key as cryptography's (and so the Noise library's) for any key
        k = os.urandom(32)
        theirs = crypto.X25519PrivateKey.from_private_bytes(k).public_key().public_bytes(
            serialization.Encoding.Raw, serialization.PublicFormat.Raw)
        assert P._x25519(k, (9).to_bytes(32, "little")) == theirs
        assert P.public_key(k) == theirs


def _hide(monkeypatch, *tops):
    """Make these packages look uninstalled; returns what puts them back (what installing them would do)."""
    saved = {n: m for n, m in sys.modules.items() if n.split(".")[0] in tops}
    for n in list(saved) + list(tops):
        monkeypatch.setitem(sys.modules, n, None)

    def put_back():
        for n in tops:
            if n not in saved:
                sys.modules.pop(n, None)
        sys.modules.update(saved)
    return put_back


def test_nodes_page_before_noise(demo, monkeypatch):
    pytest.importorskip("cryptography")
    pytest.importorskip("noise.connection")
    from pytts import bootstrap, peer as P
    from pytts import settings as S
    installed = _hide(monkeypatch, "cryptography", "noise")
    assert P.noise_missing() == ["cryptography", "noiseprotocol"]
    assert P.noise_ready().startswith("needs cryptography, noiseprotocol: ") and "install" in P.noise_ready()

    calls = []

    def fake_ensure(features, device="", auto=True, log=print):
        calls.append(list(features))
        log("installing cryptography noiseprotocol")
        installed()
        return {f: "" for f in features}
    monkeypatch.setattr(bootstrap, "ensure", fake_ensure)

    async def go(c, H):
        r = await c.get("/api/nodes", headers=H)
        assert r.status == 200, await r.text()
        me = (await r.json())["self"]
        assert me["noise_missing"] == ["cryptography", "noiseprotocol"] and me["noise"].startswith("needs ")
        key = S.HOME / "node.key"
        assert len(key.read_bytes()) == 32 and (key.stat().st_mode & 0o777) == 0o600
        assert len(me["id"]) == 55 and me["id"].count("-") == 6
        r = await c.post("/api/nodes/install", headers=H, json={})
        evs = await sse(c, H, (await r.json())["job"])
        job = evs[-1]["job"]
        assert job["status"] == "done", job["error"]
        assert calls == [["nodes"]] and any("installing" in (e.get("text") or "") for e in evs if e.get("type") == "note")
        after = (await (await c.get("/api/nodes", headers=H)).json())["self"]
        assert after["noise"] == "" and after["noise_missing"] == [] and after["id"] == me["id"]
        from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey
        from cryptography.hazmat.primitives import serialization
        lib = X25519PrivateKey.from_private_bytes(key.read_bytes()).public_key().public_bytes(
            serialization.Encoding.Raw, serialization.PublicFormat.Raw)
        assert lib.hex() == me["pubkey"]  # the key made without cryptography is the one Noise will use
    run_web(settings(), go)
