"""A busy catalogue: while another process holds the write lock (a run, the watcher), pages still answer quickly
(collections, the search index and the activity log wait on a second connection, briefly); opening the catalogue
doesn't need the lock; a write held long is reported with where it began."""

import asyncio
import sqlite3
import threading
import time

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings  # noqa: F401  (fixtures)


def _hold_lock(db: str, seconds: float, ready: threading.Event) -> None:
    con = sqlite3.connect(db, timeout=5, isolation_level=None)
    con.execute("BEGIN IMMEDIATE")
    con.execute("UPDATE media SET title = 'held' WHERE id = 1")  # also makes the collections stale
    ready.set()
    time.sleep(seconds)
    con.execute("ROLLBACK")
    con.close()


def test_pages_answer_while_another_process_writes(demo):
    cfg = settings()

    async def go(c, H):
        await c.get("/api/collections", headers=H)  # the side connection opened, collections fresh
        con = sqlite3.connect(cfg.db, isolation_level=None)  # stale: the catalogue moved on
        con.execute("UPDATE media SET title = 'moved' WHERE id = 2")
        con.close()
        ready = threading.Event()
        t = threading.Thread(target=_hold_lock, args=(cfg.db, 8, ready), daemon=True)
        t.start()
        assert await asyncio.to_thread(ready.wait, 5)
        for path in ("/api/files/1", "/api/search?q=budget", "/api/collections", "/api/voices"):
            t0 = time.monotonic()
            r = await c.get(path, headers=H)
            took = time.monotonic() - t0
            assert r.status == 200, (path, await r.text())
            assert took < 6, (path, took)  # not the 60 s a write would wait for the lock
        await asyncio.to_thread(t.join, 15)
        r = await c.get("/api/files/2", headers=H)
        assert r.status == 200
    run_web(cfg, go)


def test_opening_needs_no_write_lock(demo):
    from pytts.store import Store
    cfg = settings()
    ready = threading.Event()
    t = threading.Thread(target=_hold_lock, args=(cfg.db, 4, ready), daemon=True)
    t.start()
    assert ready.wait(5)

    async def go():
        t0 = time.monotonic()
        st = await Store(cfg.db).open()
        took = time.monotonic() - t0
        await st.close()
        return took
    assert asyncio.run(go()) < 2
    t.join(10)


def test_a_long_write_is_reported(demo, capsys, monkeypatch):
    import pytts.store as ST
    monkeypatch.setattr(ST, "LONG_WRITE", 0.05)

    async def go():
        st = await ST.Store(settings().db).open()
        try:
            await st.db.execute("UPDATE media SET notes = 'x' WHERE id = 1")
            await asyncio.sleep(0.2)
            await st.db.commit()
        finally:
            await st.close()
    asyncio.run(go())
    err = capsys.readouterr().err
    assert "held the catalogue" in err and "test_busy.py" in err


def test_a_slow_collection_rule_doesnt_hold_the_catalogue(demo, monkeypatch):
    """A rule can take a while (a pattern over every transcript); it was worked out inside the write
    transaction, so every other writer - a run, a sync with nodes - waited ("database is locked"). It's read
    first now and written in one short transaction."""
    import pytts.rules as RU
    from pytts import collect as K
    from pytts.store import Store
    real = RU.regexp

    def slow(pattern, value, ignore_case):
        time.sleep(0.15)
        return real(pattern, value, ignore_case)
    monkeypatch.setattr(RU, "regexp", slow)
    blocked, wrote = [], []
    done = threading.Event()

    def writer(db):
        while not done.is_set():
            con = sqlite3.connect(db, timeout=0.1, isolation_level=None)
            try:
                con.execute("UPDATE meta SET value = value WHERE key = 'schema'")
                wrote.append(1)
            except sqlite3.OperationalError:
                blocked.append(1)
            finally:
                con.close()
            time.sleep(0.05)

    async def go():
        st = await Store(settings().db).open()
        try:
            t = threading.Thread(target=writer, args=(settings().db,), daemon=True)
            t.start()
            cid = await K.create(st, "Slow", rules={"field": "transcript", "op": "matches", "value": "card|budget"})
            done.set()
            t.join(5)
            assert (await K.get(st, cid))["members"] >= 1
        finally:
            await st.close()
    asyncio.run(go())
    assert wrote and not blocked, (len(wrote), len(blocked))


