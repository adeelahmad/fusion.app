"""End-to-end: `python -m pytts` on synthetic media through the fake toolchain."""

import json
import shutil
import os
import signal
import time

import pytest

from conftest import HAVE_GTCRN, HAVE_VOICE_MODEL, Pytts, fake_whispers, media_set, wait_for


@pytest.fixture(scope="module")
def basic(tmp_path_factory, model_cache):
    """One full run over the basic set (txt, srt, dialog, json), shared by the tests below."""
    pt = Pytts(tmp_path_factory.mktemp("basic"), model_cache)
    media = media_set("basic", pt.work)
    pt.run(media, "-o", "txt,srt,dialog,json")
    return pt, media


def test_first_run_outputs(basic):
    pt, media = basic
    assert pt.code == 0, pt.err
    assert pt.leftover_tmp == []
    for name in ("urdu_long.wav", "short.mp3", "archive.whisper", "video.mp4", "sub/nested.wav", "quiet.wav",
                 "english_long.flac"):
        base = media / name
        for suffix in (".transcription.txt", ".transcription.srt", ".transcription.json",
                       ".transcription.translated.eng.txt"):
            assert (media / (name + suffix)).is_file(), f"{name}{suffix} missing"
        assert not (media / (name + ".transcription.deferred")).exists()
        assert not list(base.parent.glob(base.name + "*.partial"))
    for name, why in (("music.wav", "music"), ("silence.wav", "silence"), ("noaudio.mp4", "no audio")):
        assert why in (media / (name + ".transcription.skipped")).read_text()
    assert not (media / ".hidden.wav.transcription.txt").exists()
    doc = json.loads((media / "urdu_long.wav.transcription.json").read_text())
    assert doc["language"]["label"] == "roman-urdu" and doc["quality"]["snr_db"] > 20
    seg = doc["segments"][0]
    assert seg["text"].startswith("Haan bhai") and seg["translation"].startswith("EN<") and seg["start"] < seg["end"]
    # annotations / hallucinations / stutter bursts are cleaned out
    txt = (media / "urdu_long.wav.transcription.txt").read_text()
    assert "[BLANK_AUDIO]" not in txt and "♪" not in txt and txt.count("nahi nahi nahi nahi nahi nahi") == 0
    if HAVE_VOICE_MODEL:
        assert (media / "urdu_long.wav.transcription.dialog.txt").read_text().startswith("[00:00:")


def test_english_deferred_behind_urdu(basic):
    pt, _ = basic
    runs = pt.whisper_runs
    english = [i for i, r in enumerate(runs) if r["texts"] and r["texts"][0].startswith("this is the part")]
    assert [runs[i]["of"] for i in english] == ["head.out", "tail.out"]  # probe, then only the rest
    assert english[1] == len(runs) - 1  # the English remainder ran after every Urdu file


def test_catalogue(basic):
    pt, media = basic
    kinds = {r["name"]: r["kind"] for r in pt.sql("SELECT m.name, r.kind FROM media m JOIN results r ON r.media_id = m.id")}
    assert kinds["urdu_long.wav"] == "ok" and kinds["music.wav"] == "no speech" and kinds["noaudio.mp4"] == "no speech"
    m = pt.sql("SELECT * FROM media WHERE name = 'urdu_long.wav'")[0]
    assert m["duration"] == pytest.approx(400, abs=0.5) and m["sample_rate"] == 44100 and m["content_key"]
    arch = pt.sql("SELECT archive FROM media WHERE name = 'archive.whisper'")[0]
    assert "originalAudio" in arch["archive"]
    assert pt.sql("SELECT COUNT(*) AS n FROM segments")[0]["n"] > 100
    hits = pt.json("search", "theek", "-n", "5")
    assert hits and all("theek" in h["text"].lower() for h in hits)
    assert pt.json("search", "plan", "--lang", "en")[0]["path"].endswith("english_long.flac")
    st = pt.json("stats")
    assert st["files"]["ok"]["count"] == 7 and st["runs"] == 1
    show = pt.json("show", media / "short.mp3")
    assert show["media"]["kind"] == "ok" and show["segments"][0]["translation"].startswith("EN<")
    assert pt.sql("SELECT COUNT(*) AS n FROM vitals")[0]["n"] >= 1


def test_rerun_skips_everything(basic):
    pt, media = basic
    before = len(pt.whisper_runs)
    t0 = time.time()
    pt.run(media)
    assert pt.code == 0, pt.err
    assert len(pt.whisper_runs) == before
    assert "10 skipped" in pt.err and time.time() - t0 < 30


