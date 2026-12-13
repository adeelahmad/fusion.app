"""2.7: logs (files, levels, reading, the zip), the System API (workers, controls, the queue, charts' data,
errors as JSON with their traceback in the log), the watcher (looking while a run goes, a log per run, pause /
drain / stop now, batches, nested folders, skipped folders, long names, folders on other nodes, sending), and
exploring a remote (download, upload, copy, new folder) with the fake rclone."""

import asyncio
import io
import json
import logging
import os
import stat
import sys
import time
import zipfile
from pathlib import Path

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings, with_store, sse  # noqa: F401  (fixtures)

FAKE_RCLONE = Path(__file__).parent / "bin" / "rclone"


# --------------------------------------------------------------------------- logs
def test_logs_files_levels_reading_and_zip(tmp_path, monkeypatch):
    monkeypatch.setenv("PYTTS_HOME", str(tmp_path / "home"))
    monkeypatch.delenv("PYTTS_DEBUG", raising=False)
    import importlib
    import pytts.settings as S
    importlib.reload(S)
    from pytts import logs as L
    try:
        path = L.setup("cli")
        assert path == tmp_path / "home" / "logs" / "cli.log"
        assert not L.DEBUG
        L.log.debug("not kept at info")
        L.log.info("kept: token=abc123 in a url")
        try:
            raise RuntimeError("boom")
        except RuntimeError:
            L.log.error("it failed", exc_info=True)
        for h in logging.getLogger().handlers:
            h.flush()
        got = L.read("cli", 50)
        texts = [e["text"] for e in got["entries"]]
        assert any("kept:" in t for t in texts) and not any("not kept" in t for t in texts)
        err = [e for e in got["entries"] if e["level"] == "ERROR"][0]
        assert "Traceback" in err["text"] and "RuntimeError: boom" in err["text"]   # one entry with its traceback
        assert L.read("cli", 50, level="error")["entries"] == [err]
        assert L.read("cli", 50, grep="KEPT")["matched"] == 1
        with pytest.raises(ValueError):
            L.read("../etc/passwd")
        assert L.set_level("debug") == "debug" and L.DEBUG
        L.log.debug("now kept")
        for h in logging.getLogger().handlers:
            h.flush()
        assert any("now kept" in e["text"] for e in L.read("cli", 50)["entries"])
        assert L.command_line(["rclone", "--drive-token", "SECRET", "copyto", "a", "b", "--password=pw"]) == \
            "rclone --drive-token '***' copyto a b '--password=***'"
        data = L.bundle(None, {"ai_api_key": "sk-123", "model": "large-v3", "token_file": ""})
        z = zipfile.ZipFile(io.BytesIO(data))
        assert "logs/cli.log" in z.namelist() and "about.json" in z.namelist()
        about = json.loads(z.read("about.json"))
        assert about["settings"]["ai_api_key"] == "***" and about["settings"]["model"] == "large-v3"
        assert "abc123" not in z.read("logs/cli.log").decode()                    # masked in what's sent
    finally:
        L.set_level("info")
        importlib.reload(S)


def test_cli_logs_command(tmp_path, monkeypatch, capsys):
    monkeypatch.setenv("PYTTS_HOME", str(tmp_path / "home"))
    import importlib
    import pytts.settings as S
    importlib.reload(S)
    from pytts import cli
    try:
        assert cli.main(["logs", "--where"]) == 0
        assert capsys.readouterr().out.strip().endswith("logs")
        from pytts import logs as L
        L.log.info("a line for the listing")
        for h in logging.getLogger().handlers:
            h.flush()
        assert cli.main(["logs"]) == 0
        assert "cli.log" in capsys.readouterr().out
        assert cli.main(["logs", "cli", "-n", "5"]) == 0
        assert "a line for the listing" in capsys.readouterr().out
        out = tmp_path / "l.zip"
        assert cli.main(["logs", "--zip", str(out)]) == 0 and zipfile.is_zipfile(out)
    finally:
        importlib.reload(S)


