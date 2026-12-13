"""Storage through rclone (a fake rclone here: the commands pytts sends, over the local disk): remotes set up
from the app with the backend's questions, secure stores, browsing, the mirror and its cache, streaming,
and a watched folder on a remote."""

import asyncio
import json
import os
import stat
import urllib.request
from pathlib import Path

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings, with_store, sse  # noqa: F401  (fixtures)

FAKE = Path(__file__).resolve().parent / "bin" / "rclone"


@pytest.fixture
def rclone(monkeypatch, tmp_path):
    FAKE.chmod(FAKE.stat().st_mode | stat.S_IEXEC)
    monkeypatch.setenv("PYTTS_RCLONE", str(FAKE))
    monkeypatch.setenv("PYTTS_HOME", str(tmp_path / "home"))
    import importlib
    import pytts.settings as S
    importlib.reload(S)
    from pytts import storage as ST
    importlib.reload(ST)
    yield ST
    ST.SERVED.stop()
    importlib.reload(S)


def test_remotes_stores_mirror_and_streaming(rclone, tmp_path):
    ST = rclone
    cfg = settings(remote_cache_gb=0.000001, remote_cache_days=30)
    assert ST.version(cfg).startswith("rclone v")
    names = {p["name"] for p in ST.providers(cfg)}
    assert {"local", "drive", "crypt", "chunker"} <= names
    assert ST.create(cfg, "disk", "local", {})["done"]
    # a backend that asks: the question comes back, the answer finishes it
    st = ST.create(cfg, "gd", "drive", {"scope": "drive", "client_secret": "s3cret"})
    assert not st["done"] and st["question"]["name"] == "config_is_local" and st["question"]["type"] == "bool"
    assert ST.answer(cfg, "gd", st["state"], True)["done"]
    gd = next(r for r in ST.remotes(cfg) if r["name"] == "gd")
    assert gd["options"]["token"] == "***" and gd["options"]["client_secret"] == "***" and gd["options"]["scope"] == "drive"
    with pytest.raises(ValueError):
        ST.create(cfg, "bad name", "local", {})
    # a secure store over a folder of the disk remote
    base = tmp_path / "cloud"
    base.mkdir()
    keys = ST.make_store(cfg, "vault", f"disk:{base}", "32M")
    assert keys["password"] and keys["salt"] and ST.store_keys("vault")["password"] == keys["password"]
    kf = ST.S.HOME / ST.KEYS_FILE
    assert oct(kf.stat().st_mode & 0o777) == "0o600"
    rem = {r["name"]: r for r in ST.remotes(cfg)}
    assert rem["vault"]["type"] == "crypt" and rem["vault"]["store"] and rem["vault"]["options"]["password"] == "***"
    assert rem["vault-chunks"]["type"] == "chunker" and rem["vault-chunks"]["part_of"] == "vault"
    with pytest.raises(ValueError):
        ST.make_store(cfg, "vault", f"disk:{base}")
    # recordings in it: listed, fetched to the mirror, outputs back, least recently used out
    src = tmp_path / "talk.m4a"
    src.write_bytes(b"\0" * 5000)
    ST.run(cfg, "copyto", str(src), "vault:audio/2024/talk.m4a")
    (base / "audio" / "notes.txt").write_text("not media")
    found = ST.list_media(cfg, "vault:audio")
    assert [f["uri"] for f in found] == ["vault:audio/2024/talk.m4a"] and found[0]["size"] == 5000
    local = ST.fetch(cfg, "vault:audio/2024/talk.m4a", 5000)
    assert local.is_file() and local == ST.mirror_dir(cfg) / "vault" / "audio" / "2024" / "talk.m4a"
    out = local.with_suffix(".transcription.txt")
    out.write_text("hello")
    assert ST.upload_outputs(cfg, local, "vault:audio/2024/talk.m4a", [str(out)]) == [out.name]
    assert (base / "audio" / "2024" / "talk.transcription.txt").read_text() == "hello"
    assert ST.browse(cfg, "vault:audio/2024")[0]["name"] in ("talk.m4a", "talk.transcription.txt")
    gone = ST.evict(cfg)
    assert gone["removed"] == 1 and not local.exists() and out.exists()     # the recording goes, its outputs stay
    assert ST.test(cfg, "vault")["ok"] and not ST.test(cfg, "nowhere:")["ok"]
    # streaming through rclone serve http (ranges)
    url = ST.SERVED.url(cfg, "vault:audio/2024/talk.m4a")
    req = urllib.request.Request(url, headers={"Range": "bytes=0-99"})
    with urllib.request.urlopen(req, timeout=10) as r:
        assert r.status == 206 and len(r.read()) == 100
    ST.delete(cfg, "vault")
    assert "vault" not in ST._keys()