def test_db_and_threshold_policies(basic):
    pt, media = basic
    before = len(pt.whisper_runs)
    # transcript deleted, but the catalogue knows the file: still skipped
    (media / "short.mp3.transcription.txt").unlink()
    plan = [json.loads(l) for l in pt.run(media, "--dry-run", "--json").out.splitlines()]
    actions = {os.path.basename(p["file"]): p["action"] for p in plan if p["event"] == "plan"}
    assert actions["short.mp3"] == "in db" and actions["urdu_long.wav"] == "done"
    # a transcript under skip_min_bytes for a file the catalogue doesn't know: backed up and redone
    # (its sound is video.mp4's, through AAC: with reuse_parts its lines would come from there, not whisper)
    pt.sql("DELETE FROM media WHERE name = 'nested.wav'")
    (media / "sub/nested.wav.transcription.txt").write_text("x\n")
    pt.run(media, "--skip-min-bytes", "50", "--no-reuse-parts")
    assert pt.code == 0, pt.err
    runs = pt.whisper_runs[before:]
    assert len(runs) == 1
    sub = sorted(p.name for p in (media / "sub").iterdir())
    assert any(n.startswith("nested.wav.transcription.txt.bak-") for n in sub)
    assert len((media / "sub/nested.wav.transcription.txt").read_text()) > 50
    # existing: backup redoes and keeps the old outputs; overwrite redoes without
    pt.run(media / "video.mp4", "--existing", "backup")
    assert any(p.name.startswith("video.mp4.transcription.srt.bak-") for p in media.iterdir())
    n_bak = len(list(media.glob("*.bak-*")))
    pt.run(media / "video.mp4", "--overwrite")
    assert len(list(media.glob("*.bak-*"))) == n_bak
    assert len(pt.whisper_runs) == before + 3


def test_json_events(basic):
    pt, media = basic
    pt.run(media / "short.mp3", "--overwrite", "--json", "--no-db")
    events = [json.loads(l) for l in pt.out.splitlines() if l.strip()]
    kinds = [e["event"] for e in events]
    assert kinds[-1] == "summary" and "file" in kinds
    f = next(e for e in events if e["event"] == "file")
    assert f["kind"] == "ok" and f["audio_seconds"] == pytest.approx(60, abs=1)


def test_only_urdu_then_finish(pt):
    media = media_set("basic", pt.work)
    keep = {"english_long.flac", "short.mp3"}
    for p in list(media.rglob("*")):
        if p.is_file() and p.name not in keep:
            p.unlink()
    pt.run(media, "--only-urdu")
    assert pt.code == 0, pt.err
    assert (media / "english_long.flac.transcription.deferred").is_file()
    assert not (media / "english_long.flac.transcription.txt").exists()
    assert (media / "short.mp3.transcription.txt").is_file()
    assert pt.sql("SELECT r.kind FROM results r JOIN media m ON m.id = r.media_id WHERE m.name = 'english_long.flac'")[0][
        "kind"] == "english"
    n = len(pt.whisper_runs)
    pt.run(media, "--only-urdu")  # nothing re-probed
    assert len(pt.whisper_runs) == n and "1 english" in pt.err
    pt.run(media)  # without --only-urdu: only the tail is transcribed, the stored probe is reused
    runs = [r["of"] for r in pt.whisper_runs[n:]]
    assert runs == ["tail.out"]
    lines = (media / "english_long.flac.transcription.txt").read_text().splitlines()
    assert len(lines) > 60 and lines[0].startswith("This is the part")
    assert not (media / "english_long.flac.transcription.deferred").exists()


def test_failures_are_recorded(pt):
    media = media_set("many", pt.work)
    pt.run(media, env={"FAKE_WHISPER_FAIL": "1"})
    assert pt.code == 1
    assert "12 failed" in pt.err and "failed to load model" in pt.err
    assert pt.sql("SELECT COUNT(*) AS n FROM results WHERE kind = 'failed'")[0]["n"] == 12
    assert pt.leftover_tmp == []


def test_translator_crash_recovers(pt, tmp_path):
    media = media_set("many", pt.work)
    flag = tmp_path / "crashed-once"
    pt.run(media, env={"FAKE_TRANSLATOR_CRASH_ONCE": str(flag)})
    assert pt.code == 0, pt.err
    assert flag.exists()
    assert len(list(media.glob("*.translated.eng.txt"))) == 12


