"""Encrypted backups (pytts/backup.py, its API and command): the key and its two locks, what's kept, the schedule,
backing up to a folder and to a remote (a fake rclone over the local disk) - nothing readable there, only what
changed sent - checking, and putting one back, on this computer and on another."""

import asyncio
import json
import sqlite3
import time
from datetime import datetime
from pathlib import Path

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_storage import rclone  # noqa: F401  (fixture)
from test_web import demo, settings  # noqa: F401  (fixtures)
from pytts import backup as BK

pytestmark = pytest.mark.skipif(bool(BK.ready()), reason="needs cryptography")


def test_the_key_and_its_two_locks(tmp_path):
    k = BK.Keys(b"k" * 32, "id1")
    blob = k.seal(b"hello" * 1000, "abc")
    assert b"hello" not in blob and k.open(blob, "abc") == b"hello" * 1000
    with pytest.raises(BK.BackupError):
        k.open(blob, "another name")  # a piece moved under another name doesn't open
    assert k.name(b"x") == BK.Keys(b"k" * 32, "id1").name(b"x") != BK.Keys(b"j" * 32, "id2").name(b"x")
    text, raw = BK.new_recovery()
    assert len(text) == 39 and text.count("-") == 7
    assert BK.recovery_bytes(text.lower().replace("-", " ")) == raw
    doc = BK.key_doc(b"m" * 32, "id9", "correct horse", raw)
    assert BK.unlock(doc, passphrase="correct horse").master == b"m" * 32
    assert BK.unlock(doc, recovery=text).master == b"m" * 32
    with pytest.raises(BK.BackupError, match="passphrase doesn't open"):
        BK.unlock(doc, passphrase="wrong horse")
    with pytest.raises(BK.BackupError, match="recovery key doesn't open"):
        BK.unlock(doc, recovery=BK.new_recovery()[0])
    with pytest.raises(BK.BackupError, match="32 letters"):
        BK.recovery_bytes("ABCD")


def test_what_is_kept():
    names = [datetime(2026, m, d, h).strftime("%Y%m%dT%H%M%SZ")
             for m, d, h in [(11, 30, 9), (11, 30, 3), (11, 29, 3), (11, 28, 3), (11, 20, 3), (10, 15, 3), (9, 1, 3)]]
    keep = BK.kept(names, {"last": 1, "daily": 2, "weekly": 0, "monthly": 3})
    # the newest; the newest of the last two days; the newest of the last three months
    assert keep == {"20261130T090000Z", "20261129T030000Z", "20261015T030000Z", "20260901T030000Z"}
    assert BK.kept(names, {"last": 0, "daily": 0, "weekly": 0, "monthly": 0}) == {"20261130T090000Z"}
    weekly = BK.kept(names, {"last": 0, "daily": 0, "weekly": 2, "monthly": 0})
    assert weekly == {"20261130T090000Z", "20261129T030000Z"}  # (Mon 30 Nov; Sun 29 Nov ends the week before)


def test_when_the_next_one_is():
    noon = datetime(2026, 11, 30, 12, 0).timestamp()  # a Monday
    daily = BK.clean_destination({"target": "/b", "schedule": {"kind": "daily", "at": "02:30"}})
    assert BK.next_at(daily, None, noon) <= noon  # never backed up: now
    last = {"at": datetime(2026, 11, 30, 2, 31).timestamp()}
    assert datetime.fromtimestamp(BK.next_at(daily, last, noon)) == datetime(2026, 12, 1, 2, 30)
    weekly = BK.clean_destination({"target": "/b", "schedule": {"kind": "weekly", "day": 6, "at": "03:00"}})
    assert datetime.fromtimestamp(BK.next_at(weekly, last, noon)) == datetime(2026, 12, 6, 3, 0)
    hours = BK.clean_destination({"target": "/b", "schedule": {"kind": "hours", "hours": 6}})
    assert BK.next_at(hours, last, noon) == last["at"] + 6 * 3600
    assert BK.next_at(BK.clean_destination({"target": "/b", "schedule": {"kind": "manual"}}), last, noon) is None
    with pytest.raises(BK.BackupError):
        BK.clean_destination({"target": "/b", "schedule": {"kind": "sometimes"}})
    with pytest.raises(BK.BackupError):
        BK.clean_destination({"target": ""})
    assert BK.clean_destination({"target": "/b", "contents": {"recordings": True, "x": True}})["contents"] == ["recordings"]