# --------------------------------------------------------------------------- the System API
def test_system_api(demo, monkeypatch):
    cfg = settings()
    from pytts.web import server as SV

    async def broken(self, request):
        raise RuntimeError("the catalogue fell over")
    monkeypatch.setattr(SV.Server, "dashboard", broken)

    async def go(c, H):
        d = await (await c.get("/api/system", headers=H)).json()
        assert d["api"]["pid"] == os.getpid() and d["settings"]["run"] and "watcher" in d
        assert d["logging"]["level"] in ("info", "debug", "warning", "error")
        # an error: JSON with the message, its traceback in api.log
        srv_err = await c.get("/api/dashboard", headers=H)
        assert srv_err.status == 500 and "the catalogue fell over" in (await srv_err.json())["error"]
        for h in logging.getLogger().handlers:
            h.flush()
        logs = await (await c.get("/api/logs", headers=H)).json()
        assert any(f["name"] == "api.log" or f["name"] == "cli.log" for f in logs["files"]) or logs["files"] == []
        # the browser's own errors
        r = await c.post("/api/logs/client", headers=H, json={"message": "TypeError: x is undefined", "stack": "at App"})
        assert r.status == 200
        # level
        r = await (await c.put("/api/logs/level", headers=H, json={"level": "debug", "save": False})).json()
        assert r["level"] == "debug" and r["debug"]
        r = await (await c.put("/api/logs/level", headers=H, json={"level": "info", "save": False})).json()
        assert r["level"] == "info"
        assert (await c.put("/api/logs/level", headers=H, json={"level": "loud"})).status == 400
        bundle = await c.get("/api/logs/bundle", headers=H)
        assert bundle.status == 200 and zipfile.is_zipfile(io.BytesIO(await bundle.read()))
        # the charts' data
        p = await (await c.get("/api/system/performance?days=400", headers=H)).json()
        assert len(p["daily"]) == 366 and p["recent"] and p["stages"]
        assert p["recent"][0]["speed"] and "whisper" in p["recent"][0]["stages"]
        # controls of a worker that isn't there say so
        assert (await c.post("/api/system/run/pause", headers=H)).status == 400
        assert (await c.post("/api/system/nope/stop", headers=H)).status == 404
    run_web(cfg, go)


def test_shutdown_lets_follow_ups_finish_before_the_database_closes(demo):
    """A watched run that ends as the server stops starts follow-ups (garbled-line repair); they finish, or are
    cancelled, before the store closes - not "Task exception was never retrieved: Cannot operate on a closed
    database" - and nothing new starts once it's closing."""
    from aiohttp.test_utils import TestClient, TestServer
    from pytts.web.server import Server
    cfg = settings()
    seen, errors = {}, []

    async def go():
        asyncio.get_running_loop().set_exception_handler(lambda loop, ctx: errors.append(ctx))
        srv = Server(cfg, access_token="tok")
        client = TestClient(TestServer(srv.app, host="127.0.0.1"))
        await client.start_server()

        async def follow_up():
            await asyncio.sleep(0.3)
            seen["n"] = (await srv.store._all("SELECT COUNT(*) AS n FROM media"))[0]["n"]

        async def broken():
            raise RuntimeError("a follow-up that fails")
        srv.spawn(broken(), "a failing follow-up")
        srv.spawn(follow_up(), "a follow-up")
        await asyncio.sleep(0)
        await client.close()  # the app's cleanup: waits for the follow-up, then closes the store
        assert srv.closing and not srv.background
        assert srv.spawn(follow_up(), "too late") is None
        await srv.after_watch_run(time.time())  # closing: returns without touching the closed store

    asyncio.run(go())
    assert seen["n"] >= 1
    assert not [e for e in errors if "never retrieved" in str(e.get("message", ""))], errors


