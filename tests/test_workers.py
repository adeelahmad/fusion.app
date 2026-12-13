"""Limiting the workers to one (from the menu bar or the Pause menu) and back: a run narrows and widens as it goes;
a schedule per node (weekends: 10 workers; weeknights 22:00-07:00: 6) and never more than the node's CPUs; adding
recordings to transcribe next."""

import asyncio
from datetime import datetime

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings  # noqa: F401  (fixtures)


@pytest.fixture
def cpus16(monkeypatch):
    monkeypatch.setattr("os.cpu_count", lambda: 16)


def nums(d):
    return {k: d[k] for k in ("workers", "cpu_workers", "translate_workers", "lanes")}


def test_limit_narrows_and_widens(tmp_path, cpus16):
    from pytts import limit as LM, pipeline as PL
    cfg = settings(db=str(tmp_path / "pytts.db"), workers=2, cpu_workers=3, translate_workers=2)
    assert LM.limit(cfg) is None and LM.effective(cfg)["lanes"] == 5
    LM.save(cfg, 1, by="test")
    assert LM.limit(cfg) == 1 and LM.path_for(cfg).parent == tmp_path
    assert nums(LM.effective(cfg)) == {"workers": 1, "cpu_workers": 1, "translate_workers": 1, "lanes": 1}
    LM.save(cfg, None)
    assert LM.limit(cfg) is None

    async def go():
        r = LM.Resizable(2)
        state = {"in": 0, "most": 0}

        async def job():
            async with r:
                state["in"] += 1
                state["most"] = max(state["most"], state["in"])
                await asyncio.sleep(0.01)
                state["in"] -= 1
        await r.resize(1)
        await asyncio.gather(*[job() for _ in range(5)])
        assert state["most"] == 1
        await r.resize(3)
        state["most"] = 0
        await asyncio.gather(*[job() for _ in range(9)])
        assert state["most"] == 3
        g = PL.Gate(3)
        for _ in range(3):
            await g.acquire(0)
        g.resize(3, 1)               # narrowed while all three are busy
        waiter = asyncio.ensure_future(g.acquire(0))
        g.release()
        g.release()
        await asyncio.sleep(0)
        assert not waiter.done()     # two came out: still one inside, the new size
        g.release()
        await asyncio.sleep(0)
        assert waiter.done()
        g.resize(1, 2)
        assert g.free == 1
    asyncio.run(go())


SAT_NOON = datetime(2026, 11, 28, 12, 0)    # a Saturday
MON_NOON = datetime(2026, 11, 30, 12, 0)
MON_LATE = datetime(2026, 11, 30, 23, 30)
TUE_EARLY = datetime(2026, 12, 1, 3, 0)
SAT_EARLY = datetime(2026, 11, 28, 3, 0)     # Friday night's row runs into it


def test_schedule_and_the_cpu_cap(tmp_path, cpus16, monkeypatch):
    from pytts import limit as LM
    cfg = settings(db=str(tmp_path / "pytts.db"), workers=2, cpu_workers=1, translate_workers=0)
    LM.save_schedule(cfg, [{"days": "weekend", "from": "00:00", "to": "24:00", "workers": 10, "label": "Weekends"},
                           {"days": "weekdays", "from": "22:00", "to": "07:00", "workers": 6, "cpu_workers": 2}])
    rows = LM.schedule(cfg)
    assert rows[0]["days"] == ["sat", "sun"] and rows[1]["days"] == ["mon", "tue", "wed", "thu", "fri"]
    assert LM.planned(cfg, SAT_NOON)["workers"] == 10 and LM.planned(cfg, SAT_NOON)["row"] == 0
    assert LM.planned(cfg, MON_NOON)["workers"] == 2 and LM.planned(cfg, MON_NOON)["why"] == "settings"
    late = LM.planned(cfg, MON_LATE)
    assert (late["workers"], late["cpu_workers"], late["lanes"]) == (6, 2, 8)
    assert LM.planned(cfg, TUE_EARLY)["workers"] == 6          # Monday night's row, after midnight
    assert LM.planned(cfg, SAT_EARLY)["workers"] == 10         # the weekend row comes first
    assert LM.capacity(cfg)["lanes"] == 11 and LM.capacity(cfg)["workers"] == 10
    LM.save(cfg, 1)                                            # the app's limit caps the schedule
    assert nums(LM.effective(cfg, now=SAT_NOON))["lanes"] == 1 and LM.schedule(cfg)  # (and keeps it)
    LM.save(cfg, None)
    monkeypatch.setattr("os.cpu_count", lambda: 4)            # never more than the CPUs
    sat = LM.planned(cfg, SAT_NOON)
    assert (sat["workers"], sat["lanes"], sat["capped"]) == (4, 4, True)
    assert LM.capacity(cfg)["lanes"] == 4
    for bad in ([{"days": ["someday"], "workers": 2}], [{"from": "25:00", "workers": 2}], [{"workers": 0}],
                [{"workers": "many"}], "weekends"):
        with pytest.raises(ValueError):
            LM.clean_schedule(bad)
    assert LM.describe(rows[1]) == "weekdays 22:00-07:00" and LM.describe(rows[0]) == "Weekends all day"


