"""Watched folders on rclone remotes, and the rules every watched folder goes by: the ready-made ignore lists, a
folder's own (take only, leave out, sizes), folders rclone needn't list, listing on the folder's own schedule,
settling between listings, fetching only as a run starts (within the mirror's size), downloads that fail tried again
later, a node with room taking each recording (claimed, so busy nodes leave it), and the API behind the app."""

import asyncio
import json
import os
import time
from pathlib import Path

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_storage import rclone  # noqa: F401  (fixture)
from test_web import demo, run_web, settings  # noqa: F401  (fixtures)


def _rel_skip(cfg, opts=None):
    from pytts import watchfilter as WF
    return WF.FolderFilter.of(cfg, opts or {})


def test_folder_rules_presets_only_sizes_and_explain(tmp_path, monkeypatch):
    monkeypatch.setenv("PYTTS_HOME", str(tmp_path / "home"))
    from pytts import watchfilter as WF
    import pytts.settings as S
    cfg = settings(ignore=["*.tmp", "Old stuff/"])
    f = _rel_skip(cfg)
    assert f.check("Calls/2024/a.m4a", 5000) == ""
    assert f.check("@eaDir/a.m4a") == "ignored"                    # a NAS's own folder (nas)
    assert f.check("#recycle/x/a.m4a") == "ignored"
    assert f.check("~$call.m4a") == "ignored"                      # still arriving (partial)
    assert f.check("a.m4a.part") == "type" and f.check("notes.txt") == "type" and f.check("._a.m4a") == "type"
    assert f.check(".git/a.wav") == "hidden" and f.check("Old stuff/a.wav") == "ignored"
    assert _rel_skip(settings(include_hidden=True)).check(".git/a.wav") == "ignored"   # (sync: .git/)
    only = _rel_skip(cfg, {"only": "Calls/**\n# a comment\n"})
    assert only.check("Calls/a.m4a") == "" and only.check("Other/a.m4a") == "only"
    sized = _rel_skip(cfg, {"min_size": "1k", "max_size": "10k"})
    assert sized.check("a.m4a", 10) == "size" and sized.check("a.m4a", 5000) == "" and sized.check("a.m4a", 50000) == "size"
    mine = _rel_skip(cfg, {"global_ignore": False, "ignore": ["skip-me/"]})
    assert mine.check("@eaDir/a.m4a") == "" and mine.check("skip-me/a.m4a") == "ignored"
    back = _rel_skip(cfg, {"ignore": ["!@eaDir/"]})               # taken back: rclone lists everything then
    assert back.check("@eaDir/a.m4a") == "" and back.rclone_excludes() == []
    ex = f.rclone_excludes()
    assert "@eaDir/**" in ex and ".git/**" in ex and "Old stuff/**" in ex and not any("*.tmp" in e for e in ex)
    why = WF.explain(cfg, "share/@eaDir/thumb/a.m4a")
    assert not why["taken"] and why["reason"] == "ignored" and why["pattern"] == "@eaDir/" and "@eaDir/" in why["why"]
    assert WF.explain(cfg, "a.m4a", 10, {"min_size": "1k"})["reason"] == "size"
    assert WF.explain(cfg, "Calls/a.m4a")["taken"]
    # a folder's options, checked
    assert WF.clean_options({"only": "a/**\n\nb/**", "min_size": "", "poll_minutes": "2"}) == {"only": ["a/**", "b/**"],
                                                                                             "poll_minutes": 2.0}
    for bad in ({"min_size": "lots"}, {"poll_minutes": 0}, {"poll_minutes": "x"}):
        with pytest.raises(ValueError):
            WF.clean_options(bad)
    with pytest.raises(ValueError):
        S.check({"watch_ignore_presets": ["system", "bogus"]})
    S.check({"watch_ignore_presets": ["system"], "remote_poll_minutes": 10})