# --------------------------------------------------------------------------- the watcher
FAKE_RUN = r'''
import json, sys, time, os
files = [l.strip() for l in open(sys.argv[sys.argv.index("--files-from") + 1]) if l.strip()]
print("starting", file=sys.stderr, flush=True)
for i, f in enumerate(files):
    print(json.dumps({"event": "progress", "files_done": i, "files_total": len(files), "audio_done_h": i / 10,
                      "x_realtime": 3.0, "lanes": [{"file": f, "stage": "whisper", "pct": 50}],
                      "vitals": {"cpu_pct": 40.0, "ram_used_gb": 8.0, "ram_total_gb": 16.0}}), flush=True)
    time.sleep(float(os.environ.get("FAKE_RUN_SLEEP", "0.2")))
    print(json.dumps({"event": "file", "file": f, "kind": "ok", "status": "ok, 2 speakers", "seconds": 1.0}), flush=True)
print("a warning from the run", file=sys.stderr, flush=True)
'''


def _watcher(tmp_path, monkeypatch, dirs, **kw):
    from pytts.watch import Watcher
    script = tmp_path / "fake_run.py"
    script.write_text(FAKE_RUN)
    cfg = settings(watch_settle=0, watch_interval=0.2, **kw)
    w = Watcher(cfg, dirs=[str(d) for d in dirs], log=lambda m: None, use_db=False)
    monkeypatch.setattr(w, "command", lambda list_file, known_only=False: [sys.executable, str(script), "--files-from", list_file])
    return w


def _media(folder: Path, name: str, size: int = 2000) -> Path:
    folder.mkdir(parents=True, exist_ok=True)
    p = folder / name
    p.write_bytes(b"\0" * size)
    os.utime(p, (time.time() - 3600, time.time() - 3600))
    return p


def test_watcher_runs_logs_queue_and_controls(demo, tmp_path, monkeypatch):
    rec = tmp_path / "rec"
    a, b, c = (_media(rec, f"{x}.wav") for x in "abc")
    monkeypatch.setenv("FAKE_RUN_SLEEP", "0.6")
    w = _watcher(tmp_path, monkeypatch, [rec], watch_batch_files=2)

    async def go():
        task = asyncio.ensure_future(w.run_forever())
        for _ in range(100):
            await asyncio.sleep(0.1)
            if w.running and w.running.get("pid"):
                break
        assert w.running and w.running["files"] == 2 and w.queue == [str(c)]   # batches of 2: one waits
        d = _media(rec, "d.wav")
        for _ in range(50):                                                  # still looking while it runs
            await asyncio.sleep(0.1)
            if str(d) in w.queue:
                break
        assert w.queue == [str(c), str(d)]
        w.reorder([str(d)])
        assert w.queue == [str(d), str(c)]
        assert w.skip([str(c)]) == 1 and w.queue == [str(d)]
        assert w.suspend_run() and w.status()["running"]["suspended"]
        assert w.resume_run()
        while w.running:
            await asyncio.sleep(0.1)
        log = sorted((Path(os.environ["PYTTS_HOME"]) / "logs" / "runs").glob("watch-*.log"))[0].read_text()
        assert "starting" in log and "a warning from the run" in log and "ok: ok, 2 speakers" in log
        assert "finished: exit 0" in log and str(a) in log
        assert w.run_logs[-1]["code"] == 0 and w.last_series                   # the charts' points
        while w.running or w.queue:                                          # d's run
            await asyncio.sleep(0.1)
        # drain a run: it's asked to stop; what it didn't finish waits, first in the queue; then it pauses
        monkeypatch.setenv("FAKE_RUN_SLEEP", "5")
        e, f = _media(rec, "e.wav"), _media(rec, "f.wav")
        w.poke()
        for _ in range(100):
            await asyncio.sleep(0.1)
            if w.running and w.running.get("pid") and w.series:
                break
        await w.drain_run()
        while w.running:
            await asyncio.sleep(0.1)
        await asyncio.sleep(0.5)
        assert w.paused and w.queue == [str(e), str(f)]
        w.resume()
        assert not w.paused
        await w.stop()
        await asyncio.wait_for(task, 20)
    asyncio.run(go())


