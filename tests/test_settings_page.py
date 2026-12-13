"""The settings page: every setting described (label, section, help, type), as set (auto stays auto) with what
pytts made of it, where it's set (the environment wins), saves that are checked before anything is written, and
config.yml edited in place (comments kept, block lists replaced whole)."""

import pytest
import yaml

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings  # noqa: F401  (fixtures)


def test_every_setting_is_on_the_page(demo, monkeypatch):
    import pytts.settings as S
    monkeypatch.setenv("PYTTS_WORKERS", "5")

    async def go(c, H):
        d = await (await c.get("/api/settings", headers=H)).json()
        keys = [x["key"] for x in d["schema"]]
        assert sorted(keys) == sorted(S.FIELDS) and len(keys) == len(set(keys))
        assert all(x["label"] and x["help"] and x["group"] in d["groups"] for x in d["schema"])
        groups = [x["group"] for x in d["schema"]]
        assert groups == sorted(groups, key=d["groups"].index)  # in section order
        by = {x["key"]: x for x in d["schema"]}
        assert by["device"]["choices"] == ["auto", "cuda", "mps", "cpu"] and by["web_port"]["restart"]
        assert by["repair_tools"]["type"] == "items" and by["outputs"]["type"] == "list" and by["ai_api_key"]["secret"]
        assert d["settings"]["device"] == "auto" and d["now"]["device"] in ("cpu", "cuda", "mps")  # as set, and used
        assert d["settings"]["workers"] == 5 and d["source"]["workers"] == "env:PYTTS_WORKERS"
        assert "ai_api_key" not in d["source"] or d["source"]["ai_api_key"] != "config"
    run_web(settings(), go)


def test_saves_are_checked_and_edit_in_place(demo):
    import pytts.settings as S
    S.CONFIG_FILE.write_text("# mine\noutputs:\n  - txt\n  - srt\nwatch_settle: 60   # be patient\n"
                             "iiif_base: https://a.example/x#frag\n")

    async def go(c, H):
        r = await c.post("/api/settings", headers=H, json={"diarize": "sometimes"})
        assert r.status == 400 and "diarize" in (await r.json())["error"]
        r = await c.post("/api/settings", headers=H, json={"workers": "many"})
        assert r.status == 400
        assert "sometimes" not in S.CONFIG_FILE.read_text()  # nothing written
        r = await c.post("/api/settings", headers=H, json={
            "outputs": ["txt", "json"], "watch_settle": 90, "web_port": 8800,
            "repair_tools": [{"name": "quark", "step": "restore", "command": "infer {in} {out}"}]})
        got = await r.json()
        assert r.status == 200 and got["restart"] == ["web_port"]
        text = S.CONFIG_FILE.read_text()
        assert text.startswith("# mine\n") and "  - srt" not in text and "watch_settle: 90  # be patient" in text
        assert "iiif_base: https://a.example/x#frag\n" in text  # a #fragment isn't a comment
        doc = yaml.safe_load(text)
        assert doc["outputs"] == ["txt", "json"] and doc["watch_settle"] == 90 and doc["web_port"] == 8800
        cfg = S.load({}, None)[0]
        assert cfg.repair_tools == [{"name": "quark", "step": "restore", "command": "infer {in} {out}"}]
        d = await (await c.get("/api/settings", headers=H)).json()
        assert d["settings"]["watch_settle"] == 90 and d["source"]["watch_settle"] == "config"
    run_web(settings(), go)


def test_repair_tools_read_as_a_list(monkeypatch):
    import pytts.settings as S
    monkeypatch.setenv("PYTTS_REPAIR_TOOLS", '[{"name": "q", "step": "restore", "command": "x {in} {out}"}]')
    assert S._coerce("repair_tools", S._env()["repair_tools"]) == [{"name": "q", "step": "restore", "command": "x {in} {out}"}]
    assert S._coerce("repair_tools", [{"name": "q"}]) == [{"name": "q"}]
    with pytest.raises(ValueError):
        S._coerce("repair_tools", "name: q")  # a mapping, not a list