def test_extract_folders_are_not_media(pt):
    media = media_set("many", pt.work)
    out = media / "many_00.wav.speakers"
    out.mkdir()
    (out / "many_00.S1.flac").write_bytes((media / "many_01.wav").read_bytes())
    plan = [json.loads(l) for l in pt.run(media, "--dry-run", "--json").out.splitlines()]
    assert not any(".speakers" in p.get("file", "") for p in plan)


def _start_and_wait(pt, media, n_whisper=2):
    p = pt.popen(media, env={"FAKE_WHISPER_RTF": "0.5"})
    assert wait_for(lambda: len(fake_whispers()) >= n_whisper, 90), "whisper never started"
    time.sleep(0.8)
    return p


def test_ctrl_c_once_finishes_gpu_work(pt):
    media = media_set("many", pt.work)
    p = _start_and_wait(pt, media)
    os.killpg(p.pid, signal.SIGINT)
    out, err = p.communicate(timeout=120)
    assert p.returncode == 130, err
    assert "finishing the files already on the GPU" in err
    done = list(media.glob("*.transcription.txt"))
    assert len(done) == 2  # the two on the GPU
    assert not list(media.glob("*.partial")) and not fake_whispers()
    assert not [d for d in pt.tmp.iterdir() if d.name.startswith("pytts_")]


def test_ctrl_c_twice_stops_now(pt):
    media = media_set("many", pt.work)
    p = _start_and_wait(pt, media)
    os.killpg(p.pid, signal.SIGINT)
    time.sleep(0.3)
    t0 = time.time()
    os.killpg(p.pid, signal.SIGINT)
    out, err = p.communicate(timeout=30)
    assert p.returncode == 130 and time.time() - t0 < 3, err
    assert "aborted" in err and "leaked semaphore" not in err
    time.sleep(0.3)
    assert not fake_whispers()
    assert not [d for d in pt.tmp.iterdir() if d.name.startswith("pytts_")]
    assert not list(media.glob("*.transcription.txt"))


@pytest.mark.skipif(not HAVE_GTCRN, reason="no GTCRN model")
def test_enhance_and_restore(pt):
    import numpy as np
    import soundfile as sf
    media = pt.work / "media"
    media.mkdir()
    rng = np.random.default_rng(3)
    sr = 16000
    t = np.arange(sr * 30) / sr
    speechy = 0.3 * np.sin(2 * np.pi * 440 * t) * (np.sin(np.pi * 0.4 * t) ** 2)
    hum = sum(a * np.sin(2 * np.pi * 50 * k * t) for k, a in ((1, 0.05), (2, 0.03), (3, 0.02), (4, 0.01)))
    noisy = speechy + rng.normal(0, 0.06, len(t)) + hum
    sf.write(media / "noisy.wav", noisy.astype(np.float32), sr, subtype="PCM_16")
    pt.run(media, "--enhance", "auto", "--save-restored", "-o", "txt,json", "--no-translate")
    assert pt.code == 0, pt.err
    doc = json.loads((media / "noisy.wav.transcription.json").read_text())
    assert doc["restore"]["steps"] == ["dehum", "gtcrn"]
    assert (media / "noisy.wav.restored.flac").is_file()
    r = pt.json("restore", media / "noisy.wav", "--out", pt.work / "out", "--steps", "gtcrn")
    assert r[0]["result"] == "restored" and (pt.work / "out" / "noisy.wav.restored.flac").is_file()
    clean = media / "clean.wav"
    sf.write(clean, speechy.astype(np.float32), sr, subtype="PCM_16")
    assert pt.json("restore", clean)[0]["result"] == "nothing to fix"


