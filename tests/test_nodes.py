"""Nodes: Noise sessions between keys that trust each other, and active-active replication of the catalogue
(edits both ways, a conflict settled the same way on both with the losing words kept, new recordings,
voices, claims)."""

import asyncio
import socket

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, settings  # noqa: F401  (fixtures)

pytest.importorskip("noise")


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def test_noise_sessions(tmp_path):
    from pytts import peer as P
    a, b, c = (P.Identity.load(tmp_path / x) for x in "abc")
    assert a.id != b.id and a.id.count("-") == 6 and P.Identity.load(tmp_path / "a").pubkey == a.pubkey
    assert oct((tmp_path / "a" / "node.key").stat().st_mode & 0o777) == "0o600"

    async def go():
        got = {}

        async def echo(m):
            return {"echo": m.get("x"), "big": "y" * 300_000 if m.get("big") else ""}

        async def trusted(pub):
            return pub == a.public

        async def on_session(ch):
            got["s"] = P.Session(ch, echo).start()
            await got["s"].closed.wait()
        srv = await P.serve("127.0.0.1", 0, b, trusted, on_session)
        port = srv.sockets[0].getsockname()[1]
        ch = await P.connect(f"127.0.0.1:{port}", a)
        assert ch.remote == b.public and ch.remote_id == b.id
        s = P.Session(ch, echo).start()
        r = await s.request({"x": 1, "big": True})
        assert r["echo"] == 1 and len(r["big"]) == 300_000          # split over many Noise messages
        await asyncio.sleep(0.05)
        assert (await got["s"].request({"x": 2}))["echo"] == 2      # and the other way, same connection
        await s.close()
        ch2 = await P.connect(f"127.0.0.1:{port}", c)               # a key it wasn't given
        s2 = P.Session(ch2, echo).start()
        with pytest.raises(Exception):
            await s2.request({"x": 3}, timeout=3)
        srv.close()
    asyncio.run(go())