def test_local_folder_goes_by_its_own_rules(tmp_path, monkeypatch):
    monkeypatch.setenv("PYTTS_HOME", str(tmp_path / "home"))
    from pytts.watch import Watcher
    root = tmp_path / "rec"
    for rel, n in (("Calls/a.m4a", 4000), ("Calls/@eaDir/b.m4a", 4000), ("Calls/tiny.m4a", 10), ("Music/c.m4a", 4000),
                   ("~$d.m4a", 4000)):
        (root / rel).parent.mkdir(parents=True, exist_ok=True)
        (root / rel).write_bytes(b"\0" * n)
    old = time.time() - 3600
    for p in root.rglob("*"):
        os.utime(p, (old, old))
    cfg = settings(watch_settle=0.0, db="")
    w = Watcher(cfg, log=lambda m: None, use_db=False)

    async def folders():
        return [{"id": None, "path": str(root), "enabled": 1, "options": {"only": ["Calls/**"], "min_size": "1k"}}]
    w.folders = folders  # type: ignore[assignment]
    ready = asyncio.run(w.scan())
    assert [Path(p).relative_to(root).as_posix() for p in ready] == ["Calls/a.m4a"]


def _cloud(tmp_path, files):
    cloud = tmp_path / "cloud" / "inbox"
    for rel, (n, age) in files.items():
        p = cloud / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(b"\0" * n)
        t = time.time() - age
        os.utime(p, (t, t))
    return cloud


def _calls(log: Path, cmd: str):
    return [json.loads(x) for x in log.read_text().splitlines() if json.loads(x)["cmd"] == cmd] if log.exists() else []


def test_remote_listing_rules_and_polling(rclone, tmp_path, monkeypatch):
    ST = rclone
    log = tmp_path / "rclone.log"
    monkeypatch.setenv("FAKE_RCLONE_LOG", str(log))
    cfg = settings(watch_settle=1.0, remote_poll_minutes=5, db="")
    assert ST.create(cfg, "disk", "local", {})["done"]
    cloud = _cloud(tmp_path, {"old.m4a": (5000, 3600), "sub/two.wav": (6000, 3600), "@eaDir/thumb.m4a": (5000, 3600),
                              ".hidden/x.m4a": (5000, 3600), "notes.txt": (10, 3600), "~$part.m4a": (5000, 3600),
                              "big.m4a": (9000, 3600)})
    root = f"disk:{cloud}"
    from pytts import watchfilter as WF
    got = ST.list_folder(cfg, root, WF.FolderFilter.of(cfg, {"max_size": "8k"}))
    assert sorted(f["uri"] for f in got["files"]) == [f"{root}/old.m4a", f"{root}/sub/two.wav"]
    assert got["skipped"] == {"type": 1, "ignored": 1, "size": 1}          # @eaDir and .hidden: never even listed
    call = _calls(log, "lsjson")[-1]
    assert "@eaDir/**" in call["exclude"] and ".*/**" in call["exclude"] and call["fast_list"] and call["ignore_case"]

    from pytts.watch import Watcher
    w = Watcher(cfg, [root], log=lambda m: None, use_db=False)
    assert w.fixed_dirs == [root]
    events = []
    w.on_event = events.append
    (cloud / "new.m4a").write_bytes(b"\0" * 5000)                         # still arriving: just written
    n0 = len(_calls(log, "lsjson"))
    found = asyncio.run(w.scan())
    assert sorted(found) == [f"{root}/big.m4a", f"{root}/old.m4a", f"{root}/sub/two.wav"]   # not new.m4a yet
    assert not ST.mirror_dir(cfg).exists() or not any(ST.mirror_dir(cfg).rglob("*.m4a"))   # nothing fetched to look
    w.queue += found
    time.sleep(1.2)
    assert asyncio.run(w.scan()) == [] and len(_calls(log, "lsjson")) == n0 + 1   # not listed again before its poll
    w.list_now, w.inline_lists = True, True                                # Look now: listed again, still unchanged
    assert asyncio.run(w.scan()) == [f"{root}/new.m4a"] and len(_calls(log, "lsjson")) == n0 + 2
    st = w.status()
    assert st["remote"][root]["files"] == 4 and st["remote"][root]["skipped"]["type"] == 1 and st["remote"][root]["next"]
    # in the background after the first listing: the look doesn't wait for it
    w.inline_lists = False
    (cloud / "later.m4a").write_bytes(b"\0" * 5000)
    os.utime(cloud / "later.m4a", (time.time() - 3600, time.time() - 3600))
    w.queue.append(f"{root}/new.m4a")

    async def background():
        w.list_now = True
        first = await w.scan()
        task = w.remote_state[root]["task"]
        assert task is not None and first == []
        await task
        assert w.wake.is_set()
        return await w.scan()
    assert asyncio.run(background()) == [f"{root}/later.m4a"]

    # fetched as the run starts, within the mirror's size: the rest wait for the next run
    small = settings(watch_settle=1.0, db="", remote_cache_gb=8000 / 1024 ** 3)
    w.cfg = small
    files, later = asyncio.run(w.fetch_remote([f"{root}/old.m4a", f"{root}/sub/two.wav"]))
    assert len(files) == 1 and Path(files[0]).is_file() and later == [f"{root}/sub/two.wav"]
    assert w.key_of(files[0]) == f"{root}/old.m4a" and w.fetching is None
    assert any(e["type"] == "watch.fetch" for e in events) and any(e["type"] == "watch.fetched" for e in events)
    # a download that fails: tried again later, not at every look; after 5 tries, left until Retry
    w.cfg = cfg
    w.queue = []
    big = f"{root}/big.m4a"
    real = ST.fetch

    def broken(*a, **k):
        raise ST.RcloneError("rclone copyto: connection reset by peer")
    monkeypatch.setattr(ST, "fetch", broken)
    files, later = asyncio.run(w.fetch_remote([big]))
    assert files == [] and later == []
    fail = w.fetch_failures[big]
    assert fail["tries"] == 1 and fail["next"] > time.time() + 200 and "connection reset" in fail["error"]
    assert w.status()["fetch_failed"][0]["file"] == big
    w.list_now, w.inline_lists = True, True
    assert big not in asyncio.run(w.scan())                                # waits for its next try
    w.fetch_failures[big]["next"] = 0
    assert big in asyncio.run(w.scan())                                    # its turn again
    for _ in range(4):
        asyncio.run(w.fetch_remote([big]))
    assert w.fetch_failures[big]["tries"] == 5 and big in w.handled        # given up: Retry takes it again
    w.fetch_failures[big]["next"] = 0
    assert big not in asyncio.run(w.scan())
    monkeypatch.setattr(ST, "fetch", real)
    assert w.retry([big]) == 1 and w.queue[0] == big and big not in w.fetch_failures
    files, later = asyncio.run(w.fetch_remote([big]))
    assert len(files) == 1 and Path(files[0]).stat().st_size == 9000
    # a remote folder whose remote isn't set up on this node (another node's): said so, nothing else
    ghost = Watcher(cfg, ["ghost:Recordings"], log=lambda m: None, use_db=False)
    assert asyncio.run(ghost.scan()) == [] and ghost.per_folder["ghost:Recordings"] == -3