def test_isolate_step(pt):
    """The Inworld voice isolator as a restore step (stand-in model): as auto's denoiser in a run, and
    explicitly, with a window, in pytts restore. It gets 48 kHz in; the result is as long as the input."""
    import numpy as np
    import soundfile as sf
    from conftest import read_jsonl
    media = pt.work / "media"
    media.mkdir()
    rng = np.random.default_rng(4)
    sr = 16000
    t = np.arange(sr * 30) / sr
    speechy = 0.3 * np.sin(2 * np.pi * 440 * t) * (np.sin(np.pi * 0.4 * t) ** 2)
    sf.write(media / "noisy.wav", (speechy + rng.normal(0, 0.06, len(t))).astype(np.float32), sr, subtype="PCM_16")
    log = pt.work / "isolator.jsonl"
    env = {"ISOLATOR_LOG": str(log)}
    pt.run(media, "--enhance", "auto", "--denoiser", "isolate", "--save-restored", "-o", "txt,json",
           "--no-translate", env=env)
    assert pt.code == 0, pt.err
    doc = json.loads((media / "noisy.wav.transcription.json").read_text())
    assert doc["restore"]["steps"] == ["isolate"]
    info = sf.info(str(media / "noisy.wav.restored.flac"))
    assert info.samplerate == 48000 and abs(info.duration - 30.0) < 0.01
    calls = [e for e in read_jsonl(log) if e["event"] == "isolate"]
    assert calls and abs(calls[0]["seconds"] - 30.0) < 0.01 and calls[0]["chunk_seconds"] is None
    assert "isolate will run on the CPU" in pt.err  # the slow path is called out up front
    r = pt.json("restore", media / "noisy.wav", "--out", pt.work / "out", "--steps", "isolate:4", env=env)
    assert r[0]["result"] == "restored" and r[0]["steps"] == ["isolate:4"]
    assert sf.info(str(pt.work / "out" / "noisy.wav.restored.flac")).samplerate == 48000
    assert [e["chunk_seconds"] for e in read_jsonl(log) if e["event"] == "isolate"][-1] == 4.0
    r = pt.json("restore", media / "noisy.wav", "--out", pt.work / "out2", "--denoiser", "isolate", env=env)
    assert r[0]["steps"] == ["isolate"]


def test_workers_recycled_and_memory_guard(pt):
    """Pools get fresh workers every few calls and when a worker passes the memory limit; nothing is
    lost, and no worker outlives the run."""
    import subprocess
    media = media_set("many", pt.work)
    pt.run(media, "--worker-memory-gb", "0.001", env={"PYTTS_RECYCLE_CALLS": "3", "FAKE_WHISPER_RTF": "0.3"})
    assert pt.code == 0, pt.err
    assert len(list(media.glob("*.transcription.txt"))) == 12
    assert len(list(media.glob("*.translated.eng.txt"))) == 12
    assert "workers restarted: a worker held" in pt.err
    time.sleep(0.5)
    left = subprocess.run(["pgrep", "-f", f"multiprocessing.*{pt.work.name}|spawn_main"], capture_output=True,
                          text=True).stdout.split()
    mine = [p for p in left if str(pt.work) in open(f"/proc/{p}/environ", "rb").read().decode(errors="replace")]
    assert mine == []


def test_filters_choose_the_files(pt):
    """--ignore globs, a .pyttsignore, size / date / duration limits: only the right files are done,
    and the run says what it left out."""
    from media import burst_plan, write
    media, truth = pt.work / "media", pt.work / "truth"
    for name, secs in (("keep.wav", 20), ("short.wav", 4), ("old.wav", 20), ("draft.tmp.wav", 20),
                       ("sub/skipme.wav", 20), ("sub/keep2.wav", 20)):
        write(media / name, burst_plan(secs, 440), secs, truth)
    old = time.time() - 400 * 86400
    os.utime(media / "old.wav", (old, old))
    (media / "sub" / ".pyttsignore").write_text("skipme.wav\n")
    flags = ["--ignore", "*.tmp.*", "--within", "1y", "--date-field", "modified", "--min-duration", "10s",
             "--no-translate", "-o", "txt"]
    pt.run(media, "--dry-run", *flags)
    assert pt.code == 0, pt.err
    assert "left out: 2 ignored, 1 by date, 1 by duration" in pt.err, pt.err
    pt.run(media, *flags)
    assert pt.code == 0, pt.err
    done = sorted(p.name for p in media.rglob("*.transcription.txt"))
    assert done == ["keep.wav.transcription.txt", "keep2.wav.transcription.txt"]
    assert "left out by your filters: 2 ignored, 1 by date, 1 by duration" in pt.err
    pt.run(media, "--max-size", "1k", "--no-translate")
    assert pt.code == 0 and "no media files" in pt.err and "by size" in pt.err