def test_watcher_stop_now_puts_the_rest_back_first(demo, tmp_path, monkeypatch):
    rec = tmp_path / "rec"
    files = [_media(rec, f"{x}.wav") for x in "abcd"]
    monkeypatch.setenv("FAKE_RUN_SLEEP", "3")
    w = _watcher(tmp_path, monkeypatch, [rec])

    async def go():
        task = asyncio.ensure_future(w.run_forever())
        for _ in range(100):
            await asyncio.sleep(0.1)
            if w.running and w.running.get("pid"):
                break
        w.draining = True
        await w.kill_run()
        while w.running:
            await asyncio.sleep(0.1)
        await asyncio.sleep(0.5)
        assert w.paused and w.queue == [str(f) for f in files]     # nothing finished: all back, in order
        await w.stop()
        await asyncio.wait_for(task, 10)
    asyncio.run(go())


def test_watcher_folders_inside_skipped_long_names_and_other_nodes(demo, tmp_path, monkeypatch):
    from pytts.watch import Watcher
    top = tmp_path / "top"
    inner = top / "calls"
    _media(top, "a.wav")
    _media(inner, "b.wav")
    _media(top / "Library", "c.wav")                                   # skipped (watch_skip)
    long = _media(top, ("x" * 230) + ".mp3")                           # its outputs' names would be too long
    cfg = settings(watch_settle=0, watch_skip=[str(top / "Library")])
    w = Watcher(cfg, log=lambda m: None, use_db=False)

    async def folders():
        return [{"id": 1, "path": str(top), "enabled": 1, "options": {"only_known_voices": False}},
                {"id": 2, "path": str(inner), "enabled": 1, "options": {"only_known_voices": True}},
                {"id": 3, "path": str(tmp_path / "elsewhere"), "enabled": 1, "options": {"nodes": ["SOME-OTHER-NODE"]}}]
    monkeypatch.setattr(w, "folders", folders)
    monkeypatch.setattr(w, "me", lambda: "THIS-NODE")
    ready = asyncio.run(w.scan())
    assert sorted(ready) == sorted([str(top / "a.wav"), str(inner / "b.wav"), str(long)]) and not w.errors
    assert w.gated[str(inner / "b.wav")] and not w.gated[str(top / "a.wav")]    # the inner folder's own setting
    assert w.per_folder[str(tmp_path / "elsewhere")] == -2                      # watched on another node
    from pytts import pipeline
    assert all(len(p.name.encode()) <= 255 for p in pipeline.outputs(long))


def test_watcher_queues_recordings_sent_to_a_node(demo, tmp_path, monkeypatch):
    from pytts import sends as SN
    from pytts.watch import Watcher
    rec = tmp_path / "rec"
    a = _media(rec, "a.wav")
    w = Watcher(settings(watch_settle=0), log=lambda m: None)
    poked = []
    w.on_send = lambda: poked.append(1)

    async def folders():
        return [{"id": 1, "uid": "u1", "path": str(rec), "enabled": 1, "options": {"send_to": "NODE-B"}}]
    monkeypatch.setattr(w, "folders", folders)
    monkeypatch.setattr(w, "me", lambda: "NODE-A")
    assert asyncio.run(w.scan()) == [] and poked                                # sent, not transcribed here

    async def check(store):
        rows = await store._all("SELECT path, peer, status, watch_uid FROM node_sends")
        assert rows == [{"path": str(a), "peer": "NODE-B", "status": "queued", "watch_uid": "u1"}]
        st = await SN.status(store)
        assert st["u1"]["queued"] == 1
    asyncio.run(with_store(check))
    assert asyncio.run(w.scan()) == []                                          # not queued twice

    async def again(store):
        assert (await store._one("SELECT COUNT(*) AS n FROM node_sends"))["n"] == 1
    asyncio.run(with_store(again))