def _everything_there(root: Path) -> bytes:
    return b"".join(p.read_bytes() for p in sorted(root.rglob("*")) if p.is_file())


def _transcript_text(db: str) -> str:
    con = sqlite3.connect(db)
    try:
        return con.execute("SELECT text FROM segments WHERE length(text) > 30 LIMIT 1").fetchone()[0]
    finally:
        con.close()


def _backup_and_restore(cfg, where: str, there: Path, tmp_path: Path):
    """A backup there, a second with nothing new, one after a recording changed; a check; a damaged piece found
    and sent again; recordings put back into a folder; this computer's catalogue put back with a new key."""
    recovery = BK.set_passphrase("correct horse battery")["recovery_key"]
    dest = BK.clean_destination({"name": "Drive", "target": where, "schedule": {"kind": "manual"},
                                 "keep": {"last": 2, "daily": 0, "weekly": 0, "monthly": 0}})
    BK.save_destinations([dest])
    first = BK.take(cfg, dest)
    assert first["taken"] and first["counts"]["catalogue"] >= 1 and first["counts"]["settings"] >= 1
    assert first["counts"]["recordings"] >= 3 and first["sent"] > 0
    words = _transcript_text(cfg.db).encode()
    assert words not in _everything_there(there)  # nothing readable there
    assert (there / BK.machine() / "keys.json").is_file()
    second = BK.take(cfg, dest)
    assert second["sent"] == 0 and second["name"] != first["name"]  # nothing new: nothing sent
    con = sqlite3.connect(cfg.db)
    media = sorted(Path(r[0]) for r in con.execute("SELECT path FROM media") if Path(r[0]).is_file())
    con.close()
    media[0].write_bytes(media[0].read_bytes() + b"\0" * 5000)
    third = BK.take(cfg, dest)
    assert 0 < third["sent"] < first["sent"]
    assert len(BK.snapshots(cfg, where)) == 2  # kept: the last two
    ok = BK.verify(cfg, dest, None)
    assert ok["ok"] and ok["checked"] == ok["pieces"]
    # a damaged piece of the newest backup (the one a check reads): found, and sent again by the next backup
    newest = BK.manifest(cfg, where, BK.snapshots(cfg, where)[0], BK.local_keys())
    needed = sorted({h for f in newest["files"] for h in f["chunks"]})
    (there / BK.machine() / "chunks" / BK._piece(needed[0])).write_bytes(b"broken")
    with pytest.raises(BK.BackupError, match="damaged"):
        BK.verify(cfg, dest, None)
    BK.take(cfg, dest)
    assert BK.verify(cfg, dest, None)["ok"]
    # recordings put back into a folder of their own
    keys = BK.open_place(cfg, where)
    out = tmp_path / "back"
    r = BK.restore(cfg, where, keys, what=["recordings"], to=str(out))
    assert r["files"] >= 3 and not r["pending"]
    for m in media:
        assert (out / m.relative_to("/")).read_bytes() == m.read_bytes()
    assert BK.restore(cfg, where, keys, what=["recordings"], to=str(out))["files"] == 0  # there already
    return dest, words, recovery