def test_opening_doesnt_rewrite_undated_recordings(demo):
    """A recording with no date to find (known from another node's catalogue, without its file's times) was
    set to NULL again on every open: a write each time, marking it changed for the nodes again."""
    from pytts import replicate as R
    from pytts.store import Store

    async def go():
        st = await Store(settings().db).open()
        try:
            await R.ensure(st)
            await st.db.execute("INSERT INTO media(path, name, content_key, first_seen) VALUES "
                                "('node:abc:/x.wav', 'x.wav', 'k-undated', 0)")
            await st.db.commit()
            await R.publish(st, "me")
            assert not await st._one("SELECT 1 FROM node_dirty")
        finally:
            await st.close()
        for _ in range(2):
            st = await Store(settings().db).open()
            await st.close()
        st = await Store(settings().db).open()
        try:
            assert not await st._one("SELECT 1 FROM node_dirty"), "opening marked it changed"
            assert (await st._one("SELECT dated FROM media WHERE content_key = 'k-undated'"))["dated"] is None
        finally:
            await st.close()
    asyncio.run(go())


def test_a_write_while_the_same_connection_reads_goes_through(demo, monkeypatch):
    """One connection serves many requests at once. A query still being read (a long one, or between its
    query and its rows) kept the connection reading the catalogue as it was; when another process wrote
    meanwhile, a write on the connection was refused at once - "database is locked" with nothing locked. It's
    tried again shortly now (and the store's own reads take their rows in one go)."""
    from pytts.store import Store

    async def go():
        st = await Store(settings().db).open()
        other = sqlite3.connect(settings().db, isolation_level=None, timeout=5)
        try:
            async def reader():
                async with st.db.execute("SELECT id FROM segments") as cur:  # a read left open a while
                    await cur.fetchmany(2)
                    await asyncio.sleep(0.6)
                    await cur.fetchall()

            async def writer():
                await asyncio.sleep(0.1)
                other.execute("INSERT INTO meta(key, value) VALUES ('probe', ?) ON CONFLICT(key) DO UPDATE SET "
                              "value = excluded.value", (str(time.time()),))  # another process writes
                t = time.monotonic()
                await st.db.execute("UPDATE media SET notes = 'kept' WHERE id = 1")
                await st.db.commit()
                return time.monotonic() - t
            _, took = await asyncio.gather(reader(), writer())
            assert took >= 0.3  # it waited for the read, then went through
            assert (await st._one("SELECT notes FROM media WHERE id = 1"))["notes"] == "kept"
        finally:
            other.close()
            await st.close()
    asyncio.run(go())


def test_a_refused_write_leaves_the_connection_clean(demo, monkeypatch):
    from pytts.store import Store
    monkeypatch.setenv("PYTTS_BUSY_MS", "200")

    async def go():
        st = await Store(settings().db).open()
        other = sqlite3.connect(settings().db, isolation_level=None, timeout=5)
        try:
            other.execute("BEGIN IMMEDIATE")  # another process holding the catalogue past pytts's wait
            with pytest.raises(sqlite3.OperationalError, match="locked"):
                await st.db.execute("UPDATE media SET notes = 'x' WHERE id = 1")
            assert not st.db._c._connection.in_transaction  # let go of at once
            other.execute("COMMIT")
            await st.db.execute("UPDATE media SET notes = 'y' WHERE id = 1")
            await st.db.commit()
            assert (await st._one("SELECT notes FROM media WHERE id = 1"))["notes"] == "y"
        finally:
            other.close()
            await st.close()
    asyncio.run(go())


def test_a_busy_catalogue_is_a_503_that_says_so(demo, monkeypatch):
    from test_web import run_web
    import pytts.lines as LN

    async def locked(store, media_id):
        raise sqlite3.OperationalError("database is locked")
    monkeypatch.setattr(LN, "analyse", locked)

    async def go(c, h):
        r = await c.get("/api/files/1/lines", headers=h)
        body = await r.json()
        assert r.status == 503 and body["error"].startswith("The catalogue is busy:"), body
    run_web(settings(), go)
