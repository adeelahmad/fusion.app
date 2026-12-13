"""Sonic, embedded: pytts runs it (here: tests/bin/sonic, a fake that speaks Sonic Channel as sonic-server 1.10
does), keeps it in step with the catalogue, and search finds words spelled differently through it."""

import asyncio
import hashlib
import io
import json
import os
import signal
import tarfile
import time
import types
from pathlib import Path

import pytest

from conftest import TESTS
from test_web import demo, settings  # noqa: F401  (fixtures)

FAKE = str(TESTS / "bin" / "sonic")
H = {"Authorization": "Bearer tok", "X-Pytts": "1"}


# --------------------------------------------------------------------------- text
def test_text_for_sonic():
    from pytts import sonic as SN
    assert SN.clean('say "hi"\n\\ there\x00') == "say hi there"
    parts = SN.chunks(" ".join(["kahani"] * 1000), 120)
    assert all(len(p.encode()) <= 120 for p in parts) and " ".join(parts) == " ".join(["kahani"] * 1000)
    assert SN.like("tarekh", "tareekh") and SN.like("taree", "tareekh") and not SN.like("tarekh", "kahani")
    assert not SN.like("thik", "theek")  # two typos in four letters: more than Sonic allows
    html, found = SN.marked("Haan, tareekh ka card <b>", ["tarekh"])
    assert html == "Haan, <mark>tareekh</mark> ka card &lt;b&gt;" and found == ["tareekh"]


# --------------------------------------------------------------------------- the engine
async def _catalogue(tmp: Path):
    from pytts.store import Store
    st = await Store(str(tmp / "c.db")).open()
    for mid, lines in ((1, ["haan bhai party ki baat", "lahore mein theek hai"]),
                       (2, ["kal karachi jana hai", "card aa gaya"])):
        await st.db.execute("INSERT INTO media(id, path, name, dated) VALUES (?, ?, ?, ?)",
                            (mid, f"/x/{mid}.wav", f"{mid}.wav", mid))
        await st.db.execute("INSERT INTO results(media_id, kind, updated) VALUES (?, 'ok', 1)", (mid,))
        for i, t in enumerate(lines):
            await st.db.execute("INSERT INTO segments(media_id, idx, t0, t1, text) VALUES (?, ?, ?, ?, ?)",
                                (mid, i, i * 2.0, i * 2.0 + 1.5, t))
    await st.db.commit()
    return st


def _cfg(tmp: Path, **kw):
    base = dict(db=str(tmp / "c.db"), sonic_bin=FAKE, sonic_port=0, search_engine="auto", log_dir=str(tmp / "logs"))
    base.update(kw)
    return types.SimpleNamespace(**base)


async def _ready(e, timeout=20.0):
    end = time.time() + timeout
    while not e.ready:
        assert time.time() < end, (e.state, e.error)
        await asyncio.sleep(0.05)


def test_engine_keeps_sonic_in_step(tmp_path):
    from pytts import sonic as SN

    async def go():
        st = await _catalogue(tmp_path)
        e = SN.Engine(_cfg(tmp_path), st)
        e.start()
        await _ready(e)
        try:
            assert SN.active() is e
            lines, recs = await e.find("pary")  # one letter short: Sonic's spelling tolerance
            assert lines == {1: [0]}
            assert (await e.find("lahor"))[0] == {1: [1]}  # cut short
            assert await e.suggest("kar") == ["karachi"]
            st_ = await e.status()
            assert st_["state"] == "running" and st_["indexed"] == 2 and st_["objects"] == {"lines": 4, "recs": 2}
            cfg_text = (e.dir / "sonic.cfg").read_text()
            assert "127.0.0.1:" in cfg_text and "query_alternates_try = 12" in cfg_text and "[search]" in cfg_text
            assert oct(os.stat(e.dir / "sonic.cfg").st_mode & 0o777) == "0o600"

            # an edit: the line pushed again, the old words gone
            await st.db.execute("UPDATE segments SET text = 'islamabad jana hai' WHERE media_id = 2 AND idx = 0")
            await st.db.execute("UPDATE results SET edited = 5, updated = 5 WHERE media_id = 2")
            await st.db.commit()
            assert await e.sync() == 1
            assert (await e.find("islamabad"))[0] == {2: [0]} and (await e.find("karachi"))[0] == {}
            assert await e.sync() == 0  # nothing changed: nothing pushed

            # a copy of recording 1 (its transcript reused) isn't pushed: found through its original
            await st.db.execute("INSERT INTO media(id, path, name, dated) VALUES (3, '/y/1 copy.wav', '1 copy.wav', 3)")
            await st.db.execute("INSERT INTO results(media_id, kind, updated, reused_from) VALUES (3, 'ok', 9, 1)")
            await st.db.execute("INSERT INTO segments(media_id, idx, text) SELECT 3, idx, text FROM segments "
                                "WHERE media_id = 1")
            await st.db.commit()
            e.poke()
            await e.sync()
            assert (await e.status())["indexed"] == 2
            assert (await e.find("party"))[0] == {1: [0], 3: [0]}

            # gone from the catalogue: taken out of Sonic
            await st.db.execute("DELETE FROM media WHERE id = 2")
            await st.db.commit()
            e.poke()
            await e.sync()
            assert (await e.find("islamabad"))[0] == {} and (await e.counts()) == {"lines": 2, "recs": 1}

            # everything again
            await e.reindex()
            await e.sync()
            assert (await e.counts()) == {"lines": 2, "recs": 1} and (await e.find("pary"))[0] == {1: [0], 3: [0]}
        finally:
            await e.stop()
            await st.close()
        assert e.state == "stopped" and SN.active() is None and not (e.dir / "sonic.pid").exists()

    asyncio.run(go())


