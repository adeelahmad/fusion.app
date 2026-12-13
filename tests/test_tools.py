"""2.12.1: finding ffmpeg when pytts starts with a short PATH (a Mac app opened from the Finder, launchd, cron):
the usual install folders, the ffmpeg_path setting, the login shell's PATH, and saying how to fix it when it's
nowhere (the API's 503, the re-process dialog before anything runs, System)."""

import os
import stat
from pathlib import Path

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings, sse  # noqa: F401  (fixtures)


def _program(folder: Path, name: str = "ffmpeg") -> Path:
    folder.mkdir(parents=True, exist_ok=True)
    p = folder / name
    p.write_text("#!/bin/sh\nexit 0\n")
    p.chmod(p.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    return p


@pytest.fixture
def short_path(tmp_path, monkeypatch):
    """PATH as a Finder-opened app has it (no ffmpeg), nothing in the usual folders, no login shell answer."""
    from pytts import tools
    empty = tmp_path / "empty"
    empty.mkdir()
    monkeypatch.setenv("PATH", str(empty))
    monkeypatch.setattr(tools, "usual_dirs", lambda: [])
    monkeypatch.setattr(tools, "_shell", [])
    monkeypatch.setattr(tools, "_set", {})
    return tmp_path


def test_usual_folders_go_on_path_after_whats_there(short_path, monkeypatch):
    from pytts import tools
    brew = short_path / "opt" / "homebrew" / "bin"
    ff = _program(brew)
    monkeypatch.setattr(tools, "usual_dirs", lambda: [str(brew), str(short_path / "missing")])
    assert tools.locate("ffmpeg") == (str(ff), "usual folder")
    assert os.environ["PATH"].split(os.pathsep) == [str(short_path / "empty"), str(brew)]  # appended, once
    assert tools.fix_path() == [] and tools.locate("ffmpeg") == (str(ff), "PATH")


def test_the_setting_wins_and_a_wrong_one_says_why(short_path):
    from pytts import tools
    own = _program(short_path / "own")
    tools.configure(ffmpeg=str(own))
    assert tools.locate("ffmpeg") == (str(own), "setting")
    tools.configure(ffmpeg=str(own.parent))  # its folder will do
    assert tools.find("ffmpeg") == str(own)
    tools.configure(ffmpeg=str(short_path / "nowhere" / "ffmpeg"))
    path, why = tools.locate("ffmpeg")
    assert path is None and "isn't a program pytts can run" in why
    os.environ["PATH"] += os.pathsep + str(own.parent)  # ...and the search still runs
    assert tools.locate("ffmpeg") == (str(own), "PATH")


def test_the_login_shells_path_is_asked_once_and_joins_path(short_path, monkeypatch):
    from pytts import tools
    brew = short_path / "brew"
    ff = _program(brew)
    shell = _program(short_path / "sh", "fakesh")  # prints noise, then the marked PATH, whatever it's asked
    shell.write_text(f"#!/bin/sh\necho 'Last login: today'\nprintf '{tools.MARK}{brew}:/usr/bin{tools.MARK}'\n")
    monkeypatch.setenv("SHELL", str(shell))
    tools.forget()
    assert tools.shell_path() == [str(brew), "/usr/bin"]
    assert tools.locate("ffmpeg") == (str(ff), "login shell")
    assert str(brew) in os.environ["PATH"].split(os.pathsep)  # so what pytts starts finds it too
    shell.write_text("#!/bin/sh\nexit 1\n")
    assert tools.shell_path() == [str(brew), "/usr/bin"]  # asked once
    tools.forget()
    assert tools.shell_path() == []


def test_need_ffmpeg_says_how_to_fix_it(short_path, monkeypatch):
    from pytts import audio as A
    monkeypatch.setattr(A, "_imageio_ffmpeg", lambda: None)
    assert A.ffmpeg_exe() is None
    with pytest.raises(A.ToolMissing, match="brew install ffmpeg"):
        A.need_ffmpeg()
    rep = A.tool_report()
    assert rep["ffmpeg"]["path"] is None and "Settings > Audio > ffmpeg" in rep["ffmpeg"]["missing"]
    probe = _program(short_path / "tools", "ffprobe")
    ff = _program(short_path / "tools")
    from pytts import tools
    tools.configure(ffmpeg=str(ff))
    assert A.need_ffmpeg() == str(ff) and A.ffprobe_exe() == str(probe)  # the ffprobe beside a set ffmpeg
    assert A.tool_report()["ffmpeg"]["how"] == "setting"


def test_the_setting_reaches_the_finder(tmp_path, monkeypatch):
    from pytts import tools
    monkeypatch.setattr(tools, "_set", {})
    own = _program(tmp_path / "bin")
    settings(ffmpeg_path=str(own))
    assert tools.from_setting("ffmpeg") == (str(own), "")
    settings()
    assert tools.from_setting("ffmpeg") == (None, "")


def test_without_ffmpeg_the_api_says_so_before_doing_anything(demo, monkeypatch):
    from pytts import audio as A
    from pytts import tools
    missing = {"on": True}
    real = tools.locate
    monkeypatch.setattr(tools, "locate", lambda name: (None, "nowhere") if missing["on"] and name == "ffmpeg" else real(name))
    monkeypatch.setattr(A, "_imageio_ffmpeg", lambda: None)

    async def go(c, H):
        s = await (await c.get("/api/system", headers=H)).json()
        assert s["tools"]["ffmpeg"]["path"] is None and "brew install ffmpeg" in s["tools"]["ffmpeg"]["missing"]
        r = await c.post("/api/reprocess", headers=H, json={"ids": [1, 2], "actions": ["files", "waveforms"]})
        assert r.status == 503 and "brew install ffmpeg" in (await r.json())["error"]
        r = await c.get("/api/files/1/peaks", headers=H)  # anything else that reads audio says the same
        assert r.status in (503, 404) or "error" not in await r.json()
        missing["on"] = False
        found = await (await c.post("/api/tools/find", headers=H, json={})).json()
        assert found["ffmpeg"]["path"]
        r = await c.post("/api/reprocess", headers=H, json={"ids": [1, 2], "actions": ["waveforms"]})
        out = (await sse(c, H, (await r.json())["job"]))[-1]["job"]["result"]
        assert out["waveforms"]["waveforms"] == 2
    run_web(settings(), go)


def test_only_stale_is_about_the_files(demo):
    async def go(c, H):
        r = await c.post("/api/reprocess", headers=H, json={"ids": [1], "actions": ["files"]})
        await sse(c, H, (await r.json())["job"])  # 1's files are current now; 2's aren't
        r = await c.post("/api/reprocess", headers=H, json={"ids": [1, 2], "actions": ["files", "waveforms"],
                                                            "only_stale": True})
        evs = await sse(c, H, (await r.json())["job"])
        out = evs[-1]["job"]["result"]
        assert out["count"] == 2 and out["files"]["rewritten"] == 1 and out["waveforms"]["waveforms"] == 2
    run_web(settings(), go)
