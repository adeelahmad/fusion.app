"""Notifications (pytts/notify.py and its API): the settings and how they decide, grouping, pop-ups, the inbox, and
what the look at the catalogue turns into notifications."""

import asyncio
import json
import time
from datetime import datetime

import pytest

from test_web import demo, settings  # noqa: F401  (fixtures)
from pytts import notify as N


def test_settings_are_cleaned():
    s = N.clean({"kinds": {"failed": "popup", "nope": "both", "transcribed": "loud"},
                 "quiet": {"on": 1, "from": "7:05", "to": "25:00"}, "group_minutes": "999",
                 "collections": {"3": "off", "4": "sometimes"}, "folders": {"/a": "both", " ": "app"},
                 "voices": ["Hina", " Hina ", "", "Omar"], "low_disk_gb": "2.5"})
    assert s["kinds"]["failed"] == "popup" and s["kinds"]["transcribed"] == "app" and "nope" not in s["kinds"]
    assert s["quiet"] == {"on": True, "from": "07:05", "to": "07:00"} and s["group_minutes"] == 240
    assert s["collections"] == {"3": "off"} and s["folders"] == {"/a": "both"}
    assert s["voices"] == ["Hina", "Omar"] and s["low_disk_gb"] == 2.5
    assert N.clean("nonsense") == N.clean({})


def test_levels_for_collections_and_folders():
    s = N.clean({"kinds": {"transcribed": "app", "collection_new": "app"},
                 "folders": {"/Calls": "off", "/Calls/Clients": "both", "gdrive:Phone": "popup"},
                 "collections": {"7": "both"}})
    assert N.level_of(s, "transcribed", places=("/Calls/x.m4a",)) == "off"
    assert N.level_of(s, "transcribed", places=("/Calls/Clients/y.m4a",)) == "both"  # the closest folder
    assert N.level_of(s, "transcribed", places=("/CallsOther/z.m4a",)) == "app"
    assert N.level_of(s, "failed", places=(None, "gdrive:Phone/a.m4a")) == "popup"
    assert N.level_of(s, "collection_new", collection=7) == "both"
    assert N.level_of(s, "collection_new", collection=8) == "app"
    assert N.level_of(s, "run_done") == "off"  # its own default


def test_quiet_hours():
    s = N.clean({"quiet": {"on": True, "from": "22:00", "to": "07:00"}})
    at = lambda hm: datetime(2026, 11, 30, *map(int, hm.split(":")))  # noqa: E731
    assert N.quiet_now(s, at("23:30")) and N.quiet_now(s, at("06:59")) and not N.quiet_now(s, at("07:00"))
    assert not N.quiet_now(s, at("12:00"))
    day = N.clean({"quiet": {"on": True, "from": "09:00", "to": "17:00"}})
    assert N.quiet_now(day, at("09:00")) and not N.quiet_now(day, at("17:00"))
    assert not N.quiet_now(N.clean({"quiet": {"on": False}}), at("23:30"))


def test_channel_names():
    assert N.channel("Client meetings") == "client-meetings"
    assert N.channel("  شادی کی تیاری ") == "شادی-کی-تیاری"
    assert N.channel("a / b__c!!") == "a-b-c" and N.channel("!!!") == "collection"


def _render(word):
    return lambda n, d: (f"{n} {word}", N.names_text(d.get("names") or [], n), "/x")


def test_grouping_popups_reading_and_clearing(tmp_path):
    events = []
    n = N.Notifier(tmp_path, publish=events.append)
    n.save({"kinds": {"transcribed": "both", "failed": "popup", "run_done": "off"}})
    a = n.add("transcribed", "transcribed:/Calls", _render("done"), {"names": ["One"]})
    b = n.add("transcribed", "transcribed:/Calls", _render("done"), {"names": ["Two"]})
    assert a["id"] == b["id"] and b["count"] == 2 and b["title"] == "2 done" and b["body"] == "One and Two"
    assert events[0]["popup"] and not events[1]["popup"]  # grouped: popped up once
    assert n.add("run_done", "run:1", _render("runs")) is None  # off
    only = n.add("failed", "failed:/Calls", _render("failed"), {"names": ["X"]})
    assert not only["listed"] and only["read"]  # a pop-up only: not in the bell
    listing = n.listing()
    assert [i["id"] for i in listing["items"]] == [a["id"]] and listing["unread"] == 1
    pops = n.popups(0, desktop=True)
    assert [p["id"] for p in pops["items"]] == [a["id"], only["id"]] and n.desktop
    assert n.popups(pops["seq"])["items"] == []
    # grouped only within the window, and only while unread
    n.mark_read([a["id"]])
    c = n.add("transcribed", "transcribed:/Calls", _render("done"), {"names": ["Three"]})
    assert c["id"] != a["id"] and c["count"] == 1 and n.unread() == 1
    assert n.mark_read(everything=True) == 1 and n.unread() == 0
    assert n.dismiss(read=True) == 2 and n.listing()["items"] == []
    # quiet hours: in the bell, no pop-up
    n.save({"kinds": {"transcribed": "both"}, "quiet": {"on": True, "from": "00:00", "to": "00:00"}})
    q = n.add("transcribed", "transcribed:/Other", _render("done"), {"names": ["Four"]})
    assert q["listed"] and not q["popup"] and n.test()["popup"]  # (the test one pops up anyway)
    n.close()