def test_backup_to_a_folder_and_restore_on_another_computer(demo, tmp_path):  # noqa: F811
    cfg = settings()
    there = tmp_path / "usb"
    dest, words, recovery = _backup_and_restore(cfg, str(there), there, tmp_path)
    # the passphrase changed: the places get it with the next backup; the old one no longer opens them
    BK.set_passphrase("a new passphrase", old="correct horse battery")
    BK.take(cfg, dest)
    doc = json.loads((there / BK.machine() / "keys.json").read_text())
    assert BK.unlock(doc, passphrase="a new passphrase")
    with pytest.raises(BK.BackupError):
        BK.unlock(doc, passphrase="correct horse battery")
    # another computer (no key kept, the catalogue gone): opened with the passphrase, put back
    BK.key_file().unlink()
    db = Path(cfg.db)
    before = sqlite3.connect(str(db)).execute("SELECT COUNT(*) FROM segments").fetchone()[0]
    db.unlink()
    with pytest.raises(BK.BackupError, match="needed"):
        BK.open_place(cfg, str(there))
    assert BK.open_place(cfg, str(there), recovery=recovery).key_id == doc["key_id"]  # the recovery key too
    keys = BK.open_place(cfg, str(there), passphrase="a new passphrase")
    r = BK.restore(cfg, str(there), keys, what=["catalogue", "settings"])
    assert r["pending"] and BK.pending()["backup"] == r["restored"]
    put = BK.apply_pending(cfg)
    assert put and BK.pending() is None
    assert sqlite3.connect(str(db)).execute("SELECT COUNT(*) FROM segments").fetchone()[0] == before
    assert words.decode() in [r[0] for r in sqlite3.connect(str(db)).execute("SELECT text FROM segments")]


def test_backup_to_a_remote(rclone, demo, tmp_path):  # noqa: F811
    ST = rclone
    ST.create(settings(), "disk", "local", {})
    cfg = settings()
    cloud = tmp_path / "cloud"
    cloud.mkdir()
    _backup_and_restore(cfg, f"disk:{cloud}/pytts", cloud / "pytts", tmp_path)
    assert [m["machine"] for m in BK.machines(cfg, f"disk:{cloud}/pytts")] == [BK.machine()]


def test_a_place_with_another_key_is_refused(demo, tmp_path):  # noqa: F811
    cfg = settings()
    there = tmp_path / "shared"
    BK.set_passphrase("first passphrase")
    dest = BK.clean_destination({"target": str(there), "schedule": {"kind": "manual"}})
    BK.take(cfg, dest)
    BK.key_file().unlink()
    BK.set_passphrase("second passphrase")  # a new key
    with pytest.raises(BK.BackupError, match="another key"):
        BK.take(cfg, dest)