def test_storage_api_and_remote_watch(rclone, demo, tmp_path, monkeypatch):
    ST = rclone
    cloud = tmp_path / "cloud"
    (cloud / "inbox").mkdir(parents=True)
    import shutil
    shutil.copy(demo / "media" / "2024-04-15 Budget meeting.wav", cloud / "inbox" / "call.wav")
    old = cloud / "inbox" / "call.wav"
    os.utime(old, (old.stat().st_atime - 3600, old.stat().st_mtime - 3600))

    async def go(c, H):
        o = await (await c.get("/api/storage", headers=H)).json()
        assert o["rclone"]["version"].startswith("rclone") and o["remotes"] == []
        assert any(p["name"] == "drive" for p in await (await c.get("/api/storage/providers", headers=H)).json())
        st = await (await c.post("/api/storage/remotes", headers=H, json={"name": "disk", "type": "local"})).json()
        assert st["done"]
        st = await (await c.post("/api/storage/remotes", headers=H, json={"name": "gd", "type": "drive"})).json()
        st = await (await c.post("/api/storage/remotes/gd/continue", headers=H, json={"state": st["state"], "result": True})).json()
        assert st["done"]
        assert (await (await c.post("/api/storage/remotes/disk/test", headers=H)).json())["ok"]
        ls = await (await c.get("/api/storage/browse", headers=H, params={"path": f"disk:{cloud}"})).json()
        assert ls[0]["name"] == "inbox" and ls[0]["dir"]
        k = await (await c.post("/api/storage/stores", headers=H, json={"name": "vault", "base": f"disk:{tmp_path / 'v'}"})).json()
        assert k["password"]
        assert (await c.post("/api/storage/remotes", headers=H, json={"name": "x y", "type": "local"})).status == 400
        # a watched folder on a remote: fetched, transcribed, known by its remote path, outputs copied back
        r = await c.post("/api/watch", headers=H, json={"path": f"disk:{cloud}/inbox", "start": False})
        assert r.status == 200, await r.text()
        assert (await c.post("/api/watch", headers=H, json={"path": "nowhere:x", "start": False})).status == 400
    run_web(settings(), go)

    from pytts.watch import Watcher
    cfg = settings(watch_settle=1.0)
    w = Watcher(cfg, log=lambda m: None)

    async def once():
        found = await w.scan()  # (nothing is fetched while looking: a recording is fetched as its run starts)
        assert found == [f"disk:{cloud}/inbox/call.wav"] and not w.remote_of
        ready, later = await w.fetch_remote(found)
        assert len(ready) == 1 and not later and ready[0].endswith("call.wav") and ready[0] in w.remote_of
        assert w.remote_of[ready[0]][0] == f"disk:{cloud}/inbox/call.wav" and w.key_of(ready[0]) == found[0]
        # what a run would do: the recording catalogued at its mirror path, an output next to it
        from pytts.store import Store
        store = await Store(cfg.db).open()
        try:
            await store.db.execute("INSERT INTO media(path, name, dir, ext, size) VALUES (?, 'call.wav', ?, 'wav', 1)",
                                   (str(Path(ready[0]).resolve()), str(Path(ready[0]).parent)))
            await store.db.commit()
        finally:
            await store.close()
        Path(ready[0]).with_suffix(".transcription.txt").write_text("done")
        await w.after_remote(ready)
        store = await Store(cfg.db).open()
        try:
            row = await store._one("SELECT remote FROM media WHERE name = 'call.wav'")
        finally:
            await store.close()
        assert row["remote"] == f"disk:{cloud}/inbox/call.wav"
        assert (cloud / "inbox" / "call.transcription.txt").read_text() == "done"
    asyncio.run(once())


def test_a_listing_that_fails_part_way_stands(rclone, monkeypatch):
    """A NAS's system folders can't be read (permission denied): rclone writes what it could list, stops before
    the closing bracket and fails. That listing stands and says which folders it couldn't read; a folder that
    isn't there is still an error, without rclone's own timestamp (so a watched folder says it once)."""
    import subprocess
    ST = rclone
    err = ("2026/11/30 09:03:44 ERROR : smart: error listing: open smart: permission denied\n"
           "2026/11/30 09:03:44 NOTICE: Failed to lsjson with 14 errors: last error was: error in ListJSON: open smart: "
           "permission denied\n")
    out = ('[\n{"Path":"a/x.m4a","Name":"x.m4a","Size":10,"ModTime":"2026-11-01T00:00:00Z","IsDir":false},\n'
           '{"Path":"b.mp3","Name":"b.mp3","Size":5,"ModTime":"2026-11-02T00:00:00Z","IsDir":false}')
    answers = {"qNasd:home": (1, out, err),
               "qNasd:gone": (3, "[\n", "2026/11/30 09:09:08 NOTICE: Failed to lsjson with 2 errors: last error was: "
                                       "error in ListJSON: directory not found\n")}

    def run(cfg, *args, timeout=0, check=True, json_out=False, tag=None):
        code, o, e = answers[args[1]]
        return subprocess.CompletedProcess(["rclone", *args], code, o, e)
    monkeypatch.setattr(ST, "run", run)
    got = ST.list_folder(settings(), "qNasd:home")
    assert [f["uri"] for f in got["files"]] == ["qNasd:home/a/x.m4a", "qNasd:home/b.mp3"]
    assert got["note"] == "14 folders couldn't be read (permission denied): smart; the rest was listed"
    assert [r["name"] for r in ST.browse(settings(), "qNasd:home")] == ["b.mp3", "x.m4a"]
    with pytest.raises(ST.RcloneError) as e:
        ST.list_folder(settings(), "qNasd:gone")
    assert str(e.value) == ("rclone lsjson qNasd:gone: Failed to lsjson with 2 errors: last error was: error in "
                            "ListJSON: directory not found")