def test_two_nodes_active_active(demo, tmp_path):
    from pytts import catalog as C, nodes as N, peer as P, replicate as R
    from pytts.store import Store
    ia, ib = P.Identity.load(tmp_path / "ka"), P.Identity.load(tmp_path / "kb")
    pa, pb = free_port(), free_port()

    async def go():
        A = await Store(str(demo / "home" / "pytts.db")).open()
        B = await Store(str(tmp_path / "b.db")).open()                # a new node: empty
        try:
            sa = N.NodeService(settings(node_port=pa, node_host="127.0.0.1"), A, log=lambda m: None, ident=ia)
            sb = N.NodeService(settings(node_port=pb, node_host="127.0.0.1"), B, log=lambda m: None, ident=ib)
            await N.add_peer(A, ib.pubkey, "B", [f"127.0.0.1:{pb}"], {})
            await N.add_peer(B, ia.pubkey, "A", [f"127.0.0.1:{pa}"], {})
            await sb.listen()
            pB = (await N.peers(A))[0]

            async def sync():
                r = await sa.sync_peer(pB)
                assert "error" not in r, r
                return r

            async def line(store, fp_of, idx):
                m = await store._one("SELECT id FROM media WHERE content_key = ?", (fp_of,))
                return (await store._one("SELECT text FROM segments WHERE media_id = ? AND idx = ?", (m["id"], idx)))["text"]
            r = await sync()                                           # everything to the new node
            assert r["gave"]["take"] >= 5
            fps = {r["id"]: r["content_key"] for r in await A._all("SELECT id, content_key FROM media")}
            assert len({x["content_key"] for x in await B._all("SELECT content_key FROM media")}) == 5
            assert (await B._one("SELECT COUNT(*) AS n FROM segments"))["n"] == (await A._one("SELECT COUNT(*) AS n FROM segments"))["n"]
            assert {v["name"] for v in await B._all("SELECT name FROM voices")} >= {"Hina", "Ali", "Sara"}
            r = await sync()                                           # nothing changed: nothing moves
            assert not r["gave"].get("take") and not r["took"].get("take")
            # an edit here reaches there, and one there comes here
            await C.edit_segment(A, 1, 0, "Tariq sahab aaj raat ko khana jaldi khayenge")
            await sync()
            assert await line(B, fps[1], 0) == "Tariq sahab aaj raat ko khana jaldi khayenge"
            mb = (await B._one("SELECT id FROM media WHERE content_key = ?", (fps[2],)))["id"]
            await C.edit_segment(B, mb, 0, "let's go through the budget on Monday")
            await sync()
            assert await line(A, fps[2], 0) == "let's go through the budget on Monday"
            # both change the same line while apart: both end with the same words, the other words kept
            await C.edit_segment(A, 3, 0, "version from A")
            m3 = (await B._one("SELECT id FROM media WHERE content_key = ?", (fps[3],)))["id"]
            await C.edit_segment(B, m3, 0, "version from B")
            await sync()
            await sync()
            ta, tb = await line(A, fps[3], 0), await line(B, fps[3], 0)
            assert ta == tb and ta in ("version from A", "version from B")
            lost = "version from B" if ta == "version from A" else "version from A"
            kept = await A._all("SELECT data FROM versions WHERE media_id = 3") + await B._all(
                "SELECT data FROM versions WHERE media_id = ?", (m3,))
            from pytts.versions import _unpack
            assert any(any((r.get("text") or "") == lost for r in _unpack(v["data"])) for v in kept)
            # a recording only the new node has (its own file) comes here, searchable
            cur = await B.db.execute("INSERT INTO media(path, name, ext, dir, size, content_key) VALUES "
                                     "('/srv/rec/new.m4a', 'new.m4a', 'm4a', '/srv/rec', 10, 'fp-new')")
            await B.db.execute("INSERT INTO results(media_id, kind, status, language, updated) VALUES (?, 'ok', 'ok', 'english', 1)",
                               (cur.lastrowid,))
            await B.db.execute("INSERT INTO segments(media_id, idx, t0, t1, speaker, text) VALUES (?, 0, 0, 2, 'S1', "
                               "'the zebra crossing on the node')", (cur.lastrowid,))
            await B.db.commit()
            await sync()
            m = await A._one("SELECT id, path FROM media WHERE content_key = 'fp-new'")
            assert m and m["path"].startswith("node:")
            res = await C.search(A, C.Query("zebra crossing"))
            assert m["id"] in {x["id"] for x in res["results"]}
            # names: a rename here is a rename there
            await A.rename_voice("Sara", "Sara Khan")
            await sync()
            assert await B._one("SELECT 1 FROM voices WHERE name = 'Sara Khan'")
            # claims: a file claimed here isn't transcribed there
            assert await R.claim(A, fps[4], ia.id)
            await sync()
            assert not await R.claim(B, fps[4], ib.id) and await R.claim(B, "fp-other", ib.id)
        finally:
            await sb.stop()
            await sa.stop()
            await A.close()
            await B.close()
    asyncio.run(go())


def test_node_init_and_paths(demo, tmp_path, monkeypatch):
    from pytts import nodes as N, peer as P, replicate as R
    from pytts.store import Store
    other = P.Identity.load(tmp_path / "other")

    async def go():
        store = await Store(str(demo / "home" / "pytts.db")).open()
        try:
            assert not await N.has_peers(store)
            out = await N.init_here(settings(), store, "proxmox", 8790, "cuda", {"CUDA_VISIBLE_DEVICES": "0"},
                                    other.pubkey, "laptop", "192.168.1.5:8790", [{"there": "/Users/a/NAS", "here": "/mnt/nas"}])
            assert out["id"] == N.identity().id and await N.has_peers(store)
            p = (await N.peers(store))[0]
            assert p["name"] == "laptop" and p["addresses"] == ["192.168.1.5:8790"] and p["id"] == other.id
            assert N.load_env()["CUDA_VISIBLE_DEVICES"] == "0"
            m = R.PathMap(p["options"]["paths"])
            assert m.here("/Users/a/NAS/calls/x.m4a") == "/mnt/nas/calls/x.m4a" and m.here("/elsewhere/x") is None
            with pytest.raises(ValueError):
                await N.add_peer(store, N.identity().pubkey, "me", [])
        finally:
            await store.close()
    asyncio.run(go())
    from pytts import settings as S
    import importlib
    importlib.reload(S)
    cfg, _ = S.load({}, None)
    assert cfg.device == "cuda" and cfg.node_name == "proxmox"


def test_reading_node_init_output():
    from pytts.nodes import json_in
    pretty = 'pytts: installing\n{\n  "id": "PFLS4TT-X",\n  "pubkey": "36ce",\n  "port": 8795\n}\n'
    assert json_in(pretty, "pubkey") == {"id": "PFLS4TT-X", "pubkey": "36ce", "port": 8795}
    assert json_in('noise {"x": 1}\n{"id": "A", "pubkey": "ff"}\nbye\n', "pubkey")["id"] == "A"
    with pytest.raises(RuntimeError) as e:
        json_in("Traceback: boom\n", "pubkey")
    assert "boom" in str(e.value)


