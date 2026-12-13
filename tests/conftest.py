"""pytts test harness: runs `python -m pytts` against a stand-in toolchain.

  bin/whisper-cli   fake whisper.cpp: one segment per tone burst; the burst's frequency picks the text
                    (Urdu / English / hallucinations), -pp progress lines, -oj/-otxt outputs
  stubs/            inaVAMOS and Silero VAD stand-ins (band energies), logging their calls
  translator/       roman-urdu-translator stand-in ("EN<...>"), with crash switches
  real models       CAM++ voiceprints and GTCRN denoising run for real (ONNX) when available

Environment: PYTTS_TEST_MODELS (campplus.onnx, gtcrn_simple.onnx; default: the models `pytts setup models`
fetched), PYTTS_TEST_SPEECH (LibriSpeech utterances + meta.json [{file, speaker}], for the real-voice
tests), PYTTS_TEST_PYTHON (interpreter under test).
"""

import json
import os
import shutil
import signal
import subprocess
import sys
import threading
import time
from pathlib import Path

import pytest

TESTS = Path(__file__).resolve().parent
PROJECT = TESTS.parent
STUBS = TESTS / "stubs"
WHISPER = TESTS / "bin" / "whisper-cli"
TRANSLATOR = TESTS / "translator"
_CACHE_MODELS = Path(os.environ.get("PYTTS_HOME") or Path.home() / ".config" / "pytts") / "cache" / "models"


def _models_dir() -> Path:
    """Test models: PYTTS_TEST_MODELS (campplus.onnx, gtcrn_simple.onnx), else what `pytts setup models` fetched."""
    if os.environ.get("PYTTS_TEST_MODELS"):
        return Path(os.environ["PYTTS_TEST_MODELS"])
    d = Path("/tmp/pytts_test_models")
    for src, name in ((_CACHE_MODELS / "wespeaker_en_voxceleb_CAM++.onnx", "campplus.onnx"),
                      (_CACHE_MODELS / "gtcrn_simple.onnx", "gtcrn_simple.onnx")):
        if src.is_file() and not (d / name).exists():
            d.mkdir(exist_ok=True)
            (d / name).symlink_to(src)
    return d


MODELS = _models_dir()
SPEECH = Path(os.environ.get("PYTTS_TEST_SPEECH", "/tmp/pytts_test_speech"))  # LibriSpeech wavs + meta.json
MEDIA_CACHE = Path(os.environ.get("PYTTS_TEST_MEDIA", "/tmp/pytts_test_media"))
PY = os.environ.get("PYTTS_TEST_PYTHON", sys.executable)

sys.path.insert(0, str(TESTS))
sys.path.insert(0, str(PROJECT))

HAVE_VOICE_MODEL = (MODELS / "campplus.onnx").is_file()
HAVE_GTCRN = (MODELS / "gtcrn_simple.onnx").is_file()
HAVE_SPEECH = (SPEECH / "meta.json").is_file()


def read_jsonl(path: Path):
    if not path.exists():
        return []
    return [json.loads(l) for l in path.read_text().splitlines() if l.strip()]


@pytest.fixture(scope="session")
def model_cache(tmp_path_factory):
    """PYTTS_CACHE with the real models where pytts looks for them (no downloads in tests)."""
    d = tmp_path_factory.mktemp("cache")
    (d / "models").mkdir()
    for src, name in ((MODELS / "campplus.onnx", "wespeaker_en_voxceleb_CAM++.onnx"),
                      (MODELS / "gtcrn_simple.onnx", "gtcrn_simple.onnx")):
        if src.is_file():
            (d / "models" / name).symlink_to(src)
    return d


def media_set(name: str, dest: Path) -> Path:
    """A cached synthetic media set copied into dest/media (truth in dest/truth)."""
    from media import make_basic, make_many, make_voices
    src = MEDIA_CACHE / name
    if not (src / "done").exists():
        shutil.rmtree(src, ignore_errors=True)
        maker = {"basic": make_basic, "many": make_many, "voices": make_voices}[name]
        maker(src / "media", src / "truth")
        (src / "done").touch()
    shutil.copytree(src / "media", dest / "media")
    shutil.copytree(src / "truth", dest / "truth", dirs_exist_ok=True)
    return dest / "media"


