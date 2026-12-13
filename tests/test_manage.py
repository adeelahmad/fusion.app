"""The management commands end to end, as a user runs them: `pytts ai ...` against the stand-in
chat-completions server, `pytts watch` through the fake toolchain, and `pytts update` on a copy of
the project."""

import json
import os
import shutil
import subprocess
import time
import zipfile
from pathlib import Path

import pytest

from conftest import PROJECT, PY, SPEECH, TESTS, media_set


# --------------------------------------------------------------------------- ai
@pytest.fixture
def demo_home(tmp_path):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "OPENAI_"))}
    env.update(PYTTS_HOME=str(tmp_path / "home"), PYTTS_TEST_SPEECH=str(SPEECH), PYTTS_NO_INSTALL="1",
               PYTHONPATH=str(PROJECT))
    r = subprocess.run([PY, str(TESTS / "demo_catalog.py"), str(tmp_path)], env=env, capture_output=True, text=True)
    assert r.returncode == 0, r.stderr
    return tmp_path, env


def ai_cli(env, llm, *args, timeout=120):
    env = dict(env, PYTTS_AI_PROVIDER="custom", PYTTS_AI_BASE_URL=llm.url, PYTTS_AI_MODEL="fake-1")
    return subprocess.run([PY, "-m", "pytts", "ai", *map(str, args)], env=env, capture_output=True, text=True,
                          timeout=timeout, cwd=env["PYTTS_HOME"])


def test_ai_commands(demo_home):
    from fake_llm import FakeLLM
    work, env = demo_home
    llm = FakeLLM()
    try:
        r = ai_cli(env, llm, "status")
        assert r.returncode == 0 and "fake-1 via custom" in r.stdout and "ready" in r.stdout
        r = ai_cli(env, llm, "test")
        assert r.returncode == 0 and "ready" in r.stdout.lower(), r.stderr
        out = work / "summary.md"
        r = ai_cli(env, llm, "summary", "#1", "--out", out)
        assert r.returncode == 0, r.stderr
        assert out.read_text().strip() and "model call" in r.stderr
        docs = json.loads(ai_cli(env, llm, "docs", "#1", "--json").stdout)
        assert sum(d["workflow"] == "summary" for d in docs) == 2  # the demo's note + this one
        newest = max(docs, key=lambda d: d["id"])
        assert ai_cli(env, llm, "doc", newest["id"]).stdout.strip() == out.read_text().strip()
        # your own prompt, on a file given by path
        r = ai_cli(env, llm, "run", "List every amount of money mentioned", work / "media" / "2024-04-15 Budget meeting.wav",
                   "--no-save")
        assert r.returncode == 0 and "Transcript:" in json.dumps(llm.requests[-1]["body"])
        r = ai_cli(env, llm, "chat", "#2", "-m", "budget?", "-m", "and the car?")
        assert r.returncode == 0 and "ANSWER to: budget?" in r.stdout and "ANSWER to: and the car?" in r.stdout
        report = work / "report.md"
        r = ai_cli(env, llm, "ask", "When did they talk about the launch party card?", "--max-tools", "4", "--report", report)
        assert r.returncode == 0, r.stderr
        assert r.stdout.startswith("It came up in [#") and "sources: #" in r.stdout
        assert "search_transcripts" in r.stderr and "2 tool calls" in r.stderr
        assert report.read_text().startswith("# Report")
        res = json.loads(ai_cli(env, llm, "ask", "Lahore tickets?", "--deep", "--json").stdout)
        assert res["tool_calls"] == 2 and res["sources"]
        r = ai_cli(env, llm, "run", "nosuchflow", "#1")
        assert r.returncode != 0 and "no workflow 'nosuchflow'" in r.stderr
        r = ai_cli(env, llm, "summary", "/not/catalogued.wav")
        assert r.returncode != 0 and "not in the catalogue" in r.stderr
    finally:
        llm.close()
    r = subprocess.run([PY, "-m", "pytts", "ai", "summary", "#1"], env=dict(env, PYTTS_AI_MODEL=""),
                       capture_output=True, text=True, cwd=env["PYTTS_HOME"])
    assert r.returncode != 0 and "AI isn't set up" in r.stderr