def test_marking_changes_survives_upserts(demo):
    """Upserts on replicated tables (a claim taken again, a result saved again, a copy recorded again) while the
    change is still waiting to be published. 2.6 failed there: "UNIQUE constraint failed: node_dirty.kind,
    node_dirty.ref" (an upsert overrides its trigger's OR IGNORE), which broke syncs and runs on nodes."""
    from pytts import replicate as R
    from test_web import with_store

    async def go(store):
        await R.ensure(store)
        # a catalogue whose triggers an older pytts made: made again
        await store.db.execute("DROP TRIGGER node_node_claims_%d" % [i for i, t in enumerate(R._TRIGGERS)
                                                                     if t[0] == "node_claims"][0])
        idx = [i for i, t in enumerate(R._TRIGGERS) if t[0] == "node_claims"][0]
        await store.db.execute(f"CREATE TRIGGER node_node_claims_{idx} AFTER INSERT ON node_claims BEGIN INSERT OR "
                               "IGNORE INTO node_dirty(kind, ref) VALUES ('claim', NEW.fp); END")
        await store.db.execute("UPDATE meta SET value = '1' WHERE key = 'node_triggers'")
        await store.db.commit()
        store._replication_ready = False
        await R.ensure(store)
        old = await store._all("SELECT sql FROM sqlite_master WHERE type = 'trigger' AND sql LIKE '%OR IGNORE INTO node_dirty%'")
        assert not old
        assert await R.claim(store, "fp1", "me")
        assert await R.claim(store, "fp1", "me")                       # again, before it was published
        await store.db.execute("INSERT INTO node_claims(fp, node, at, until) VALUES ('fp1', 'other', 1, 2) "
                               "ON CONFLICT(fp) DO UPDATE SET node = excluded.node")   # as a sync applies one
        m = await store._one("SELECT id FROM media ORDER BY id LIMIT 1")
        for status in ("again", "and again"):
            await store.save_result(m["id"], None, kind="ok", status=status)
            await store.db.execute("INSERT INTO copies(media_id, store, path, at) VALUES (?, 'v:x', ?, 1) ON CONFLICT"
                                   "(media_id, store) DO UPDATE SET path = excluded.path", (m["id"], status))
        await store.db.commit()
        rows = {(r["kind"], r["ref"]) for r in await store._all("SELECT kind, ref FROM node_dirty")}
        assert ("claim", "fp1") in rows and ("rec", str(m["id"])) in rows
        assert await R.publish(store, "me") >= 1
    asyncio.run(with_store(go))


def test_a_document_that_fails_doesnt_stop_the_sync(demo, tmp_path, monkeypatch):
    """One document the other node can't take (2.7.0: "UNIQUE constraint failed: media.path" stopped every sync)
    is noted and tried again next time; everything else comes over."""
    from pytts import nodes as N, peer as P, replicate as R
    from pytts.store import Store
    ia, ib = P.Identity.load(tmp_path / "ka"), P.Identity.load(tmp_path / "kb")
    pa, pb = free_port(), free_port()
    real = R._apply_voice
    broken = {"on": True}

    async def flaky(store, uid, body):
        if broken["on"] and body and body.get("name") == "Sara":
            raise RuntimeError("UNIQUE constraint failed: something")
        return await real(store, uid, body)
    monkeypatch.setattr(R, "_apply_voice", flaky)

    async def go():
        A = await Store(str(demo / "home" / "pytts.db")).open()
        B = await Store(str(tmp_path / "b.db")).open()
        try:
            sa = N.NodeService(settings(node_port=pa, node_host="127.0.0.1"), A, log=lambda m: None, ident=ia)
            sb = N.NodeService(settings(node_port=pb, node_host="127.0.0.1"), B, log=lambda m: None, ident=ib)
            await N.add_peer(A, ib.pubkey, "B", [f"127.0.0.1:{pb}"], {})
            await N.add_peer(B, ia.pubkey, "A", [f"127.0.0.1:{pa}"], {})
            await sb.listen()
            pB = (await N.peers(A))[0]
            r = await sa.sync_peer(pB)
            assert "error" not in r, r
            assert r["gave"].get("failed") == 1 and r["gave"]["take"] >= 5            # the rest came over
            assert (await B._one("SELECT COUNT(*) AS n FROM media"))["n"] == 5
            assert not await B._one("SELECT 1 FROM voices WHERE name = 'Sara'")
            assert await B._one("SELECT 1 FROM voices WHERE name = 'Ali'")
            assert (await B._one("SELECT COUNT(*) AS n FROM node_retry"))["n"] == 1
            broken["on"] = False
            r = await sa.sync_peer(pB)
            assert "error" not in r, r
            assert await B._one("SELECT 1 FROM voices WHERE name = 'Sara'") and not await B._one("SELECT 1 FROM node_retry")
        finally:
            await sb.stop()
            await sa.stop()
            await A.close()
            await B.close()
    asyncio.run(go())