def test_sonic_is_started_again_when_it_stops(tmp_path):
    from pytts import sonic as SN

    async def go():
        st = await _catalogue(tmp_path)
        e = SN.Engine(_cfg(tmp_path), st)
        e.start()
        await _ready(e)
        try:
            first = e.proc.pid
            os.kill(first, signal.SIGKILL)  # it dies
            end = time.time() + 30
            while not (e.ready and e.proc is not None and e.proc.pid != first):
                assert time.time() < end, (e.state, e.error)
                await asyncio.sleep(0.1)
            assert e.restarts == 1 and (await e.find("pary"))[0] == {1: [0]}  # its index survived
        finally:
            await e.stop()
            await st.close()

    asyncio.run(go())


def test_no_sonic_or_one_that_wont_start(tmp_path, monkeypatch):
    from pytts import sonic as SN

    async def go():
        st = await _catalogue(tmp_path)
        monkeypatch.setattr(SN, "_candidates", lambda cfg: [str(tmp_path / "nothing")])
        e = SN.Engine(_cfg(tmp_path, sonic_bin=""), st)
        e.start()
        await asyncio.sleep(0.3)
        assert e.state == "missing" and "Install" in e.error and SN.active() is None
        monkeypatch.undo()
        monkeypatch.setenv("FAKE_SONIC_FAIL", "1")
        e2 = SN.Engine(_cfg(tmp_path), st)
        e2.start()
        end = time.time() + 10
        while e2.state != "failed":
            assert time.time() < end, e2.state
            await asyncio.sleep(0.05)
        assert "fake failure" in e2.error and not e2.ready
        await e2.stop()
        await st.close()

    asyncio.run(go())


def test_installing_the_official_build_checks_its_checksum(tmp_path, monkeypatch):
    from pytts import settings as S
    from pytts import sonic as SN
    monkeypatch.setattr(S, "HOME", tmp_path / "home")
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as t:
        data = b"#!/bin/sh\necho sonic-server 1.10.2\n"
        info = tarfile.TarInfo("./sonic/sonic")
        info.size = len(data)
        t.addfile(info, io.BytesIO(data))
    blob = buf.getvalue()
    urls = []

    def get(url):
        urls.append(url)
        return blob
    path = SN.fetch_release("v1.10.2-x86_64-gnu.tar.gz", hashlib.sha256(blob).hexdigest(), lambda m: None, get)
    assert Path(path) == tmp_path / "home" / "bin" / "sonic" and os.access(path, os.X_OK)
    assert urls == ["https://github.com/valeriansaliou/sonic/releases/download/v1.10.2/v1.10.2-x86_64-gnu.tar.gz"]
    with pytest.raises(SN.SonicError, match="checksum"):
        SN.fetch_release("v1.10.2-x86_64-gnu.tar.gz", "0" * 64, lambda m: None, get)


# --------------------------------------------------------------------------- search
def test_search_finds_words_spelled_otherwise(demo):
    from aiohttp.test_utils import TestClient, TestServer
    from pytts.web.server import Server
    cfg = settings(sonic_bin=FAKE)

    async def go():
        srv = Server(cfg, access_token="tok")
        c = TestClient(TestServer(srv.app, host="127.0.0.1"))
        await c.start_server()
        try:
            end = time.time() + 30
            while not (await (await c.get("/api/sonic", headers=H)).json()).get("ready"):
                assert time.time() < end
                await asyncio.sleep(0.1)
            d = await (await c.get("/api/search?q=pary", headers=H)).json()  # the demo says "party"
            assert d["total"] == 3 and d["engine"] == "sonic" and d["variants"] == ["party"], d
            assert all(any("<mark>party</mark>" in s["html"] for s in r["snippets"]) for r in d["results"])
            exact = await (await c.get("/api/search?q=pary&exact=1", headers=H)).json()
            assert exact["total"] == 0 and exact["engine"] == "sqlite"
            d = await (await c.get("/api/search?q=lahre", headers=H)).json()  # Lahore, a letter missing
            assert d["total"] >= 1 and "lahore" in d["variants"]
            both = await (await c.get("/api/search?q=pary lahre", headers=H)).json()  # every word somewhere
            assert 0 < both["total"] <= d["total"]
            facets = both["facets"]["language"]["values"]
            assert sum(v["count"] for v in facets) == both["total"]
            s = await (await c.get("/api/search/suggest?q=card par", headers=H)).json()
            assert s["word"] == "par" and "party" in s["words"]
            sysv = await (await c.get("/api/system", headers=H)).json()
            assert sysv["search"]["state"] == "running" and sysv["search"]["indexed"] >= 3
            r = await c.post("/api/system/search/reindex", headers=H)
            assert r.status == 200
            # search_engine sqlite: Sonic stopped, search as written only
            r = await c.post("/api/settings", headers=H, json={"search_engine": "sqlite"})
            assert r.status == 200, await r.text()
            assert srv.sonic.state == "off" and srv.sonic.proc is None and not srv.sonic.ready
            d = await (await c.get("/api/search?q=pary", headers=H)).json()
            assert d["total"] == 0 and d["engine"] == "sqlite"
        finally:
            await c.close()

    asyncio.run(go())
