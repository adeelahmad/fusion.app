"""Snapshots of the catalogue and its indexes in the store (a fake rclone over the local disk): taken when
something changed, only new chunks sent, the newest kept, restored on another machine; Sonic's index with them."""

import asyncio
import json
import sqlite3
import time
from pathlib import Path

import numpy as np
import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_storage import rclone  # noqa: F401  (fixture)
from test_web import demo, run_web, settings, sse  # noqa: F401  (fixtures)

SONIC = Path(__file__).resolve().parent / "bin" / "sonic"


def fake_print(rng, seconds=60.0):
    from pytts import prints as P
    n = int(seconds * 6)
    t = np.sort(rng.integers(0, int(seconds * P.FPS), n)).astype(np.uint32)
    h = rng.integers(0, 1 << 32, n, dtype=np.uint64).astype(np.uint32)
    return {"h": h.astype("<u4").tobytes(), "t": t.astype("<u4").tobytes(), "seconds": seconds, "layout": P.LAYOUT}


async def ready(c, H):
    end = time.time() + 30
    while not (await (await c.get("/api/sonic", headers=H)).json()).get("ready"):
        assert time.time() < end, "Sonic never got ready"
        await asyncio.sleep(0.1)


def chunks_there(cloud: Path):
    return sorted(p.name for p in cloud.rglob("chunks/*/*") if p.is_file())


def test_snapshots_are_incremental_pruned_and_restored(rclone, demo, tmp_path, monkeypatch):
    ST = rclone
    from pytts import offsite as O
    from pytts import prints as P
    cloud = tmp_path / "cloud"
    cloud.mkdir()
    ST.create(settings(), "disk", "local", {})
    cfg = settings(archive_store=f"disk:{cloud}/store", snapshot_keep=2)
    # the index of what recordings sound like, with runs, and a collection index
    monkeypatch.setattr(P, "FLUSH_AT", 500)
    rng = np.random.default_rng(0)
    ix = P.Prints(P.path_for(cfg.db))
    talks = {mid: fake_print(rng) for mid in range(1, 6)}
    for mid, made in talks.items():
        ix.save(mid, f"k{mid}", made)
    ix.close()
    rag = O.S.HOME / "lancedb" / "c1.lance"
    rag.mkdir(parents=True)
    passages = rng.bytes(300_000)
    (rag / "data.bin").write_bytes(passages)

    first = O.take(cfg)
    assert first["taken"] and first["sent"] > 0 and first["files"] >= 4
    folder = cloud / "store" / ".pytts" / O.machine()
    assert (folder / "snapshots" / first["name"]).is_file()
    m = json.loads((folder / "snapshots" / first["name"]).read_text())
    names = {f["name"] for f in m["files"]}
    assert {"catalog.db", "prints/index.db", "prints/log.bin", "rag/c1.lance/data.bin"} <= names
    assert any(n.startswith("prints/runs/") for n in names)
    assert O.take(cfg)["taken"] is False  # nothing changed
    assert not O.due(settings(archive_store=f"disk:{cloud}/store", snapshot_minutes=0))

    # a change to the catalogue: only the chunks it touched are sent
    db = sqlite3.connect(cfg.db)
    db.execute("UPDATE segments SET text = 'changed after the first snapshot' WHERE idx = 0")
    db.commit()
    db.close()
    time.sleep(1.1)  # (another second: names are by the second)
    second = O.take(cfg)
    assert second["taken"] and 0 < second["sent"] < first["sent"] / 3, (second, first)
    third_db = sqlite3.connect(cfg.db)
    third_db.execute("UPDATE segments SET text = 'the newest' WHERE idx = 1")
    third_db.commit()
    third_db.close()
    time.sleep(1.1)
    third = O.take(cfg)
    assert third["pruned"] == 1  # two kept
    needed = O.manifest(cfg, third["name"])["files"][0]["chunks"][0]  # (one the newest snapshot needs)
    kept = [s["name"] for s in O.listing(cfg)]
    assert kept == [third["name"], second["name"]]
    named = set()
    for s in kept:
        for f in O.manifest(cfg, s)["files"]:
            named.update(f["chunks"])
    assert set(chunks_there(cloud)) == named  # the first one's own chunks went with it
    st = O.status(cfg)
    assert st["last"]["name"] == third["name"] and st["error"] is None and st["changed"] is False

    # another machine: nothing here yet, everything from the newest snapshot
    other = tmp_path / "other"
    cfg2 = settings(archive_store=f"disk:{cloud}/store", db=str(other / "catalog.db"))
    monkeypatch.setattr(O, "machine", lambda: "newbox-1234567")
    every = O.everywhere(cfg2)
    assert [s["name"] for s in every] == kept and {s["machine"] for s in every} != {"newbox-1234567"}
    res = O.restore(cfg2, log=lambda m: None)
    assert res["restored"] == third["name"] and [Path(a).name[:22] for a in res["moved_aside"]] == \
        ["lancedb.before-restore"]  # (this test's two machines share a home: the collections' index was here)
    con = sqlite3.connect(str(other / "catalog.db"))
    assert con.execute("SELECT text FROM segments WHERE idx = 1 LIMIT 1").fetchone()[0] == "the newest"
    assert con.execute("PRAGMA integrity_check").fetchone()[0] == "ok"
    con.close()
    back = P.Prints(P.path_for(cfg2.db))
    assert back.count() == 5
    h, t = P.unpack(talks[3])
    assert P.find(back, {"h": h[50:250].tobytes(), "t": t[50:250].tobytes(), "seconds": 30})[0][0] == 3
    back.close()
    assert (O.S.HOME / "lancedb" / "c1.lance" / "data.bin").read_bytes() == passages
    # an older snapshot by name; a catalogue here already needs --force (it's moved aside)
    with pytest.raises(O.OffsiteError, match="already"):
        O.restore(cfg2, second["name"], log=lambda m: None)
    res = O.restore(cfg2, second["name"][:-5], force=True, log=lambda m: None)
    assert res["restored"] == second["name"] and any("catalog.db.before-restore" in a for a in res["moved_aside"])
    con = sqlite3.connect(str(other / "catalog.db"))
    assert con.execute("SELECT text FROM segments WHERE idx = 1 LIMIT 1").fetchone()[0] != "the newest"
    con.close()
    # a damaged chunk is found, nothing is put in place
    victim = next((cloud / "store" / ".pytts").rglob(f"chunks/{needed[:2]}/{needed}"))
    victim.write_bytes(b"not zlib")
    before = (other / "catalog.db").stat().st_mtime_ns
    with pytest.raises(O.OffsiteError, match="missing or damaged|doesn't match"):
        O.restore(cfg2, force=True, log=lambda m: None)
    assert (other / "catalog.db").stat().st_mtime_ns == before