def test_a_stand_in_voice_never_wins_over_its_name(demo, tmp_path):
    """A recording that arrives before its voice gets a stand-in voice ("Voice abc123"); it's never published,
    and if one was (2.7.1 and older), the real name wins the conflict on both nodes."""
    from pytts import replicate as R
    from pytts.store import Store

    async def go():
        B = await Store(str(tmp_path / "b.db")).open()
        try:
            await R.ensure(B)
            vid = await R._voice_id(B, "u" * 32)
            await B.db.commit()
            assert (await B._one("SELECT name FROM voices WHERE id = ?", (vid,)))["name"] == "Voice uuuuuu"
            assert not await B._one("SELECT 1 FROM node_dirty WHERE kind = 'voice'")       # not published
            # one published by an older pytts, in conflict with the real name: the name wins
            stand_in = {"type": "voice", "uid": "u" * 32, "name": "Voice uuuuuu", "auto": 1, "centroid": None, "model": None}
            await R._put_local(B, "voice:" + "u" * 32, stand_in)
            await B.db.commit()
            real = {"type": "voice", "uid": "u" * 32, "name": "Sara", "auto": 0, "centroid": None, "model": None}
            doc = {"id": "voice:" + "u" * 32, "rev": "1-" + R._h(real), "revs": ["1-" + R._h(real)], "deleted": 0,
                   "body": real}
            assert await R.apply(B, doc, "PEER", R.PathMap(), "ME") == "take-conflict"
            assert (await B._one("SELECT name FROM voices WHERE id = ?", (vid,)))["name"] == "Sara"
        finally:
            await B.close()
    asyncio.run(go())


def _two_nodes(demo, tmp_path):
    from pytts import nodes as N, peer as P
    from pytts.store import Store
    ia, ib = P.Identity.load(tmp_path / "ka"), P.Identity.load(tmp_path / "kb")
    pa, pb = free_port(), free_port()

    async def up():
        A = await Store(str(demo / "home" / "pytts.db")).open()
        B = await Store(str(tmp_path / "b.db")).open()
        sa = N.NodeService(settings(node_port=pa, node_host="127.0.0.1"), A, log=lambda m: None, ident=ia)
        sb = N.NodeService(settings(node_port=pb, node_host="127.0.0.1"), B, log=lambda m: None, ident=ib)
        await N.add_peer(A, ib.pubkey, "pve", [f"127.0.0.1:{pb}"], {})
        await N.add_peer(B, ia.pubkey, "mac", [f"127.0.0.1:{pa}"], {})
        await sb.listen()
        return A, B, sa, sb

    async def down(A, B, sa, sb):
        await sb.stop()
        await sa.stop()
        await A.close()
        await B.close()
    return up, down


def test_a_busy_node_is_busy_not_offline_and_syncs_later(demo, tmp_path, monkeypatch):
    """The other node's catalogue locked past pytts's wait (another process writing there) - "PeerError:
    OperationalError: database is locked" failed the sync and showed the node offline. Now the sync takes what it
    can, says the node is busy (and why), keeps its place, and the rest comes with the next sync."""
    import sqlite3
    from pytts import nodes as N
    monkeypatch.setenv("PYTTS_BUSY_MS", "300")
    up, down = _two_nodes(demo, tmp_path)

    async def go():
        A, B, sa, sb = await up()
        try:
            other = sqlite3.connect(str(tmp_path / "b.db"), isolation_level=None)  # another process, writing
            other.execute("BEGIN IMMEDIATE")
            pB = (await N.peers(A))[0]
            r = await sa.sync_peer(pB)
            assert "error" not in r and "pve: its catalogue was busy while taking changes" in r["busy"], r
            assert r["gave"].get("busy") == 1
            row = (await N.peers(A))[0]
            assert row["status"] == "busy" and "next sync" in row["error"] and not row["last_sync"]
            assert not await B._one("SELECT 1 FROM node_retry")              # not the documents' fault
            assert not await B._one("SELECT 1 FROM node_checkpoints WHERE since > 0")
            other.execute("ROLLBACK")
            other.close()
            r = await sa.sync_peer(pB)                                       # free again: everything comes
            assert "busy" not in r and "error" not in r, r
            assert (await B._one("SELECT COUNT(*) AS n FROM media"))["n"] == 5
            assert (await N.peers(A))[0]["status"] == "online"
        finally:
            await down(A, B, sa, sb)
    asyncio.run(go())