def test_remote_run_maps_back_and_copies_outputs(rclone, tmp_path):
    ST = rclone
    cfg = settings(watch_settle=0.0, db="")
    assert ST.create(cfg, "disk", "local", {})["done"]
    cloud = _cloud(tmp_path, {"a.m4a": (5000, 3600), "b.m4a": (5000, 3600)})
    root = f"disk:{cloud}"
    from pytts.watch import Watcher
    w = Watcher(cfg, [root], log=lambda m: None, use_db=False)
    calls = []

    async def fake_run(files, known_only=False):
        calls.append(list(files))
        if len(calls) == 1:  # stopped after the first: the second goes back to the queue (as remote:path)
            Path(files[0]).with_suffix(".transcription.txt").write_text("done")
            w.front = files[1:]
            await w.after_remote(files[:1])
            return 130
        for f in files:
            Path(f).with_suffix(".transcription.txt").write_text("done")
        await w.after_remote(files)
        return 0
    w.run_batch = fake_run  # type: ignore[assignment]

    async def go():
        found = await w.scan()
        assert sorted(found) == [f"{root}/a.m4a", f"{root}/b.m4a"]
        await w._runs(sorted(found))
        assert all(not p.startswith("/") for p in w.queue) and w.queue == [f"{root}/b.m4a"]
        assert f"{root}/a.m4a" in w.handled and f"{root}/b.m4a" not in w.handled
        assert (cloud / "a.transcription.txt").read_text() == "done"
        batch, w.queue = w.queue, []
        await w._runs(batch)
        assert (cloud / "b.transcription.txt").read_text() == "done" and f"{root}/b.m4a" in w.handled
        assert await w.scan() == []                                         # done: not taken again
        # Retry with the copy's path: its remote:path goes first in the queue
        assert w.retry([calls[0][0]]) == 1 and w.queue == [f"{root}/a.m4a"]
    asyncio.run(go())
    assert all(Path(p).is_relative_to(ST.mirror_dir(cfg)) for c in calls for p in c)


