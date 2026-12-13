"""Pausing a node's work (watched runs, sending to nodes, copies to the default store): finish what's in
progress then hold, or stop it all where it is; resume; another node pausing this one; the API."""

import asyncio
import os
import sqlite3
import sys
import time
from pathlib import Path
from types import SimpleNamespace

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_nodes import _two_nodes, free_port  # noqa: F401
from test_system import FAKE_RUN, _media
from test_web import demo, run_web, settings  # noqa: F401  (fixtures)


class Bus:
    def __init__(self):
        self.events = []

    def publish(self, ev):
        self.events.append(ev)


def _server(tmp_path, monkeypatch, dirs, script=FAKE_RUN, **kw):
    from pytts.pausing import Pausing
    from pytts.watch import Watcher
    path = tmp_path / "fake_run.py"
    path.write_text(script)
    cfg = settings(watch_settle=0, watch_interval=0.2, **kw)
    w = Watcher(cfg, dirs=[str(d) for d in dirs], log=lambda m: None, use_db=False)
    monkeypatch.setattr(w, "command", lambda list_file, known_only=False: [sys.executable, str(path), "--files-from",
                                                                           list_file, "--db", str(cfg.db)])
    s = SimpleNamespace(cfg=cfg, watcher=w, sender=None, copier=None, bus=Bus())
    s.pausing = Pausing(s)
    return s, w


async def _until(cond, seconds=20.0):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if cond():
            return True
        await asyncio.sleep(0.05)
    return False


def test_pause_to_finish_lets_the_run_end_then_holds_and_resume_goes_on(demo, tmp_path, monkeypatch):
    from pytts.pausing import Pausing, state_file
    rec = tmp_path / "rec"
    files = [_media(rec, f"{x}.wav") for x in "abcd"]
    monkeypatch.setenv("FAKE_RUN_SLEEP", "1.0")
    s, w = _server(tmp_path, monkeypatch, [rec])

    async def go():
        task = asyncio.ensure_future(w.run_forever())
        assert await _until(lambda: w.running and w.running.get("pid"))
        st = await s.pausing.pause("finish")
        assert st["paused"] and st["mode"] == "finish" and st["state"] == "pausing", st
        assert any("transcription run" in g for g in st["going"])
        assert w.draining and state_file(s.cfg).is_file()
        assert await _until(lambda: not w.run_going())
        await asyncio.sleep(0.4)
        st = s.pausing.status()
        assert w.paused and st["state"] == "paused" and not st["going"], st
        left = list(w.queue)
        assert left and set(left) <= {str(f) for f in files}               # what it didn't get to waits
        assert Pausing(s).active                                           # (kept: a restart starts paused)
        await asyncio.sleep(0.8)
        assert not w.run_going()                                           # held: nothing new starts
        st = await s.pausing.resume()
        assert not st["paused"] and not w.paused and not state_file(s.cfg).exists()
        assert await _until(lambda: not w.queue and not w.run_going(), 30)  # the rest, after Resume
        assert [e["type"] for e in s.bus.events] == ["pause", "pause"]
        await w.stop()
        await asyncio.wait_for(task, 20)
    asyncio.run(go())


def test_pause_now_stops_the_run_where_it_is_and_resume_carries_on(demo, tmp_path, monkeypatch):
    import psutil
    rec = tmp_path / "rec"
    [_media(rec, f"{x}.wav") for x in "abc"]
    monkeypatch.setenv("FAKE_RUN_SLEEP", "0.7")
    s, w = _server(tmp_path, monkeypatch, [rec])

    async def go():
        task = asyncio.ensure_future(w.run_forever())
        assert await _until(lambda: w.running and w.running.get("pid") and w.series)
        st = await s.pausing.pause("now")
        assert st["state"] == "paused" and st["going"] and st["going"][0].endswith("stopped where it is"), st
        assert w.suspended and w.paused
        assert psutil.Process(w.proc.pid).status() == psutil.STATUS_STOPPED
        done = (w.running or {}).get("progress", {}).get("files_done")
        await asyncio.sleep(1.6)
        assert (w.running or {}).get("progress", {}).get("files_done") == done   # nothing moved
        assert (await s.pausing.pause("finish"))["mode"] == "now"                # a gentler pause changes nothing
        await s.pausing.resume()
        assert not w.suspended
        assert await _until(lambda: not w.run_going() and not w.queue, 30)
        assert w.run_logs[-1]["code"] == 0                                       # it carried on, not again
        await w.stop()
        await asyncio.wait_for(task, 20)
    asyncio.run(go())


