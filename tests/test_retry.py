"""Failed actions tried again by themselves: background jobs after 1, 5 and 30 minutes when the reason can pass (not
a question, a transcription or a setting to fix), and a recording whose graph read failed after 10 minutes, an hour
and 6 hours."""

import asyncio
import time

import pytest

from test_web import demo, settings, with_store  # noqa: F401  (fixtures)

pytest.importorskip("aiohttp")


def test_background_jobs_are_tried_again(demo, monkeypatch):
    from aiohttp.test_utils import TestClient, TestServer
    import pytts.web.server as SV
    monkeypatch.setattr(SV, "RETRY_WAITS", (0.05, 0.05, 0.05))

    async def go():
        srv = SV.Server(settings(), access_token="tok")
        c = TestClient(TestServer(srv.app, host="127.0.0.1"))
        await c.start_server()
        try:
            calls = {"n": 0}

            async def flaky(job):
                calls["n"] += 1
                if calls["n"] < 3:
                    raise ConnectionError("the AI server went away")
                return {"ok": True}
            job = srv.new_job("graph", "Reading", flaky)
            await asyncio.wait_for(job.task, 5)
            assert job.status == "done" and calls["n"] == 3 and job.retry is None
            kinds = [e["type"] for e in job.events]
            assert kinds.count("retry") == 2 and kinds.count("retrying") == 2

            async def broken(job):
                raise ConnectionError("down for good")
            job = srv.new_job("index", "Indexing", broken)
            await asyncio.wait_for(job.task, 5)
            assert job.status == "failed" and "tried 4 times" in job.error

            async def bad_setting(job):
                raise ValueError("ai_model isn't set")
            for kind, fn in (("graph", bad_setting), ("ask", broken), ("transcribe", broken)):
                job = srv.new_job(kind, "x", fn)
                await asyncio.wait_for(job.task, 5)
                assert job.status == "failed" and not any(e["type"] == "retry" for e in job.events), kind

            monkeypatch.setattr(SV, "RETRY_WAITS", (30, 30, 30))
            job = srv.new_job("graph", "Reading", broken)
            for _ in range(50):
                if job.retry:
                    break
                await asyncio.sleep(0.02)
            assert job.status == "running" and job.retry["attempt"] == 1 and job.view()["retry"]["of"] == 3
            H = {"Authorization": "Bearer tok", "X-Pytts": "1"}
            listed = await (await c.get("/api/jobs", headers=H)).json()
            assert any(x["id"] == job.id and x["retry"] and x["can_retry"] for x in listed)
            assert (await c.post(f"/api/jobs/{job.id}/retry", headers=H)).status == 200  # Try now: the wait ends
            for _ in range(50):
                if job.retry and job.retry["attempt"] == 2:
                    break
                await asyncio.sleep(0.02)
            assert job.retry["attempt"] == 2
            job.task.cancel()  # cancelling it while it waits: stopped, not tried again
            await asyncio.gather(job.task, return_exceptions=True)
            assert job.status == "cancelled" and job.retry is None

            srv.cfg.retry_failed = False  # Settings: off
            calls["n"] = 0
            job = srv.new_job("graph", "Reading", flaky)
            await asyncio.wait_for(job.task, 5)
            assert job.status == "failed" and calls["n"] == 1
            r = await (await c.post(f"/api/jobs/{job.id}/retry", headers=H)).json()  # Try again, by hand
            again = srv.jobs[r["id"]]
            await asyncio.wait_for(again.task, 5)
            assert again.id != job.id and calls["n"] == 2
            job = srv.new_job("ask", "x", broken)
            await asyncio.wait_for(job.task, 5)
            assert (await c.post(f"/api/jobs/{job.id}/retry", headers=H)).status == 400
        finally:
            await c.close()
    asyncio.run(go())


def test_failed_graph_reads_are_tried_again(demo):
    from pytts import graph as G

    async def go(store):
        await G.ensure(store)
        ids = await G.stale(store, 100)
        assert ids
        mid = ids[0]
        old = time.time() - 7 * 3600
        await store.db.execute("INSERT INTO kg_files(media_id, error, dirty, tries, error_at) VALUES (?, 'boom', 0, 1, ?) "
                               "ON CONFLICT(media_id) DO UPDATE SET error = 'boom', dirty = 0, tries = 1, error_at = ?",
                               (mid, time.time(), time.time()))
        await store.db.commit()
        assert mid not in await G.stale(store, 100)          # just failed: it waits
        await store.db.execute("UPDATE kg_files SET error_at = ? WHERE media_id = ?", (time.time() - 601, mid))
        await store.db.commit()
        assert mid in await G.stale(store, 100)              # 10 minutes on: tried again
        await store.db.execute("UPDATE kg_files SET tries = 2, error_at = ? WHERE media_id = ?", (time.time() - 601, mid))
        await store.db.commit()
        assert mid not in await G.stale(store, 100)          # the second wait is an hour
        await store.db.execute("UPDATE kg_files SET tries = 3, error_at = ? WHERE media_id = ?", (old, mid))
        await store.db.commit()
        assert mid in await G.stale(store, 100)              # the last, 6 hours on
        await store.db.execute("UPDATE kg_files SET tries = 4 WHERE media_id = ?", (mid,))
        await store.db.commit()
        assert mid not in await G.stale(store, 100)          # given up: until it changes
        await store.db.execute("UPDATE kg_files SET dirty = 1 WHERE media_id = ?", (mid,))
        await store.db.commit()
        assert mid in await G.stale(store, 100)
        r = await G.catch_up(store, settings(), None, ids=[mid])  # read again, it works: the failure is forgotten
        row = await store._one("SELECT error, tries, error_at FROM kg_files WHERE media_id = ?", (mid,))
        assert r["failed"] == 0 and row["error"] is None and row["tries"] is None
    asyncio.run(with_store(go))