def test_a_node_with_room_takes_remote_recordings(rclone, demo, tmp_path):
    ST = rclone
    from pytts import nodes as N, peer as P
    from pytts.store import Store
    cfg = settings(watch_settle=0.0)
    assert ST.create(cfg, "disk", "local", {})["done"]
    cloud = _cloud(tmp_path, {"one.m4a": (5000, 3600)})
    root = f"disk:{cloud}"
    other = P.Identity.load(tmp_path / "other")

    async def go():
        store = await Store(cfg.db).open()
        try:
            await N.add_peer(store, other.pubkey, "gpu-box", [])
        finally:
            await store.close()
        from pytts.watch import Watcher
        w = Watcher(cfg, [root], log=lambda m: None)
        w.inline_lists = True  # (each Look now lists within the look)
        found = await w.scan()
        assert found == [f"{root}/one.m4a"] and N.LOAD.get("free") is not None
        it = w.remote_state[root]["rows"][f"{root}/one.m4a"]
        store = await Store(cfg.db).open()
        try:
            c = await store._one("SELECT node FROM node_claims WHERE fp = ?", (N.remote_fp(f"{root}/one.m4a", *it),))
            assert c and c["node"] == N.identity().id
            # another node's live claim: left to it
            (cloud / "two.m4a").write_bytes(b"\0" * 5000)
            os.utime(cloud / "two.m4a", (time.time() - 3600, time.time() - 3600))
            st2 = (cloud / "two.m4a").stat()
            fp2 = N.remote_fp(f"{root}/two.m4a", st2.st_size, st2.st_mtime)
            await store.db.execute("INSERT INTO node_claims(fp, node, at, until) VALUES (?, ?, ?, ?)",
                                   (fp2, other.id, time.time(), time.time() + 3600))
            await store.db.commit()
        finally:
            await store.close()
        w.queue += found
        w.list_now = True
        assert await w.scan() == [] and w.elsewhere[f"{root}/two.m4a"]["reason"] == "claimed"
        # busy (a run going): new ones aren't claimed here - a node with room takes them
        (cloud / "three.m4a").write_bytes(b"\0" * 5000)
        os.utime(cloud / "three.m4a", (time.time() - 3600, time.time() - 3600))
        w.run_task = asyncio.ensure_future(asyncio.sleep(30))
        w.list_now = True
        try:
            assert await w.scan() == [] and w.waiting == [f"{root}/three.m4a"] and N.LOAD["free"] is False
            assert w.status()["waiting"] == 1
        finally:
            w.run_task.cancel()
        st3 = (cloud / "three.m4a").stat()
        store = await Store(cfg.db).open()
        try:
            assert not await store._one("SELECT 1 FROM node_claims WHERE fp = ?",
                                        (N.remote_fp(f"{root}/three.m4a", st3.st_size, st3.st_mtime),))
            # a faster node is about: new ones are left to it for node_defer_minutes, unless it says it's busy
            slow = settings(node_defer_minutes=10, node_weight=1)
            await store.db.execute("UPDATE peers SET info = ?, last_seen = ?",
                                   (json.dumps({"weight": 100, "load": {"free": True, "at": time.time()}}), time.time()))
            await store.db.commit()
            why = {}
            assert not await N.may_take(store, slow, "remote:x", time.time(), why) and why["reason"] == "deferred"
            await store.db.execute("UPDATE peers SET info = ?",
                                   (json.dumps({"weight": 100, "load": {"free": False, "at": time.time()}}),))
            await store.db.commit()
            assert await N.may_take(store, slow, "remote:x", time.time())
        finally:
            await store.close()
        w.list_now = True
        assert await w.scan() == [f"{root}/three.m4a"]                      # free again: taken here
    asyncio.run(go())