WRITER = r'''
import sqlite3, sys, time, json
db = sys.argv[sys.argv.index("--db") + 1]
files = [l.strip() for l in open(sys.argv[sys.argv.index("--files-from") + 1]) if l.strip()]
con = sqlite3.connect(db, isolation_level=None, timeout=30)
print(json.dumps({"event": "progress", "files_done": 0, "files_total": len(files)}), flush=True)
end = time.time() + 30
while time.time() < end:
    con.execute("BEGIN IMMEDIATE")   # a write that holds the catalogue a while, again and again
    time.sleep(0.25)
    con.execute("ROLLBACK")
    time.sleep(0.25)
'''


def test_pause_now_never_leaves_the_catalogue_locked(demo, tmp_path, monkeypatch):
    """A run stopped in the middle of a write would hold every other writer up ("database is locked"): it's
    let go on until it's clear of the write (or, failing that, stopped for good, its files queued)."""
    from pytts.pausing import catalogue_free
    rec = tmp_path / "rec"
    _media(rec, "a.wav")
    s, w = _server(tmp_path, monkeypatch, [rec], script=WRITER)

    async def go():
        task = asyncio.ensure_future(w.run_forever())
        assert await _until(lambda: w.running and w.running.get("pid") and w.series)
        for _ in range(3):
            await s.pausing.pause("now")
            assert await _until(lambda: w.suspended or not w.run_going(), 5)
            assert catalogue_free(s.cfg.db, wait=0.2), "a stopped run holds the catalogue"
            await s.pausing.resume()
            await asyncio.sleep(0.3)
        await s.pausing.pause("now")
        await w.kill_run()
        await w.stop()
        await asyncio.wait_for(task, 20)
    asyncio.run(go())


def test_sending_and_copying_pause(demo, tmp_path, monkeypatch):
    """Sending: to finish, the recording going is sent and the next waits; now, it stops at once (it carries on
    from what the other node has). Copying: the same, and now stops the rclone copy going."""
    from pytts import copies as C, sends as SD, storage as ST
    from pytts.store import Store
    cfg = settings()

    async def go():
        sent = []

        async def pending(st, limit=100):
            return [{"id": i, "peer": "p", "path": f"/r{i}.wav"} for i in range(1, 4) if i not in sent]

        async def peers(st):
            return [{"id": "p", "name": "pve"}]

        class Session:
            closed = asyncio.Event()

            async def close(self):
                pass

        async def session_to(p):
            return Session()

        class Nodes:
            async def ready(self):
                return SimpleNamespace(session_to=session_to)

        async def send_one(self, st, session, row, peer):
            self.current = {"path": row["path"], "peer": "pve"}
            await asyncio.sleep(0.5)
            sent.append(row["id"])
            self.current = None
        monkeypatch.setattr(SD, "pending", pending)
        monkeypatch.setattr("pytts.nodes.peers", peers)
        monkeypatch.setattr(SD.Sender, "send_one", send_one)
        snd = SD.Sender(cfg, Nodes(), log=lambda m: None)
        snd.poke()
        assert await _until(lambda: snd.current)
        snd.pause(now=False)                         # finish: this one, then nothing
        assert await _until(lambda: snd.task.done(), 5)
        assert sent == [1]
        snd.resume()
        assert await _until(lambda: snd.current and snd.current["path"] == "/r2.wav")
        snd.pause(now=True)                          # now: it stops mid-send
        assert await _until(lambda: snd.task.done(), 2)
        assert sent == [1]
        snd.poke()                                   # (poked while paused: still paused)
        await asyncio.sleep(0.3)
        assert snd.task.done() and sent == [1]
        snd.resume()
        assert await _until(lambda: sent == [1, 2, 3], 5)
        await snd.stop()

        # copying: the rclone copy going is stopped (tagged), the copier task too
        started = asyncio.Event()

        async def run(st, cfg_, log, limit=50, halted=None, doing=None):
            doing("talk.wav")
            started.set()
            try:
                await asyncio.to_thread(time.sleep, 3)
            finally:
                doing(None)
            return {"copied": 0}
        monkeypatch.setattr(C, "run", run)
        monkeypatch.setattr(C, "store_of", lambda c: "arch:")
        cp = C.Copier(cfg, log=lambda m: None)
        cp.poke()
        await asyncio.wait_for(started.wait(), 5)
        assert cp.copying == "talk.wav"
        cp.pause(now=True)
        assert await _until(lambda: cp.task.done(), 2) and cp.copying is None
        cp.poke()
        await asyncio.sleep(0.2)
        assert cp.task.done()                        # paused: poking doesn't start it
        cp.resume()
        assert not cp.task.done()
        await cp.stop()

    asyncio.run(go())

    # the rclone processes a pause stops: only the copies' (tagged)
    rc = Path(__file__).parent / "bin" / "rclone"
    rc.chmod(rc.stat().st_mode | 0o111)
    monkeypatch.setenv("PYTTS_RCLONE", str(rc))
    monkeypatch.setenv("FAKE_RCLONE_SLEEP", "10")
    src = tmp_path / "a.wav"
    src.write_bytes(b"x" * 100)
    import threading
    errors = []

    def copy():
        try:
            ST.run(cfg, "copyto", str(src), str(tmp_path / "out" / "a.wav"), timeout=60, tag="copy")
        except Exception as e:
            errors.append(e)
    t = threading.Thread(target=copy)
    began = time.monotonic()
    t.start()
    while not ST._RUNNING.get("copy") and time.monotonic() - began < 5:
        time.sleep(0.05)
    assert ST.stop_running("copy") == 1
    t.join(10)
    assert errors and time.monotonic() - began < 8 and not (tmp_path / "out" / "a.wav").exists()
    assert ST.stop_running("copy") == 0