def test_an_older_node_saying_database_is_locked_is_busy(demo, tmp_path, monkeypatch):
    """A node on an older pytts answers a busy catalogue with the bare error: still busy, not offline."""
    import sqlite3
    from pytts import nodes as N
    up, down = _two_nodes(demo, tmp_path)
    real = N.NodeService._pull

    async def go():
        A, B, sa, sb = await up()

        async def old(self, session, peer_id, notes=None):
            if self is sb:
                raise sqlite3.OperationalError("database is locked")
            return await real(self, session, peer_id, notes)
        monkeypatch.setattr(N.NodeService, "_pull", old)
        try:
            r = await sa.sync_peer((await N.peers(A))[0])
            assert "error" not in r and r["busy"].startswith("pve: its catalogue was busy"), r
            assert (await N.peers(A))[0]["status"] == "busy"
        finally:
            await down(A, B, sa, sb)
    asyncio.run(go())


def test_publishing_commits_as_it_goes(demo, monkeypatch):
    """Publishing thousands of changes was one transaction holding the write lock for minutes; it commits every
    few documents now, and a busy catalogue stops it (logged) with the rest left to publish next time."""
    import sqlite3
    from pytts import replicate as R
    from pytts.store import Store
    monkeypatch.setenv("PYTTS_BUSY_MS", "300")
    monkeypatch.setattr(R, "PUBLISH_CHUNK", 2)
    commits = []

    async def go():
        st = await Store(str(demo / "home" / "pytts.db")).open()
        try:
            await R.ensure(st)
            real = st.db.commit

            async def counted():
                commits.append(1)
                await real()
            object.__setattr__(st.db, "commit", counted)
            dirty = (await st._one("SELECT COUNT(*) AS n FROM node_dirty"))["n"]
            assert dirty >= 6
            other = sqlite3.connect(str(demo / "home" / "pytts.db"), isolation_level=None)
            other.execute("BEGIN IMMEDIATE")
            assert await R.publish(st, "me") == 0                              # busy: nothing, no error
            assert (await st._one("SELECT COUNT(*) AS n FROM node_dirty"))["n"] == dirty
            other.execute("ROLLBACK")
            other.close()
            made = await R.publish(st, "me")
            assert made >= 6 and not await st._one("SELECT 1 FROM node_dirty")
            assert len(commits) >= dirty // 2
        finally:
            await st.close()
    asyncio.run(go())


def test_a_node_that_doesnt_answer_in_time_is_busy(demo, tmp_path, monkeypatch):
    """"sync with pve: TimeoutError:" said nothing: now it says which request went unanswered, and a node that
    answered hello but not that in time is busy, not offline."""
    from pytts import nodes as N, peer as P
    up, down = _two_nodes(demo, tmp_path)
    real_request, real_handler = P.Session.request, N.NodeService._handler
    slow = []

    async def quick(self, msg, timeout=120):
        return await real_request(self, msg, 1 if msg.get("t") == "changes" else timeout)

    def handler(self, holder, peer_id):
        h = real_handler(self, holder, peer_id)

        async def handle(msg):
            if msg.get("t") == "changes" and self in slow:
                await asyncio.sleep(2)
            return await h(msg)
        return handle
    monkeypatch.setattr(P.Session, "request", quick)
    monkeypatch.setattr(N.NodeService, "_handler", handler)

    async def go():
        A, B, sa, sb = await up()
        slow.append(sb)
        try:
            r = await sa.sync_peer((await N.peers(A))[0])
            assert "error" not in r and "pve didn't answer in time (asked 'changes', waited 1 s)" in r["busy"], r
            assert (await N.peers(A))[0]["status"] == "busy"
        finally:
            await down(A, B, sa, sb)
    asyncio.run(go())