class Pytts:
    """One isolated pytts world: its own home (config, catalogue), temp dir and tool logs."""

    def __init__(self, work: Path, cache: Path):
        self.work, self.cache = work, cache
        self.home, self.tmp = work / "home", work / "tmp"
        self.tmp.mkdir(parents=True, exist_ok=True)
        self.model = work / "fake-model.bin"
        if not self.model.exists():
            self.model.write_bytes(b"ggml")
        self.wlog, self.slog, self.tlog = work / "whisper.jsonl", work / "silero.jsonl", work / "translator.jsonl"
        self.db = self.home / "pytts.db"

    def env(self, extra=None):
        env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "WFT_", "FAKE_"))}
        env.update(PYTTS_HOME=str(self.home), PYTTS_CACHE=str(self.cache), TMPDIR=str(self.tmp),
                   PYTHONPATH=os.pathsep.join([str(STUBS), str(PROJECT)]), PYTTS_AUTO_INSTALL="0",
                   PYTTS_NO_INSTALL="1", FAKE_WHISPER_LOG=str(self.wlog), SILERO_LOG=str(self.slog),
                   FAKE_TRANSLATOR_LOG=str(self.tlog), PYTHONUNBUFFERED="1", PYTTS_FRONT_DOOR="0")
        env.update(extra or {})
        return env

    def tool_args(self):
        return ["--whisper-bin", str(WHISPER), "-m", str(self.model), "--translator-dir", str(TRANSLATOR)]

    def run(self, *args, env=None, timeout=600, on_line=None):
        """pytts [batch flags] (with the fake toolchain)."""
        return self._go([*map(str, args), *self.tool_args()], env, timeout, on_line)

    def cmd(self, *args, env=None, timeout=300):
        """pytts SUBCOMMAND ..."""
        return self._go(list(map(str, args)), env, timeout, None)

    def json(self, *args, **kw):
        r = self.cmd(*args, "--json", **kw)
        assert r.code == 0, r.err
        return json.loads(r.out)

    def _go(self, args, env, timeout, on_line):
        p = subprocess.Popen([PY, "-m", "pytts", *args], cwd=self.work, env=self.env(env), stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE, text=True, start_new_session=True)
        err_lines = []

        def pump():
            for line in p.stderr:
                err_lines.append(line)
                if on_line:
                    on_line(line, p)
        t = threading.Thread(target=pump, daemon=True)
        t.start()
        try:
            out = p.stdout.read()
            p.wait(timeout=timeout)
        finally:
            if p.poll() is None:
                os.killpg(p.pid, signal.SIGKILL)
        t.join(5)
        self.code, self.out, self.err = p.returncode, out, "".join(err_lines)
        self.leftover_tmp = sorted(d.name for d in self.tmp.iterdir() if d.name.startswith("pytts_"))
        return self

    def popen(self, *args, env=None):
        return subprocess.Popen([PY, "-m", "pytts", *map(str, args), *self.tool_args()], cwd=self.work,
                                env=self.env(env), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
                                start_new_session=True)

    @property
    def whisper_runs(self):
        return read_jsonl(self.wlog)

    @property
    def translator_events(self):
        return read_jsonl(self.tlog)

    def sql(self, query, *params):
        import sqlite3
        con = sqlite3.connect(self.db)
        con.row_factory = sqlite3.Row
        try:
            rows = [dict(r) for r in con.execute(query, params)]
            con.commit()
            return rows
        finally:
            con.close()


@pytest.fixture
def pt(tmp_path, model_cache):
    return Pytts(tmp_path, model_cache)


def fake_whispers():
    """Live fake whisper.cpp processes (not pytts itself, whose argv also names the binary)."""
    out = subprocess.run(["pgrep", "-f", f"^[^ ]*python[0-9.]* {WHISPER}"], capture_output=True, text=True).stdout
    return out.split()


def wait_for(pred, timeout=60.0, step=0.05):
    t0 = time.time()
    while time.time() - t0 < timeout:
        if pred():
            return True
        time.sleep(step)
    return False