def test_watch_filters_and_remote_folders_in_the_api(rclone, demo, tmp_path):
    cloud = _cloud(tmp_path, {"Calls/a.m4a": (5000, 3600), "Calls/b.wav": (5000, 3600), "readme.txt": (10, 3600)})

    async def go(c, H):
        assert (await (await c.post("/api/storage/remotes", headers=H, json={"name": "disk", "type": "local"})).json())["done"]
        st = await (await c.post("/api/storage/remotes", headers=H, json={
            "name": "minio", "type": "s3", "params": {"provider": "Minio", "access_key_id": "AK", "secret_access_key": "SK",
                                                      "endpoint": "http://x:9000"}})).json()
        assert st["done"]
        d = await (await c.get("/api/storage/remotes/minio", headers=H)).json()
        assert d["type"] == "s3" and d["options"]["provider"] == "Minio" and d["options"]["endpoint"] == "http://x:9000"
        assert d["secret_set"] == ["access_key_id", "secret_access_key"] and "secret_access_key" not in d["options"]
        r = await c.patch("/api/storage/remotes/minio", headers=H, json={"params": {"secret_access_key": "",
                                                                                   "endpoint": "http://y:9000"}})
        assert r.status == 200, await r.text()
        d = await (await c.get("/api/storage/remotes/minio", headers=H)).json()
        assert d["options"]["endpoint"] == "http://y:9000" and "secret_access_key" in d["secret_set"]   # kept
        await c.patch("/api/storage/remotes/minio", headers=H, json={"params": {}, "clear": ["endpoint"]})
        assert not (await (await c.get("/api/storage/remotes/minio", headers=H)).json())["options"].get("endpoint")
        assert (await c.get("/api/storage/remotes/nowhere", headers=H)).status == 404
        r = await c.post("/api/storage/remotes/minio/share", headers=H, json={})
        assert r.status == 400 and "no nodes" in (await r.json())["error"]
        assert (await (await c.get("/api/storage", headers=H)).json())["nodes"] == 0
        provs = await (await c.get("/api/storage/providers", headers=H)).json()
        s3 = next(p for p in provs if p["name"] == "s3")
        assert s3["kind"].startswith("Object storage") and s3["popular"] == 1
        assert next(o for o in s3["options"] if o["name"] == "region")["provider"] == "AWS"
        assert [p["name"] for p in provs].index("drive") < [p["name"] for p in provs].index("s3") < \
            [p["name"] for p in provs].index("crypt")
        t = await (await c.post("/api/storage/remotes/disk/test?room=1", headers=H)).json()
        assert t["ok"] and t["about"]["free"] > 0
        # picking the folder to watch
        rf = await (await c.get("/api/watch/remote-folder", headers=H, params={"path": f"disk:{cloud}"})).json()
        assert rf["folders"][0]["name"] == "Calls" and rf["recordings"] == 0 and rf["other"] == 1
        rf = await (await c.get("/api/watch/remote-folder", headers=H, params={"path": f"disk:{cloud}/Calls"})).json()
        assert rf["recordings"] == 2 and rf["examples"]
        assert (await c.get("/api/watch/remote-folder", headers=H, params={"path": "nowhere:x"})).status == 400
        # a remote folder with rules of its own
        r = await c.post("/api/watch", headers=H, json={"path": f"disk:{cloud}", "start": False, "options": {
            "only": "Calls/**\n", "min_size": "1k", "poll_minutes": 2, "upload_outputs": False}})
        assert r.status == 200, await r.text()
        w = await (await c.get("/api/watch", headers=H)).json()
        f = next(x for x in w["folders"] if x["path"] == f"disk:{cloud}")
        assert f["kind"] == "remote" and f["options"] == {"only": ["Calls/**"], "min_size": "1k", "poll_minutes": 2.0,
                                                          "upload_outputs": False}
        bad = await c.patch(f"/api/watch/{f['id']}", headers=H, json={"options": {"min_size": "huge"}})
        assert bad.status == 400 and "size" in (await bad.json())["error"]
        bad = await c.patch(f"/api/watch/{f['id']}", headers=H, json={"options": {"send_to": "abc"}})
        assert bad.status == 400 and "remote" in (await bad.json())["error"]
        # would it be taken? and why not
        t = await (await c.post("/api/watch/filters/test", headers=H, json={"path": f"disk:{cloud}/Calls/@eaDir/x.m4a"})).json()
        assert not t["taken"] and t["reason"] == "ignored" and t["pattern"] == "@eaDir/" and t["folder"] == f"disk:{cloud}"
        t = await (await c.post("/api/watch/filters/test", headers=H, json={"path": f"disk:{cloud}/Calls/a.m4a",
                                                                            "size": "5k"})).json()
        assert t["taken"] and t["relative"] == "Calls/a.m4a"
        t = await (await c.post("/api/watch/filters/test", headers=H, json={"path": f"disk:{cloud}/Other/a.m4a"})).json()
        assert t["reason"] == "only"
        t = await (await c.post("/api/watch/filters/test", headers=H, json={"path": "~/Library/x/a.m4a"})).json()
        assert not t["taken"]
        # the global rules
        g = await (await c.get("/api/watch/filters", headers=H)).json()
        assert [p["id"] for p in g["presets"]] == ["system", "nas", "partial", "sync"]
        assert g["settings"]["watch_ignore_presets"] == ["system", "nas", "partial", "sync"] and "@eaDir/" in g["presets"][1]["patterns"]
        r = await c.post("/api/settings", headers=H, json={"watch_ignore_presets": ["system"], "remote_poll_minutes": 15})
        assert r.status == 200, await r.text()
        g = await (await c.get("/api/watch/filters", headers=H)).json()
        assert g["settings"]["watch_ignore_presets"] == ["system"] and g["settings"]["remote_poll_minutes"] == 15
        t = await (await c.post("/api/watch/filters/test", headers=H, json={"path": f"disk:{cloud}/Calls/@eaDir/x.m4a"})).json()
        assert t["taken"]                                                    # the NAS list is off now
        assert (await c.post("/api/settings", headers=H, json={"watch_ignore_presets": ["bogus"]})).status == 400
    run_web(settings(), go)


