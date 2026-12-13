"""The API's file socket: where it goes (auto: beside the catalogue), only its user can open it, a stale one is
replaced and a live one refused, and the web app forwards through it as it does over TCP."""

import asyncio
import os
import socket
import stat
import sys

import pytest

from test_web import demo, settings  # noqa: F401  (fixtures)

pytest.importorskip("aiohttp")
posix = pytest.mark.skipif(sys.platform == "win32", reason="file sockets are POSIX; Windows uses a named pipe")


def test_where_the_socket_goes(tmp_path):
    from pytts.web.server import socket_path, socket_url
    cfg = settings(db=str(tmp_path / "cat" / "catalog.db"))
    assert socket_path(cfg) == "" and socket_url(cfg) == ""
    cfg.api_socket = "off"
    assert socket_path(cfg) == ""
    cfg.api_socket = "auto"
    if sys.platform == "win32":
        assert socket_path(cfg).startswith("\\\\.\\pipe\\pytts-api") and socket_url(cfg).startswith("pipe:")
    else:
        assert socket_path(cfg) == str(tmp_path / "cat" / "api.sock")
        assert socket_url(cfg) == "unix:" + str(tmp_path / "cat" / "api.sock")
    cfg.api_socket = "~/x/api.sock"
    assert socket_path(cfg) == os.path.expanduser("~/x/api.sock")


@posix
def test_only_its_user_can_open_it_and_a_live_one_is_not_taken(tmp_path):
    from pytts.web.server import _unix_socket
    where = str(tmp_path / "api.sock")
    stale = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    stale.bind(where)
    stale.close()  # left behind by an API that was killed: nobody answers on it
    live = _unix_socket(where)
    try:
        assert stat.S_IMODE(os.stat(where).st_mode) == 0o600
        with pytest.raises(OSError) as e:
            _unix_socket(where)
        assert "in use" in str(e.value) and os.path.exists(where)  # the live one is left alone
    finally:
        live.close()
        os.unlink(where)
    note = tmp_path / "notes.txt"
    note.write_text("mine")
    with pytest.raises(OSError) as e:
        _unix_socket(str(note))  # a path typed by mistake: never deleted
    assert "isn't a socket" in str(e.value) and note.read_text() == "mine"


@posix
def test_the_web_app_forwards_through_the_socket(demo, tmp_path):
    from aiohttp import web
    from aiohttp.test_utils import TestClient, TestServer
    from pytts import webapp
    from pytts.web.server import Server, _unix_socket
    where = str(tmp_path / "api.sock")

    async def go():
        runner = web.AppRunner(Server(settings(), access_token="tok").app)
        await runner.setup()
        site = web.SockSite(runner, _unix_socket(where))
        await site.start()
        ui = webapp.UI("unix:" + where, "127.0.0.1")
        c = TestClient(TestServer(ui.app, host="127.0.0.1"))
        await c.start_server()
        try:
            assert (await c.get("/api/info")).status == 401
            H = {"Authorization": "Bearer tok"}
            info = await (await c.get("/api/info", headers=H)).json()
            assert info["version"] and info["desktop"] is True and info["cpus"] >= 1
            r = await c.get("/media/2", headers={**H, "Range": "bytes=0-99"})
            assert r.status == 206 and len(await r.read()) == 100
            r = await c.post("/api/login", headers={"X-Pytts": "1"}, json={"token": "tok"})
            assert r.status == 200 and "pytts_token" in r.headers.get("Set-Cookie", "")
            info = await (await c.get("/api/info", headers={"Cookie": "pytts_token=tok"})).json()
            assert info["desktop"] is False  # a browser (its cookie), not the desktop app
        finally:
            await c.close()
            await runner.cleanup()
        down = webapp.UI("unix:" + where, "127.0.0.1")  # nothing listening there any more
        c = TestClient(TestServer(down.app, host="127.0.0.1"))
        await c.start_server()
        try:
            r = await c.get("/api/info")
            assert r.status == 502 and where in (await r.json())["error"]
        finally:
            await c.close()
    asyncio.run(go())