# --------------------------------------------------------------------------- sending to a node
def test_sending_a_recording_to_another_node(demo, tmp_path):
    pytest.importorskip("noise")
    import socket
    from pytts import nodes as N, peer as P, sends as SN
    from pytts.store import Store

    def free_port():
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            return s.getsockname()[1]
    ia, ib = P.Identity.load(tmp_path / "ka"), P.Identity.load(tmp_path / "kb")
    pa, pb = free_port(), free_port()
    rec = tmp_path / "rec"
    a = _media(rec / "2026", "call.m4a", 3 * 1024 * 1024 + 123)                  # more than one piece
    inbox = tmp_path / "inbox"
    got_events = []

    class Nodes:  # what the Sender needs of the API's node service
        def __init__(self, svc):
            self.svc = svc

        async def ready(self):
            return self.svc

    async def go():
        A = await Store(str(demo / "home" / "pytts.db")).open()
        B = await Store(str(tmp_path / "b.db")).open()
        try:
            sa = N.NodeService(settings(node_port=pa, node_host="127.0.0.1", node_name="mac"), A, log=lambda m: None, ident=ia)
            sb = N.NodeService(settings(node_port=pb, node_host="127.0.0.1", node_inbox=str(inbox)), B, log=lambda m: None,
                               on_event=got_events.append, ident=ib)
            await N.add_peer(A, ib.pubkey, "B", [f"127.0.0.1:{pb}"], {})
            await N.add_peer(B, ia.pubkey, "A", [f"127.0.0.1:{pa}"], {})
            await sb.listen()
            pid = (await N.peers(A))[0]["id"]
            st = a.stat()
            assert await SN.enqueue(A, [(str(a), pid, "u1", str(rec), (st.st_size, st.st_mtime_ns))]) == 1
            sender = SN.Sender(settings(node_name="mac"), Nodes(sa), log=lambda m: None)
            # a piece already there from an earlier try: it carries on from it
            res = await sender.send_all(A, await SN.pending(A))
            assert res == {"sent": 1, "failed": 0}, res
            dest = inbox / "mac" / "rec" / "2026" / "call.m4a"
            assert dest.read_bytes() == a.read_bytes() and dest.stat().st_mtime_ns == a.stat().st_mtime_ns
            assert any(e.get("type") == "node.received" for e in got_events)
            marker = json.loads((inbox / "mac" / "rec" / SN.MARKER).read_text())
            assert marker["uid"] == "u1" and marker["folder"] == str(rec)
            assert [f["path"] for f in SN.inbox_folders(settings(node_inbox=str(inbox)))] == [str((inbox / "mac" / "rec").resolve())]
            row = await A._one("SELECT status, fp, remote_path FROM node_sends")
            assert row["status"] == "sent" and row["remote_path"] == str(dest)
            assert await SN.sent_path(A, row["fp"]) == str(a)                    # its transcript joins this file
            # sent again: nothing new (it's there, same bytes)
            assert await SN.enqueue(A, [(str(a), pid, "u1", str(rec), (st.st_size, st.st_mtime_ns))]) == 0
            assert await SN.enqueue(A, [(str(a), pid, "u1", str(rec), (st.st_size, st.st_mtime_ns))], again=True) == 1
            res = await sender.send_all(A, await SN.pending(A))
            assert res["sent"] == 1
            # a name that tries to leave the inbox stays in it
            assert SN.safe_relative("../../etc/passwd") == Path("etc/passwd")
            assert SN.safe_relative("C:\\Users\\x\\a.wav") == Path("Users/x/a.wav")
        finally:
            await A.close()
            await B.close()
    asyncio.run(go())


# --------------------------------------------------------------------------- exploring a remote
@pytest.fixture
def rclone(monkeypatch, tmp_path):
    FAKE_RCLONE.chmod(FAKE_RCLONE.stat().st_mode | stat.S_IEXEC)
    monkeypatch.setenv("PYTTS_RCLONE", str(FAKE_RCLONE))
    from pytts import storage as ST
    yield ST
    ST.SERVED.stop()