def test_the_api_and_the_scheduler(demo, tmp_path):  # noqa: F811
    from aiohttp.test_utils import TestClient, TestServer
    from pytts.web.server import Server

    async def go():
        srv = Server(settings(), access_token="tok")
        c = TestClient(TestServer(srv.app, host="127.0.0.1"))
        await c.start_server()
        H = {"Authorization": "Bearer tok", "X-Pytts": "1"}
        try:
            st = await (await c.get("/api/backups", headers=H)).json()
            assert st["key"]["set"] is False and st["destinations"] == [] and st["ready"] == ""
            r = await c.post("/api/backups/places", headers=H, json={"target": str(tmp_path / "b")})
            assert r.status == 400 and "passphrase first" in (await r.json())["error"]
            assert (await c.post("/api/backups/passphrase", headers=H, json={"passphrase": "short"})).status == 400
            r = await (await c.post("/api/backups/passphrase", headers=H, json={"passphrase": "long enough"})).json()
            assert r["new"] and r["recovery_key"].count("-") == 7
            r = await (await c.post("/api/backups/passphrase", headers=H,
                                    json={"passphrase": "even longer", "old": "nope nope"})).json()
            assert "doesn't open" in r["error"]
            r = await c.post("/api/backups/places", headers=H, json={
                "name": "USB", "target": str(tmp_path / "b"), "contents": ["catalogue", "settings"],
                "schedule": {"kind": "hours", "hours": 6}})
            assert r.status == 201
            pid = (await r.json())["place"]["id"]
            assert (await c.post("/api/backups/places", headers=H, json={"target": str(tmp_path / "b")})).status == 400
            r = await (await c.patch(f"/api/backups/places/{pid}", headers=H, json={"keep": {"last": 3}})).json()
            assert r["place"]["keep"]["last"] == 3 and r["place"]["keep"]["daily"] == 7
            # the scheduler: a place that never backed up is due
            assert BK.due(BK.destination(pid))
            job = (await (await c.post(f"/api/backups/places/{pid}/now", headers=H)).json())["job"]
            for _ in range(200):
                j = await (await c.get(f"/api/jobs/{job}", headers=H)).json()
                if j["status"] != "running":
                    break
                await asyncio.sleep(0.05)
            assert j["status"] == "done", j
            st = await (await c.get("/api/backups", headers=H)).json()
            d = st["destinations"][0]
            assert d["last"]["files"] >= 2 and d["next"] > time.time() and not BK.due(BK.destination(pid))
            notes = (await (await c.get("/api/notifications", headers=H)).json())["items"]
            assert not notes  # (a backup made: off unless you turn it on)
            r = await (await c.post("/api/backups/browse", headers=H, json={"target": str(tmp_path / "b")})).json()
            assert r["machines"][0]["machine"] == r["this"] and r["machines"][0]["count"] == 1
            r = await (await c.post("/api/backups/browse", headers=H, json={"target": str(tmp_path / "b"),
                                                                            "machine": BK.machine()})).json()
            assert r["backups"][0]["counts"]["catalogue"] >= 1
            r = await (await c.post("/api/backups/restore", headers=H, json={
                "target": str(tmp_path / "b"), "what": ["catalogue"]})).json()
            for _ in range(200):
                j = await (await c.get(f"/api/jobs/{r['job']}", headers=H)).json()
                if j["status"] != "running":
                    break
                await asyncio.sleep(0.05)
            assert j["status"] == "done" and j["result"]["pending"], j
            assert (await (await c.get("/api/backups", headers=H)).json())["pending"]["backup"]
            # a failing place: told (backup_failed: in the app and pop-ups by default)
            r = await c.post("/api/backups/places", headers=H, json={"target": "nowhere:x"})
            assert r.status == 400
            assert (await c.delete(f"/api/backups/places/{pid}", headers=H)).status == 200
            assert (await (await c.get("/api/backups", headers=H)).json())["destinations"] == []
        finally:
            await c.close()
    asyncio.run(go())


def test_the_command(demo, tmp_path, monkeypatch, capsys):  # noqa: F811
    from pytts import commands
    answers = iter(["my passphrase", "my passphrase"])
    monkeypatch.setattr("getpass.getpass", lambda prompt="": next(answers))
    assert commands.backup_cmd(["passphrase"]) == 0
    out = capsys.readouterr().out
    assert "recovery key" in out and out.count("-") >= 7
    assert commands.backup_cmd(["add", str(tmp_path / "usb"), "--name", "USB", "--manual",
                                "--contents", "catalogue,settings", "--keep", "last=3"]) == 0
    assert commands.backup_cmd(["now"]) == 0
    assert "USB: backup" in capsys.readouterr().out
    assert commands.backup_cmd(["status"]) == 0
    out = capsys.readouterr().out
    assert "USB" in out and "catalogue, settings" in out and "when you say" in out
    assert commands.backup_cmd(["list", "USB"]) == 0
    assert "MB" in capsys.readouterr().out
    assert commands.backup_cmd(["check", "USB", "--full"]) == 0
    assert "fine" in capsys.readouterr().out
    assert commands.backup_cmd(["now", "nope"]) == 1
    assert "no backup place" in capsys.readouterr().err
    # restored here: nothing has the catalogue open, so it goes in place at once
    assert commands.backup_cmd(["restore", "USB", "--what", "catalogue"]) == 0
    assert "in place" in capsys.readouterr().out and BK.pending() is None
