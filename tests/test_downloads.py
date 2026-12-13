"""Downloads saved by pytts for the desktop app: a link of the API fetched and saved under its own name (taken
names get (2), (3)...), bytes the page made saved under a safe name, only pytts links, only for the desktop app
(a browser downloads itself), and Show in Finder only for files saved here."""

import pytest

from test_web import demo, run_web, settings  # noqa: F401  (fixtures)

pytest.importorskip("aiohttp")


def test_names():
    from pytts.web.downloads_api import clean_name, name_from
    assert clean_name("../../etc/passwd") == "passwd"
    assert clean_name('a<b>:"c"|?*.txt') == "a_b___c____.txt"
    assert clean_name("") == "download" and clean_name("...", "x") == "x"
    assert name_from('attachment; filename="Launch planning.txt"') == "Launch planning.txt"
    assert name_from("attachment; filename*=UTF-8''Caf%C3%A9%20notes.md") == "Café notes.md"
    assert name_from("inline") is None


def test_saved_for_the_desktop_app(demo, tmp_path, monkeypatch):
    import pytts.web.downloads_api as D
    shown = []
    monkeypatch.setattr(D, "reveal", lambda p: shown.append(p))
    folder = tmp_path / "Downloads"

    async def go(c, H):
        r = await c.post("/api/downloads/save", headers=H, json={"url": "/api/files/2/export?format=txt"})
        one = await r.json()
        assert r.status == 200, one
        assert one["folder"] == str(folder) and one["name"].endswith(".txt") and one["bytes"] > 0
        assert (folder / one["name"]).read_bytes()[:one["bytes"]]
        two = await (await c.post("/api/downloads/save", headers=H, json={"url": "/api/files/2/export?format=txt"})).json()
        stem = one["name"][:-4]
        assert two["name"] == f"{stem} (2).txt"
        r = await c.post("/api/downloads/save?name=../../graph.png",
                         headers={**H, "Content-Type": "image/png"}, data=b"\x89PNG made here")
        made = await r.json()
        assert made["name"] == "graph.png" and (folder / "graph.png").read_bytes() == b"\x89PNG made here"
        assert not list(folder.glob("*.part"))
        for bad in ("https://example.com/x", "/api/downloads/save", "file:///etc/passwd"):
            r = await c.post("/api/downloads/save", headers=H, json={"url": bad})
            assert r.status == 400, bad
        r = await c.post("/api/downloads/save", headers=H, json={"url": "/api/files/99999/export?format=txt"})
        assert r.status == 400 and not (await r.json()).get("path")
        browser = {"Cookie": "pytts_token=tok", "X-Pytts": "1"}  # a browser: it downloads the file itself
        assert (await c.post("/api/downloads/save", headers=browser, json={"url": "/api/info"})).status == 403
        r = await c.post("/api/downloads/reveal", headers=H, json={"path": "/etc/passwd"})
        assert r.status == 404 and not shown
        r = await c.post("/api/downloads/reveal", headers=H, json={"path": made["path"]})
        assert r.status == 200 and [str(p) for p in shown] == [made["path"]]
    run_web(settings(downloads_dir=str(folder)), go)