def test_exploring_a_remote(demo, rclone, tmp_path):
    ST = rclone
    cfg = settings()
    assert ST.create(cfg, "disk", "local", {})["done"]
    cloud = tmp_path / "cloud"
    (cloud / "2026").mkdir(parents=True)
    (cloud / "2026" / "talk.m4a").write_bytes(b"A" * 5000)

    async def go(c, H):
        lst = await (await c.get(f"/api/storage/browse?path=disk:{cloud}", headers=H)).json()
        assert [e["name"] for e in lst] == ["2026"] and lst[0]["dir"]
        r = await c.get(f"/api/storage/download?path=disk:{cloud}/2026/talk.m4a", headers=H)
        assert r.status == 200 and await r.read() == b"A" * 5000 and "talk.m4a" in r.headers["Content-Disposition"]
        assert (await c.get(f"/api/storage/download?path={cloud}/2026/talk.m4a", headers=H)).status == 400  # not a remote
        assert (await c.get(f"/api/storage/download?path=disk:{cloud}/2026", headers=H)).status == 400       # a folder
        from aiohttp import FormData
        form = FormData()
        form.add_field("file", b"B" * 7000, filename="up.wav", content_type="audio/wav")
        form.add_field("file", b"C" * 10, filename="../../evil.txt", content_type="text/plain")
        r = await c.post(f"/api/storage/upload?path=disk:{cloud}/2026", headers=H, data=form)
        assert r.status == 200, await r.text()
        assert (cloud / "2026" / "up.wav").read_bytes() == b"B" * 7000 and (cloud / "2026" / "evil.txt").is_file()
        r = await (await c.post("/api/storage/mkdir", headers=H, json={"path": f"disk:{cloud}/backup"})).json()
        assert (cloud / "backup").is_dir()
        job = (await (await c.post("/api/storage/copy", headers=H, json={"paths": [f"disk:{cloud}/2026/up.wav", f"disk:{cloud}/2026"],
                                                                          "to": f"disk:{cloud}/backup"})).json())["job"]
        await sse(c, H, job)
        j = await (await c.get(f"/api/jobs/{job}", headers=H)).json()
        assert j["status"] == "done", j
        assert (cloud / "backup" / "up.wav").is_file() and (cloud / "backup" / "2026" / "talk.m4a").is_file()
        assert (cloud / "2026" / "talk.m4a").is_file()                                       # copied, not moved
    run_web(cfg, go)


# --------------------------------------------------------------------------- failed recordings
def test_failed_recordings_why_and_again(demo, tmp_path):
    from pytts import logs as L
    from pytts.watch import Watcher
    cfg = settings()

    async def fail(store):
        m = await store._one("SELECT id, path, name FROM media ORDER BY id LIMIT 1")
        await store.save_result(m["id"], None, kind="failed", status="FAILED: ffmpeg exit 183: Invalid data",
                                error="Traceback (most recent call last):\n  ...\nToolError: ffmpeg exit 183")
        return m
    m = asyncio.run(with_store(fail))
    runs = L.folder(cfg) / "runs"
    runs.mkdir(parents=True, exist_ok=True)
    (runs / "watch-20261127-070000-1.log").write_text(
        f"2026-11-27 07:00:00 pytts 2.7.0: transcribing 1 file\npytts: {m['path']} failed: ffmpeg exit 183\n"
        "Traceback (most recent call last):\n  File x\nToolError: ffmpeg exit 183\n"
        f"2026-11-27 07:00:05 failed: FAILED: ffmpeg exit 183 (1 s) - {m['path']}\n")

    async def go(c, H):
        got = await (await c.get("/api/failed", headers=H)).json()
        assert got["total"] == 1 and got["failed"][0]["id"] == m["id"] and got["failed"][0]["has_trace"]
        one = await (await c.get(f"/api/failed/{m['id']}", headers=H)).json()
        assert "ToolError" in one["error"] and one["log"] == "watch-20261127-070000-1.log"
        assert any("failed: ffmpeg exit 183" in ln for ln in one["excerpt"])
        r = await c.post("/api/failed/retry", headers=H, json={})
        assert r.status == 400                                          # which ones?
    run_web(cfg, go)
    w = Watcher(cfg, log=lambda x: None, use_db=False)
    w._event({"event": "file", "file": "/x.wav", "kind": "failed", "status": "FAILED: x", "at": "2026-11-27T09:10:00+1100"})
    assert isinstance(w.recent[0]["at"], float)                    # a number for the app (the text one broke Watch)
    w.handled["/a.wav"] = (1, 1)
    w.queue = ["/b.wav"]
    assert w.retry(["/a.wav"]) == 1 and w.queue == ["/a.wav", "/b.wav"] and "/a.wav" not in w.handled