def test_a_run_follows_the_schedule(tmp_path, cpus16, monkeypatch):
    """A run sized for the most any row allows, narrowing and widening to the row in force as it goes."""
    from pytts import limit as LM, pipeline as PL
    cfg = settings(db=str(tmp_path / "pytts.db"), workers=1, cpu_workers=1, translate_workers=0)
    LM.save_schedule(cfg, [{"days": "weekend", "workers": 6}])
    clock = {"now": MON_NOON}
    real = LM.planned
    monkeypatch.setattr(LM, "planned", lambda c, now=None: real(c, now or clock["now"]))
    b = PL.Batch(cfg, [], quiet=True)
    assert b.capacity["workers"] == 6 and b.cpu_pool.size == 1

    async def go():
        b.gpu, b.lanes_sem, b.tsem = LM.Resizable(1), LM.Resizable(1), asyncio.Semaphore(0)
        await b.apply_limit()
        assert (b.gpu.size, b.lanes_sem.size) == (1, 2)
        clock["now"] = SAT_NOON
        await b.apply_limit()
        assert (b.gpu.size, b.lanes_sem.size) == (6, 7) and "schedule" in b.eff_now["why"]
        clock["now"] = MON_NOON
        await b.apply_limit()
        assert (b.gpu.size, b.lanes_sem.size) == (1, 2)
    asyncio.run(go())


def test_web_workers_and_adding_files(demo, tmp_path):
    folder = tmp_path / "new"
    folder.mkdir()
    (folder / "a.wav").write_bytes(b"RIFF")
    (folder / "notes.txt").write_text("x")

    async def go(c, H):
        r = await (await c.get("/api/workers", headers=H)).json()
        assert r["limit"] is None and r["now"]["workers"] == r["configured"]["workers"]
        r = await (await c.post("/api/workers", headers=H, json={"limit": 1, "by": "menu bar"})).json()
        assert r["limit"] == 1 and r["by"] == "menu bar" and r["now"]["lanes"] == 1
        assert (await (await c.get("/api/workers", headers=H)).json())["limit"] == 1
        assert (await c.post("/api/workers", headers=H, json={"limit": "lots"})).status == 400
        r = await (await c.post("/api/workers", headers=H, json={"limit": None})).json()
        assert r["limit"] is None
        # paused first: what's added waits in the queue
        assert (await c.post("/api/pause", headers=H, json={"mode": "finish", "where": "here"})).status == 200
        r = await c.post("/api/watch/add", headers=H, json={"files": [str(folder), "/nowhere/x.wav"]})
        assert r.status == 200, await r.text()
        d = await r.json()
        assert d["added"] == 1 and d["missing"] == ["/nowhere/x.wav"] and d["paused"]
        assert [q["file"] for q in d["queue"]][0].endswith("a.wav")
        assert (await c.post("/api/watch/add", headers=H, json={"files": ["/nowhere"]})).status == 400
        # a schedule for this node: kept, shown with the row in force and the CPU count
        rows = [{"days": ["sat", "sun"], "from": "00:00", "to": "24:00", "workers": 3}]
        r = await (await c.post("/api/workers", headers=H, json={"schedule": rows})).json()
        assert r["schedule"][0]["workers"] == 3 and r["cpus"] >= 1 and "active" in r
        assert (await (await c.get("/api/workers", headers=H)).json())["schedule"] == r["schedule"]
        bad = await c.post("/api/workers", headers=H, json={"schedule": [{"days": ["xyz"], "workers": 2}]})
        assert bad.status == 400 and "days" in (await bad.json())["error"]
        assert (await (await c.post("/api/workers", headers=H, json={"schedule": []})).json())["schedule"] == []
    run_web(settings(), go)