def test_the_inbox(tmp_path):
    n = N.Notifier(tmp_path)
    N.post(tmp_path, "job", {"kind": "workflow", "title": "Summary of Lahore call", "status": "done"})
    N.post(tmp_path, "job", {"kind": "export", "title": "Export", "status": "done"})  # not AI work
    N.post(tmp_path, "job", {"kind": "ai_fix", "title": "Fix lines", "status": "failed", "error": "429 busy"})
    N.post(tmp_path, "backup_failed", {"title": "The backup to NAS failed", "body": "disk full", "link": "/system"})
    assert n.from_inbox() == 4 and n.from_inbox() == 0
    titles = {i["title"]: i for i in n.listing()["items"]}
    assert set(titles) == {"Summary of Lahore call: done", "Fix lines: failed", "The backup to NAS failed"}
    assert titles["Fix lines: failed"]["body"] == "429 busy" and titles["The backup to NAS failed"]["link"] == "/system"
    n.close()


def _serve(cfg, fn):
    from aiohttp.test_utils import TestClient, TestServer
    from pytts.web.server import Server

    async def go():
        srv = Server(cfg, access_token="tok")
        client = TestClient(TestServer(srv.app, host="127.0.0.1"))
        await client.start_server()
        try:
            return await fn(client, {"Authorization": "Bearer tok", "X-Pytts": "1"}, srv)
        finally:
            await client.close()
    return asyncio.run(go())