def test_long_file_saves_progress_and_resumes(pt):
    """A long file goes in pieces (here ~20 s) that share the GPU slots; each finished piece is saved
    next to it. Stopped part-way, the next run resumes there and transcribes only what's left; the
    result is the same as one uninterrupted run."""
    from media import burst_plan, write
    media, truth, ref = pt.work / "media", pt.work / "truth", pt.work / "ref"
    write(media / "long.wav", burst_plan(160, 440), 160, truth)
    shutil.copytree(media, ref)
    args = ["--checkpoint-minutes", "0.34", "--language-probe-seconds", "30", "--no-translate", "-o", "txt,srt"]
    other = Pytts(pt.work / "ref-world", pt.cache)  # its own catalogue: it would know the copy's audio
    other.run(ref, *args)
    assert other.code == 0, other.err
    want = (ref / "long.wav.transcription.srt").read_text()
    runs_ref = len(other.whisper_runs)
    assert runs_ref >= 5 and not (ref / "long.wav.transcription.partial").exists()
    partial = media / "long.wav.transcription.partial"

    def saved():
        try:
            return len(json.loads(partial.read_text())["done"])
        except (OSError, ValueError):
            return 0
    p = pt.popen(media, *args, env={"FAKE_WHISPER_RTF": "0.6"})
    assert wait_for(lambda: saved() >= 2, 120), "no progress saved"
    os.killpg(p.pid, signal.SIGINT)
    out, err = p.communicate(timeout=120)
    assert p.returncode == 130, err
    n = saved()
    assert 2 <= n < runs_ref and not (media / "long.wav.transcription.txt").exists()
    assert "stopped part-way" in err
    before = len(pt.whisper_runs)
    pt.run(media, *args)
    assert pt.code == 0, pt.err
    assert "resuming" in pt.err
    assert (media / "long.wav.transcription.srt").read_text() == want
    assert len(pt.whisper_runs) - before == runs_ref - n  # only what was left
    assert not partial.exists()
    pt.run(media, *args, "--overwrite")  # a settings change (or --overwrite) starts over
    assert pt.code == 0 and "resuming" not in pt.err


def test_before_transcribing_options(pt):
    """A whispered recording (speech a few dB over the room's noise): auto lifts it strongly and cuts only long
    pauses; --level/--silence/--denoise and the speech finder's threshold take their values from the run; the
    transcript's json says what was done."""
    import numpy as np
    import soundfile as sf
    media = pt.work / "media"
    media.mkdir()
    rng = np.random.default_rng(5)
    sr = 16000
    t = np.arange(sr * 20) / sr
    whisper = 0.012 * np.sin(2 * np.pi * 300 * t) * (np.sin(np.pi * 0.5 * t) ** 2)
    sf.write(media / "whisper.wav", (whisper + rng.normal(0, 0.004, len(t))).astype(np.float32), sr, subtype="PCM_16")
    pt.run(media, "-o", "txt,json", "--no-translate", "--vad-threshold", "0.3")
    assert pt.code == 0, pt.err
    speech = json.loads((media / "whisper.wav.transcription.json").read_text())["speech"]
    assert speech["lift"] in ("strong", "whisper") and speech["silence"] == "gentle", speech
    # without the lift nothing in it is heard at all: no speech
    pt.run(media, "-o", "txt,json", "--no-translate", "--overwrite", "--level", "off", "--silence", "off",
           "--denoise", "off")
    assert pt.code == 0 and "no speech" in pt.err, pt.err
    loud = pt.work / "loud"
    loud.mkdir()
    sf.write(loud / "loud.wav", (25 * whisper + rng.normal(0, 0.004, len(t))).astype(np.float32), sr, subtype="PCM_16")
    pt.run(loud, "-o", "txt,json", "--no-translate", "--level", "off", "--silence", "off", "--denoise", "off")
    assert pt.code == 0, pt.err
    speech = json.loads((loud / "loud.wav.transcription.json").read_text())["speech"]
    assert speech["lift"] == "off" and speech["silence"] == "off" and speech["silence_threshold_db"] is None
    assert speech["light_filter"] is False and speech["kept_s"] >= 19.5


def test_prep_options_and_flags():
    from pytts import prep as PR
    assert PR.flags({"preset": "whispers"}) == ["--enhance", "gtcrn", "--level", "whisper", "--silence", "gentle",
                                               "--vad-threshold", "0.3"]
    assert PR.flags({"preset": "quiet", "level": "whisper"})[3] == "whisper"       # yours over the preset's
    assert PR.flags({"preset": "as_recorded"}) == ["--no-prepare", "--enhance", "off"]
    assert PR.flags(None) == [] and PR.flags({"level": "loud"}) == []
    for bad in ({"level": "loud"}, {"vad_threshold": 2}, {"preset": "nope"}, {"enhance": "frobnicate"}, "x"):
        with pytest.raises(ValueError):
            PR.clean(bad)