# --------------------------------------------------------------------------- watch
def test_watch_once_transcribes_what_arrived(pt):
    """`pytts watch --once`: new recordings go to a run with the watch's flags; done ones never do."""
    media = media_set("basic", pt.work)
    inbox = pt.work / "inbox"
    inbox.mkdir()
    for name in ("short.mp3", "quiet.wav"):
        shutil.copy2(media / name, inbox / name)
    tools = " ".join(pt.tool_args())
    env = {"PYTTS_WATCH_ARGS": f"{tools} -o txt,srt"}
    r = pt.cmd("watch", "--add", inbox)
    assert r.code == 0 and str(inbox.resolve()) in r.out
    r = pt.cmd("watch", "--once", "--settle", "0", "--json", env=env)
    assert r.code == 0, r.err
    events = [json.loads(l) for l in r.out.splitlines() if l.strip()]
    files = {Path(e["file"]).name: e for e in events if e.get("type") == "watch.file"}
    assert set(files) == {"short.mp3", "quiet.wav"}, events
    assert all(e["kind"] == "ok" for e in files.values())
    assert (inbox / "short.mp3.transcription.srt").is_file() and (inbox / "quiet.wav.transcription.txt").is_file()
    assert any(e.get("type") == "watch.scan" and e["folders"][str(inbox.resolve())] == 2 for e in events)
    assert pt.sql("SELECT files, last_scan FROM watches")[0]["files"] == 2
    runs_before = len(pt.whisper_runs)
    # a new arrival is picked up; the two done ones aren't handed to a run again
    shutil.copy2(media / "video.mp4", inbox / "video.mp4")
    r = pt.cmd("watch", "--once", "--settle", "0", "--json", env=env)
    assert r.code == 0, r.err
    events = [json.loads(l) for l in r.out.splitlines() if l.strip()]
    assert [Path(e["file"]).name for e in events if e.get("type") == "watch.file"] == ["video.mp4"]
    assert [e["files"] for e in events if e.get("type") == "watch.run"] == [1]
    assert len(pt.whisper_runs) > runs_before
    # nothing new: no run at all
    r = pt.cmd("watch", "--once", "--settle", "0", "--json", env=env)
    assert r.code == 0 and not [l for l in r.out.splitlines() if '"watch.run"' in l]
    # a file still being written waits for the settle time
    (inbox / "growing.wav").write_bytes((media / "quiet.wav").read_bytes())
    r = pt.cmd("watch", "--once", "--settle", "3600", "--json", env=env, timeout=60)
    assert r.code == 0 and "1 file still changing" in r.err
    assert not (inbox / "growing.wav.transcription.txt").exists()
    r = pt.cmd("watch", "--remove", inbox)
    assert r.code == 0 and pt.sql("SELECT COUNT(*) AS n FROM watches")[0]["n"] == 0


# --------------------------------------------------------------------------- update
def copy_project(dest: Path) -> Path:
    keep = ("pytts", "bin", "pyproject.toml", "README.md", "CHANGES.md", "transcribe_batch.py")
    dest.mkdir(parents=True)
    for name in keep:
        src = PROJECT / name
        if src.is_dir():
            shutil.copytree(src, dest / name, ignore=shutil.ignore_patterns("__pycache__", "*.pyc"))
        elif src.is_file():
            shutil.copy2(src, dest / name)
    (dest / "whisper.cpp").mkdir()  # local things an update must leave alone
    (dest / "whisper.cpp" / "built").write_text("x")
    return dest


def zip_folder(folder: Path, dest: Path, top: str = "pytts", extra=()) -> Path:
    with zipfile.ZipFile(dest, "w") as z:
        for p in sorted(folder.rglob("*")):
            if p.is_file():
                z.write(p, f"{top}/{p.relative_to(folder)}")
        for name, data in extra:
            z.writestr(name, data)
    return dest


def test_update_from_zip_and_back(tmp_path):
    live = copy_project(tmp_path / "live")
    new = copy_project(tmp_path / "new")
    shutil.rmtree(new / "whisper.cpp")
    init = new / "pytts" / "__init__.py"
    init.write_text(init.read_text().replace(f'__version__ = "', '__version__ = "9.9.9" #'))
    (new / "pytts" / "brand_new.py").write_text("X = 1\n")
    release = zip_folder(new, tmp_path / "pytts-9.9.9.zip")
    env = {k: v for k, v in os.environ.items() if not k.startswith("PYTTS_")}
    env.update(PYTTS_HOME=str(tmp_path / "home"), PYTTS_NO_INSTALL="1", PYTHONPATH=str(live))

    def pytts(*args):
        return subprocess.run([PY, "-m", "pytts", *map(str, args)], cwd=tmp_path, env=env, capture_output=True,
                              text=True, timeout=120)
    from pytts import __version__
    r = pytts("update", "--check")
    assert r.returncode == 0 and r.stdout.startswith(f"pytts {__version__} in {live}"), r.stdout + r.stderr
    evil = zip_folder(new, tmp_path / "evil.zip", extra=[("../outside.txt", "x")])
    r = pytts("update", "--from", evil)
    assert r.returncode != 0 and "unsafe path" in r.stderr and not (tmp_path / "outside.txt").exists()
    r = pytts("update", "--from", tmp_path / "nothing-here.zip")
    assert r.returncode != 0
    r = pytts("update", "--from", release)
    assert r.returncode == 0, r.stderr
    assert f"updated {__version__} -> 9.9.9" in r.stdout
    assert (live / "pytts" / "brand_new.py").is_file() and '"9.9.9"' in (live / "pytts" / "__init__.py").read_text()
    assert (live / "whisper.cpp" / "built").is_file()  # untouched
    assert not [p for p in live.iterdir() if p.name.startswith(".pytts-update-")]
    backups = sorted((tmp_path / "home" / "backups").glob("pytts-*.zip"))
    assert len(backups) == 1 and f"pytts-{__version__}-" in backups[0].name
    with zipfile.ZipFile(backups[0]) as z:
        names = z.namelist()
    assert "pytts/pyproject.toml" in names and "pytts/pytts/cli.py" in names
    assert not any("whisper.cpp" in n or "__pycache__" in n for n in names)
    r = pytts("--version")
    assert r.stdout.strip() == "pytts 9.9.9"
    # and back again, from the backup
    r = pytts("update", "--from", backups[0])
    assert r.returncode == 0 and "9.9.9 ->" in r.stdout, r.stderr
    assert pytts("--version").stdout.strip() == f"pytts {__version__}"
    assert not (live / "pytts" / "brand_new.py").exists()
    if os.name != "nt":
        assert os.access(live / "bin" / "pytts", os.X_OK)