def test_snapshots_in_the_app_with_sonic(rclone, demo, tmp_path, monkeypatch):
    ST = rclone
    from pytts import offsite as O
    SONIC.chmod(0o755)
    monkeypatch.setenv("PYTTS_SONIC", str(SONIC))
    cloud = tmp_path / "cloud"
    cloud.mkdir()
    ST.create(settings(), "disk", "local", {})
    cfg = settings(archive_store=f"disk:{cloud}/store", search_engine="sonic", snapshot_minutes=0)

    async def go(c, H):
        await ready(c, H)
        r = await (await c.get("/api/storage/snapshots", headers=H)).json()
        assert r["place"].endswith("/store/.pytts") and r["last"] is None and r["list"] == []
        job = (await (await c.post("/api/storage/snapshots/now", headers=H)).json())["job"]
        events = await sse(c, H, job)
        end = events[-1]["job"]
        assert end["status"] == "done" and end["result"]["taken"] and end["result"]["sonic"], events[-3:]
        assert any(e["type"] == "progress" and e["total"] for e in events)
        r = await (await c.get("/api/storage/snapshots", headers=H)).json()
        assert r["last"]["name"] == end["result"]["name"] and [s["name"] for s in r["list"]] == [r["last"]["name"]]
        return end["result"]
    taken = run_web(cfg, go)
    m = O.manifest(cfg, taken["name"])
    names = {f["name"] for f in m["files"]}
    assert "sonic/state.db" in names and "sonic/kv/fake.json" in names

    # restored on another machine: Sonic takes its index in (nothing pushed again), search finds words at once
    other = tmp_path / "other"
    cfg2 = settings(archive_store=f"disk:{cloud}/store", db=str(other / "catalog.db"), search_engine="sonic",
                    snapshot_minutes=0)
    monkeypatch.setattr(O, "machine", lambda: "newbox-1234567")
    O.restore(cfg2, log=lambda m: None)
    from pytts import sonic as SN
    assert (SN.folder(cfg2) / "restore" / "kv" / "fake.json").is_file()

    async def again(c, H):
        await ready(c, H)
        assert not (SN.folder(cfg2) / "restore").exists()
        st = SN.ACTIVE.last_sync if SN.ACTIVE is not None else {}
        assert st.get("pushed", 0) == 0, st  # all of it was there already
        r = await (await c.get("/api/search", headers=H, params={"q": "budget"})).json()
        assert r["total"] >= 1 and r.get("sonic")
    run_web(cfg2, again)


def test_your_own_rclone_config_is_offered(rclone, tmp_path, monkeypatch):
    ST = rclone
    assert ST.user_config(settings()) is None  # none of your own
    mine = tmp_path / "rclone.conf"
    mine.write_text(json.dumps({"gdrive": {"type": "drive"}, "nas": {"type": "local"}}))
    monkeypatch.setenv("FAKE_RCLONE_USER_CONFIG", str(mine))
    assert ST.user_config(settings()) == {"path": str(mine), "remotes": ["gdrive", "nas"]}
    assert ST.user_config(settings(rclone_config=str(mine))) is None  # the one in use already