def test_pause_api_here_and_everywhere(demo, monkeypatch):
    from pytts import nodes as N
    cfg = settings()

    async def go(c, h):
        r = await c.get("/api/pause", headers=h)
        d = await r.json()
        assert r.status == 200 and d["here"]["paused"] == {"paused": False} and d["nodes"] == []
        r = await c.post("/api/pause", json={"mode": "later"}, headers=h)
        assert r.status == 400
        r = await c.post("/api/pause", json={"mode": "now", "where": "here"}, headers=h)
        d = await r.json()
        assert r.status == 200 and d["results"][0]["node"] == "here" and d["results"][0]["paused"]["mode"] == "now"
        d = await (await c.get("/api/pause", headers=h)).json()
        assert d["here"]["paused"]["paused"] and d["here"]["paused"]["by"] == "from the app"
        ov = await (await c.get("/api/system", headers=h)).json()
        assert ov["pause"]["paused"]
        r = await c.post("/api/pause/resume", json={"where": "here"}, headers=h)
        assert (await r.json())["results"][0]["paused"] == {"paused": False}
        # everywhere, with a node that doesn't answer: this node pauses, that one says why not
        from pytts.store import Store
        st = await Store(cfg.db).open()
        try:
            await N.add_peer(st, "ab" * 32, "pve", [f"127.0.0.1:{free_port()}"], {})
        finally:
            await st.close()
        r = await c.post("/api/pause", json={"mode": "finish", "where": "everywhere"}, headers=h)
        d = await r.json()
        assert r.status == 200, d
        here, pve = d["results"]
        assert here["paused"]["paused"] and pve["name"] == "pve" and "didn't answer" in pve["error"]
        d = await (await c.get("/api/pause", headers=h)).json()
        assert d["nodes"][0]["name"] == "pve" and d["nodes"][0]["can_pause"] is False
        await c.post("/api/pause/resume", json={"where": "everywhere"}, headers=h)
        d = await (await c.get("/api/pause", headers=h)).json()
        assert not d["here"]["paused"]["paused"]
    run_web(cfg, go)


def test_another_node_pauses_and_resumes_this_one(demo, tmp_path, monkeypatch):
    """Over the node connection: pve paused from the Mac (and resumed); hello says it's paused; a node that
    can't be paused (no web app there) says so."""
    from pytts import nodes as N, peer as P
    from pytts.pausing import Pausing
    up, down = _two_nodes(demo, tmp_path)

    async def go():
        A, B, sa, sb = await up()
        try:
            cfg_b = settings(db=str(tmp_path / "b.db"))
            fake = SimpleNamespace(cfg=cfg_b, watcher=None, sender=None, copier=None, bus=Bus())
            fake.pausing = Pausing(fake)
            pB = (await N.peers(A))[0]
            with pytest.raises(P.PeerError, match="can't be paused from another node"):  # no web app there
                await sa.ask(pB["id"], {"t": "pause", "mode": "now", "by": "mac"})
            sb.control = fake.pausing
            r = await sa.ask(pB["id"], {"t": "pause", "mode": "now", "by": "mac"})
            assert r["paused"]["paused"] and r["paused"]["by"] == "from mac" and fake.pausing.active
            hello = await sa.ask(pB["id"], {"t": "hello"})
            assert hello["info"]["paused"]["mode"] == "now"
            r = await sa.ask(pB["id"], {"t": "resume", "by": "mac"})
            assert r["paused"] == {"paused": False} and not fake.pausing.active
        finally:
            await down(A, B, sa, sb)
    asyncio.run(go())