def test_what_the_look_finds(demo):  # noqa: F811
    async def go(c, H, srv):
        n, store = srv.notifier, srv.store
        n.save({"low_disk_gb": 0})  # (this machine's space isn't the test's)
        await n.look(store, srv.cfg)  # the first look: only what comes from now on
        assert n.listing()["items"] == []
        r = await (await c.put("/api/notifications/settings", headers=H, json={
            "kinds": {"transcribed": "app", "failed": "both", "run_done": "app", "collection_new": "app",
                      "voice": "app"}, "voices": ["Ali"], "group_minutes": 10})).json()
        assert r["voices"] == ["Ali"] and r["kinds"]["failed"] == "both" and len(r["kinds_info"]) == len(N.KINDS)
        assert (await c.put("/api/notifications/settings", headers=H, json={"kinds": {"failed": "loud"}})).status == 400
        # a run that transcribed two and failed one, and an edit long after an older run
        now = time.time()
        cur = await store.db.execute("INSERT INTO runs(started, finished, summary) VALUES (?, ?, ?)",
                                     (now - 60, now, json.dumps({"files": 3, "ok": 2, "failed": 1, "seconds": 60})))
        run = cur.lastrowid
        # (written after the last look, as a run writes them)
        await store.db.execute("UPDATE results SET run_id = ?, updated = ?, kind = 'ok' WHERE media_id IN (1, 2)",
                               (run, now + 1))
        await store.db.execute("UPDATE results SET run_id = ?, updated = ?, kind = 'failed', status = 'FAILED: bad "
                               "audio' WHERE media_id = 3", (run, now + 2))
        old = await store.db.execute("INSERT INTO runs(started, finished, summary) VALUES (?, ?, '{}')",
                                     (now - 9000, now - 8000))
        await store.db.execute("UPDATE results SET run_id = ?, updated = ? WHERE media_id = 4", (old.lastrowid, now + 3))
        await store.db.commit()
        await n.look(store, srv.cfg)
        items = (await (await c.get("/api/notifications", headers=H)).json())["items"]
        kinds = sorted(i["kind"] for i in items)
        assert kinds.count("transcribed") >= 1 and "failed" in kinds and "run_done" in kinds, items
        transcribed = sum(i["count"] for i in items if i["kind"] == "transcribed")
        assert transcribed == 2  # not the edited one of the old run
        failed = next(i for i in items if i["kind"] == "failed")
        assert "failed to transcribe" in failed["title"] and failed["body"] == "FAILED: bad audio" and failed["popup"]
        run_note = next(i for i in items if i["kind"] == "run_done")
        assert run_note["body"].startswith("2 transcribed, 1 failed")
        voices = [i for i in items if i["kind"] == "voice"]
        assert voices and all("Ali speaks" in v["title"] for v in voices)
        # new in a collection by its rules (not added by hand, not what it started with)
        cid = (await (await c.post("/api/collections", headers=H, json={"name": "Lahore calls",
                                                                          "text": "said contains lahore"})).json())["id"]
        await store.db.execute("UPDATE collections SET created = ?, updated = ? WHERE id = ?", (now - 3600, now - 3600, cid))
        await store.db.execute("UPDATE collection_members SET at = ? WHERE collection_id = ?", (time.time(), cid))
        await store.db.commit()
        await n.look(store, srv.cfg)
        items = (await (await c.get("/api/notifications", headers=H)).json())["items"]
        new = [i for i in items if i["kind"] == "collection_new"]
        assert len(new) == 1 and "#lahore-calls" in new[0]["title"] and new[0]["link"] == f"/collections/{cid}"
        # the collection's own setting, then read, cleared, the test one
        r = await (await c.put("/api/notifications/settings", headers=H, json={"collections": {str(cid): "off"}})).json()
        assert r["collections"] == {str(cid): "off"}
        r = await (await c.put("/api/notifications/settings", headers=H, json={"collections": {str(cid): None}})).json()
        assert r["collections"] == {}
        unread = (await (await c.get("/api/notifications", headers=H)).json())["unread"]
        assert unread == len(items)
        r = await (await c.post("/api/notifications/read", headers=H, json={"ids": [items[0]["id"]]})).json()
        assert r == {"read": 1, "unread": unread - 1}
        assert (await c.post("/api/notifications/read", headers=H, json={"ids": ["x"]})).status == 400
        r = await (await c.post("/api/notifications/read", headers=H, json={"all": True})).json()
        assert r["unread"] == 0
        r = await (await c.post("/api/notifications/dismiss", headers=H, json={"read": True})).json()
        assert r["dismissed"] == len(items)
        t = (await (await c.post("/api/notifications/test", headers=H)).json())["note"]
        assert t["popup"] and t["title"] == "Notifications work"
        pops = await (await c.get("/api/notifications/popups?after=0&desktop=1", headers=H)).json()
        assert t["id"] in [p["id"] for p in pops["items"]] and pops["seq"] >= t["seq"]
        assert (await (await c.get("/api/notifications", headers=H)).json())["desktop"] is True
    _serve(settings(), go)


def test_ai_work_of_the_server_is_told(demo, monkeypatch):  # noqa: F811
    async def go(c, H, srv):
        async def work(job):
            return {"ok": True}

        async def broken(job):
            raise ValueError("no model set")
        srv.new_job("workflow", "Summary of the budget meeting", work)
        srv.new_job("workflow", "Summary of the launch planning", broken)
        srv.new_job("export", "Export", work)
        await asyncio.sleep(0.3)
        items = (await (await c.get("/api/notifications", headers=H)).json())["items"]
        titles = sorted(i["title"] for i in items)
        assert titles == ["Summary of the budget meeting: done", "Summary of the launch planning: failed"], titles
        assert next(i for i in items if i["kind"] == "ai_failed")["body"].endswith("no model set")
    _serve(settings(), go)


@pytest.mark.parametrize("gb, told", [(0, False), (10 ** 6, True)])
def test_low_space(tmp_path, gb, told):
    n = N.Notifier(tmp_path)
    n.save({"low_disk_gb": gb})

    class Store:
        async def _all(self, sql, args=()):
            return []
    asyncio.run(n._disk(Store(), None, time.time()))
    items = n.listing()["items"]
    assert bool(items) == told
    if told:
        assert items[0]["kind"] == "low_disk" and "left" in items[0]["title"]
        asyncio.run(n._disk(Store(), None, time.time() + 700))
        assert len(n.listing()["items"]) == 1  # told once, until there's space again
    n.close()
