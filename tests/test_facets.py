"""Facets for how often a recording was looked at (views), and its status: completed, in progress (queued or
being transcribed now), failed - in search, and as collection rules."""

import asyncio
import time

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, settings  # noqa: F401  (fixtures)


def values(d, name):
    return {v["value"]: v["count"] for v in d["facets"][name]["values"]}


def test_views_and_status_facets(demo):
    from aiohttp.test_utils import TestClient, TestServer
    from pytts import rules as R
    from pytts.web.server import Server
    cfg = settings()
    H = {"Authorization": "Bearer tok", "X-Pytts": "1"}

    async def go():
        srv = Server(cfg, access_token="tok")
        c = TestClient(TestServer(srv.app, host="127.0.0.1"))
        await c.start_server()
        try:
            d = await (await c.get("/api/search", headers=H)).json()
            assert values(d, "views") == {"not viewed yet": d["total"]}
            assert values(d, "kind")["ok"] >= 1 and "in progress" not in values(d, "kind")
            await c.post("/api/activity", headers=H, json={"action": "view", "media_id": 2})  # as the page logs it
            await srv.store.db.executemany("INSERT INTO activity(at, action, media_id) VALUES (?, 'view', 1)",
                                           [(time.time() - 3600 * k,) for k in range(3)])  # three, hours apart
            await srv.store.db.commit()
            end = time.monotonic() + 5
            while time.monotonic() < end and not await srv.store._one("SELECT 1 FROM activity WHERE media_id = 2"):
                await asyncio.sleep(0.1)  # (written on the side)
            d = await (await c.get("/api/search", headers=H)).json()
            v = values(d, "views")
            assert v["2-5 views"] == 1 and v["viewed once"] == 1 and v["not viewed yet"] == d["total"] - 2
            assert [f["value"] for f in d["facets"]["views"]["values"]][:2] == ["not viewed yet", "viewed once"]
            d = await (await c.get("/api/search?f.views=2-5 views", headers=H)).json()
            assert [r["id"] for r in d["results"]] == [1]

            # in progress: queued or being transcribed now
            path = (await srv.store._one("SELECT path FROM media WHERE id = 3"))["path"]
            srv.transcribing[path] = "running"
            end = time.monotonic() + 6
            while time.monotonic() < end:
                d = await (await c.get("/api/search", headers=H)).json()
                if values(d, "kind").get("in progress"):
                    break
                await asyncio.sleep(0.3)
            assert values(d, "kind")["in progress"] == 1
            d = await (await c.get("/api/search?f.kind=in progress", headers=H)).json()
            assert [r["id"] for r in d["results"]] == [3]
            # saved as a collection: the same recordings
            node, skipped = R.from_search("", {"kind": ["in progress"]})
            assert not skipped
            node, skipped = R.from_search("", {"views": ["2-5 views", "viewed once"]})
            assert not skipped
            comp = R.compile_rule(node, fts=srv.store.fts)
            rows = await srv.store._all(f"SELECT m.id FROM media m LEFT JOIN results r ON r.media_id = m.id "
                                        f"WHERE {comp.sql} ORDER BY m.id", comp.args)
            assert [r["id"] for r in rows] == [1, 2]
            srv.transcribing.clear()
            end = time.monotonic() + 6
            while time.monotonic() < end and values(await (await c.get("/api/search", headers=H)).json(), "kind").get("in progress"):
                await asyncio.sleep(0.3)
            assert "in progress" not in values(await (await c.get("/api/search", headers=H)).json(), "kind")
        finally:
            await c.close()
    asyncio.run(go())


def test_the_search_box_knows_views_and_statuses(tmp_path):
    from pytts import rules as R
    from pytts.store import Store
    assert R.parse_search("status:completed")[0] == {"field": "status", "op": "is", "value": "ok"}
    assert R.parse_search('status:"in progress"')[0]["value"] == "in progress"
    assert R.parse_search("views>5")[0] == {"field": "views", "op": ">", "value": "5"}
    assert R.parse_search("viewed>2026-01")[0]["field"] == "viewed"

    async def go():
        st = await Store(str(tmp_path / "c.db")).open()
        for i, kind in ((1, "ok"), (2, "failed"), (3, "ok")):
            await st.db.execute("INSERT INTO media(id, path, name) VALUES (?, ?, ?)", (i, f"/x/{i}.wav", f"{i}.wav"))
            await st.db.execute("INSERT INTO results(media_id, kind) VALUES (?, ?)", (i, kind))
        await st.db.executemany("INSERT INTO activity(at, action, media_id) VALUES (?, 'view', ?)",
                                [(time.time(), 3), (time.time() - 99, 3), (time.time(), 1)])
        await st.db.commit()

        async def ids(q):
            comp = R.compile_rule(R.parse_search(q)[0], fts=st.fts)
            rows = await st._all(f"SELECT m.id FROM media m LEFT JOIN results r ON r.media_id = m.id WHERE {comp.sql} "
                                 f"ORDER BY m.id", comp.args)
            return [r["id"] for r in rows]
        assert await ids("status:completed") == [1, 3]
        assert await ids("status:failed") == [2]
        assert await ids("views>1") == [3]
        assert await ids("views:0") == [2]
        assert await ids("status:completed views<2") == [1]
        await st.close()

    asyncio.run(go())