def test_sharing_a_remote_with_other_nodes(rclone, tmp_path, monkeypatch):
    """What another node gets (the remote and the ones it's built on, secrets as rclone keeps them), and how it takes
    them: made, already the same, or another of that name kept (unless replaced); a folder on this computer isn't."""
    ST = rclone
    here = settings(rclone_config=str(tmp_path / "here.conf"))
    there = settings(rclone_config=str(tmp_path / "there.conf"))
    assert ST.create(here, "minio", "s3", {"provider": "Minio", "access_key_id": "AK", "secret_access_key": "SK",
                                          "endpoint": "http://x:9000"})["done"]
    assert ST.create(here, "safe", "crypt", {"remote": "minio:bucket/safe", "password": "pw"})["done"]
    assert ST.create(here, "disk", "local", {})["done"]
    sections = ST.export_remote(here, "safe")
    assert [x["name"] for x in sections] == ["safe", "minio"] and sections[0]["options"]["password"] == "obscured:pw"
    with pytest.raises(ValueError):
        ST.export_remote(here, "disk")
    assert ST.import_remotes(there, sections) == {"minio": "made", "safe": "made"}
    got = {r["name"]: r for r in ST.remotes(there)}
    assert got["safe"]["options"]["remote"] == "minio:bucket/safe" and got["minio"]["options"]["endpoint"] == "http://x:9000"
    dump = json.loads((tmp_path / "there.conf").read_text())
    assert dump["safe"]["password"] == "obscured:pw" and dump["minio"]["secret_access_key"] == "SK"   # as kept here
    assert ST.import_remotes(there, sections) == {"minio": "same", "safe": "same"}
    ST.update(there, "minio", {"endpoint": "http://other:9000"})
    assert ST.import_remotes(there, sections)["minio"] == "different"
    assert ST.import_remotes(there, sections, replace=True)["minio"] == "made"
    for bad in ([{"name": "d", "type": "local", "options": {}}],
                [{"name": "a", "type": "crypt", "options": {"remote": "/etc", "password": "x"}}]):
        with pytest.raises(ValueError):
            ST.import_remotes(there, bad)