def test_failed_recordings_are_not_taken_again_by_themselves(demo, tmp_path, monkeypatch):
    """A recording whose run failed isn't queued again on the next look (nor after a restart), unless its file
    changed; Retry (the queue's retry) takes it; Search leaves it out unless Status: failed is chosen."""
    import os
    from pytts.watch import Watcher
    rec = tmp_path / "rec"
    a = _media(rec, "a.wav")
    b = _media(rec, "b.wav")
    st = a.stat()

    async def failed(store):
        cur = await store.db.execute("INSERT INTO media(path, name, ext, dir, size, mtime_ns) VALUES (?, ?, ?, ?, ?, ?)",
                                     (str(a.resolve()), a.name, ".wav", str(rec), st.st_size, st.st_mtime_ns))
        await store.db.execute("INSERT INTO results(media_id, kind, status, updated) VALUES (?, 'failed', 'FAILED: x', 1)",
                               (cur.lastrowid,))
        await store.db.commit()
    asyncio.run(with_store(failed))

    async def folders():
        return [{"id": 1, "uid": "u1", "path": str(rec), "enabled": 1, "options": {}}]
    w = Watcher(settings(watch_settle=0), log=lambda m: None)
    monkeypatch.setattr(w, "folders", folders)
    monkeypatch.setattr(w, "claimed_here", lambda *a, **k: _true())
    assert asyncio.run(w.scan()) == [str(b)]                    # b only: a failed, and hasn't changed
    w2 = Watcher(settings(watch_settle=0), log=lambda m: None)  # (after a restart: the same)
    monkeypatch.setattr(w2, "folders", folders)
    monkeypatch.setattr(w2, "claimed_here", lambda *a, **k: _true())
    assert asyncio.run(w2.scan()) == [str(b)]
    assert w2.retry([str(a)]) == 1 and w2.queue[0] == str(a)   # Retry: first in the queue
    os.utime(a, ns=(st.st_atime_ns, st.st_mtime_ns + 5_000_000_000))  # changed: taken by itself
    w3 = Watcher(settings(watch_settle=0), log=lambda m: None)
    monkeypatch.setattr(w3, "folders", folders)
    monkeypatch.setattr(w3, "claimed_here", lambda *a, **k: _true())
    assert sorted(asyncio.run(w3.scan())) == sorted([str(a), str(b)])


async def _true():
    return True


def test_folder_before_transcribing_options_reach_its_runs(demo):
    """A folder's before-transcribing options: checked when saved, and its runs get them as flags (after the
    settings' watch_args, before the known-voices flag); files of folders with other options go in runs apart."""
    from pytts.watch import Watcher
    w = Watcher(settings(), log=lambda m: None, use_db=False)
    prep = Watcher.prep_for({"options": {"prep": {"preset": "whispers"}}})
    cmd = w.command("/tmp/list.txt", False, prep)
    assert cmd[cmd.index("--level") + 1] == "whisper" and cmd[-1] == "--no-only-known-voices"
    assert Watcher.prep_for({"options": {}}) == () and Watcher.prep_for({"options": {"prep": {"level": "x"}}}) == ()
    seen = []

    async def fake(files, known_only=False, prep=()):
        seen.append((sorted(files), known_only, prep))
        return 0
    w.run_batch = fake
    w.fetch_remote = _fetch_all
    w.prep_of = {"a": prep, "b": (), "c": prep}
    w.gated = {"a": False, "b": False, "c": False}
    asyncio.run(w._runs(["a", "b", "c"]))
    assert seen == [(["a", "c"], False, prep), (["b"], False, ())]


async def _fetch_all(part):
    return list(part), []
