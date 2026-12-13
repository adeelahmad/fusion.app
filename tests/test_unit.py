"""Fast tests of the pieces (no subprocess runs)."""

import asyncio
import json
import os
import sys
from pathlib import Path

import numpy as np
import pytest
import soundfile as sf

from conftest import HAVE_VOICE_MODEL, SPEECH, HAVE_SPEECH
from pytts import audio as A
from pytts import bootstrap, settings as S
from pytts import text as T


# --------------------------------------------------------------------------- settings
def test_settings_layers(tmp_path, monkeypatch):
    cfg_file = tmp_path / "c.yml"
    cfg_file.write_text("pytts:\n  workers: 3\n  outputs: [srt, json]\n  existing: backup\n  nonsense: 1\n")
    monkeypatch.setenv("PYTTS_BEAM_SIZE", "5")
    monkeypatch.setenv("PYTTS_WORKERS", "4")
    s, notes = S.load({"workers": 6, "diarize": None}, str(cfg_file))
    assert s.workers == 6                      # flag beats env beats file
    assert s.beam_size == 5                    # env beats default
    assert s.outputs == ["txt", "srt", "json"]  # txt always first
    assert s.existing == "backup"
    assert any("nonsense" in n for n in notes)
    s2, _ = S.load({"overwrite": True}, None)
    assert s2.existing == "overwrite"
    s3, _ = S.load({"db": "off"}, None)
    assert s3.db == ""
    with pytest.raises(SystemExit):
        S.load({"existing": "maybe"}, None)
    with pytest.raises(SystemExit):
        S.load({"outputs": "txt,pdf"}, None)


def test_yaml_booleans_in_text_settings(tmp_path):
    f = tmp_path / "c.yml"
    f.write_text("enhance: off\ndiarize: off\ndb: off\n")
    s, _ = S.load({}, str(f))
    assert (s.enhance, s.diarize, s.db) == ("off", "off", "")
    f.write_text("enhance: on\n")
    assert S.load({}, str(f))[0].enhance == "auto"


def test_hf_model_spec_kept(tmp_path):
    s, _ = S.load({"model": "hf:someone/repo/ggml.bin"}, None)
    assert s.model == "hf:someone/repo/ggml.bin"


# --------------------------------------------------------------------------- bootstrap
def test_pip_commands_per_device(monkeypatch):
    monkeypatch.setattr(bootstrap, "installer", lambda: ["pip", "install"])
    monkeypatch.delenv("PYTTS_TORCH_INDEX", raising=False)
    monkeypatch.setattr(sys, "platform", "linux")
    cpu = bootstrap.pip_command(["torch", "silero-vad", "onnxruntime"], "cpu")
    assert cpu[0] == ["pip", "install", "torch", "--index-url", bootstrap.TORCH_CPU_INDEX]
    assert cpu[1] == ["pip", "install", "silero-vad", "onnxruntime"]
    cuda = bootstrap.pip_command(["torch", "onnxruntime"], "cuda")
    assert cuda == [["pip", "install", "torch"], ["pip", "install", "onnxruntime-gpu"]]
    monkeypatch.setattr(sys, "platform", "darwin")
    mps = bootstrap.pip_command(["torch", "onnxruntime"], "mps")
    assert mps == [["pip", "install", "torch"], ["pip", "install", "onnxruntime"]]


def test_ensure_reports_fix_without_installing(monkeypatch):
    monkeypatch.setitem(bootstrap.FEATURES, "fake", (("no_such_module_xyz", "no-such-package"),))
    out = bootstrap.ensure(["fake", "core"], "cpu", auto=False)
    assert out["core"] == ""
    assert "no-such-package" in out["fake"]


# --------------------------------------------------------------------------- audio
def _wav(path: Path, x, sr=16000):
    sf.write(path, np.asarray(x, np.float32), sr, subtype="PCM_16")
    return str(path)


def test_quality_flags_problems(tmp_path):
    sr = 16000
    rng = np.random.default_rng(0)
    t = np.arange(sr * 20) / sr
    clean = 0.3 * np.sin(2 * np.pi * 220 * t) * np.sin(np.pi * 0.5 * t) ** 2  # smooth on/off: no clicks
    q = A.quality(_wav(tmp_path / "c.wav", clean))
    assert q["clipped_ratio"] == 0 and q["clicks_per_min"] < 3 and q["hum_db"] < 6
    clipped = np.clip(clean * 4, -1, 1)
    assert A.quality(_wav(tmp_path / "k.wav", clipped))["clipped_ratio"] > 1e-3
    hum = clean + 0.05 * np.sin(2 * np.pi * 50 * t) + 0.02 * np.sin(2 * np.pi * 100 * t)
    qh = A.quality(_wav(tmp_path / "h.wav", hum))
    assert qh["hum_db"] > 10 and qh["hum_hz"] == 50.0
    noisy = clean + rng.normal(0, 0.1, len(t))
    assert A.quality(_wav(tmp_path / "n.wav", noisy))["snr_db"] < 18
    clicky = clean.copy()
    for p in rng.choice(np.arange(100, len(t) - 100), 40, replace=False):
        clicky[p] += 0.6
    assert A.quality(_wav(tmp_path / "x.wav", clicky))["clicks_per_min"] > 8


@pytest.mark.skipif(not HAVE_SPEECH, reason="no LibriSpeech test set")
def test_click_detector_quiet_on_clean_speech():
    rates = []
    for f in sorted(SPEECH.glob("*.wav"))[:24]:
        x, sr = sf.read(f, dtype="float64")
        rates.append(A._clicks(x, sr) / (len(x) / sr / 60))
    assert np.mean(rates) < 5


def test_plan_steps():
    bad = {"clipped_ratio": 1e-3, "clicks_per_min": 20, "hum_db": 15, "snr_db": 9, "bandwidth_hz": 3400}
    assert A.plan_steps("auto", bad, A.ALL_STEPS) == ["declip", "declick", "dehum", "gtcrn", "lavasr"]
    assert A.plan_steps("auto", bad, A.DSP_STEPS) == ["declip", "declick", "dehum"]
    good = {"clipped_ratio": 0, "clicks_per_min": 1, "hum_db": 1, "snr_db": 40, "bandwidth_hz": 7000}
    assert A.plan_steps("auto", good) == []
    assert A.plan_steps("off", bad) == []
    assert A.plan_steps("denoise, superres, audiosep:a man talking", good) == ["gtcrn", "lavasr",
                                                                              "audiosep:a man talking"]
    with pytest.raises(ValueError):
        A.plan_steps("sparkle", good)
    assert A.dsp_filter(["dehum", "declick"], {"hum_hz": 60.0}).startswith("bandreject=f=60")


def test_isolate_step_planning():
    """Inworld's voice isolator: its aliases, an optional window argument, and `auto` using it as the
    denoiser only when asked (and available)."""
    assert A.parse_steps("isolator, inworld:4, voice-isolator") == ["isolate", "isolate:4", "isolate"]
    noisy = {"snr_db": 9}
    assert A.plan_steps("auto", noisy, A.ALL_STEPS) == ["gtcrn"]
    assert A.plan_steps("auto", noisy, A.ALL_STEPS, denoiser="isolate") == ["isolate"]
    assert A.plan_steps("auto", noisy, ["gtcrn"], denoiser="isolate") == ["gtcrn"]  # not installed: GTCRN
    assert A.plan_steps("auto", noisy, [], denoiser="isolate") == []
    assert A.plan_steps("isolate", {"snr_db": 40}) == ["isolate"]  # explicit runs whatever the measurements


def test_denoiser_setting(tmp_path):
    f = tmp_path / "c.yml"
    f.write_text("denoiser: Isolator\n")
    assert S.load({}, str(f))[0].denoiser == "isolate"
    assert S.load({"denoiser": "gtcrn"}, str(f))[0].denoiser == "gtcrn"   # the flag wins
    assert S.load({}, None)[0].denoiser == "gtcrn"
    with pytest.raises(SystemExit):
        S.load({"denoiser": "sparkle"}, None)
    assert set(S.DENOISERS) == set(A.DENOISERS)


def test_isolator_blocks_are_seamless_and_aligned():
    """Long recordings go to the isolator in overlapping blocks; the crossfade must leave a
    sample-aligned, full-length result with no seams."""
    import numpy as np
    from pytts.restore import blend_blocks
    rng = np.random.default_rng(1)
    for n in (1000, 2500, 2501, 7777):
        x = rng.standard_normal(n).astype(np.float32)
        calls = []

        def ident(seg):
            calls.append(len(seg))
            return seg.copy()
        y = blend_blocks(x, ident, 1000, 200)
        assert len(y) == n and np.allclose(y, x, atol=1e-5)
        assert max(calls) <= 1000 and sum(calls) >= n
        # a per-block gain error is spread over the crossfade, never a jump
        ramp = blend_blocks(np.ones(n, np.float32), lambda seg: seg * (0.9 + 0.2 * rng.random()), 1000, 200)
        assert float(np.abs(np.diff(ramp)).max()) < 0.2 / 200 * 2 + 1e-6
    short = blend_blocks(np.ones(10, np.float32), lambda seg: seg[:-3], 1000, 200)  # a model that trims
    assert len(short) == 10


def test_timemap_roundtrip():
    m = A.TimeMap([(1.0, 3.0), (5.0, 6.0)])  # prepared 0-2 s = media 1-3 s, 2-3 s = 5-6 s
    assert m(0.5) == pytest.approx(1.5)
    assert m(2.5) == pytest.approx(5.5)
    assert m.inverse(5.5) == pytest.approx(2.5)


# --------------------------------------------------------------------------- text
def test_language_probe_and_dialog():
    ur = ["haan bhai theek hai hum kal phir baat karte hain"] * 4
    en = ["this is the part where we talk about the plan for the item"] * 4
    assert T.language_probe(ur)[0] == "roman-urdu"
    assert T.language_probe(en)[0] == "english"
    segs = [(0.0, 1.0, "salam"), (61.5, 63.0, "theek hai")]
    assert T.to_dialog(segs, ["S1", "S2"], {"S1": "Adeel"}) == "[00:00:00] Adeel: salam\n[00:01:01] S2: theek hai\n"
    doc = json.loads(T.transcript_doc(Path("x.wav"), segs, ["S1", None], ["hello", "okay"], {"language": "x"}))
    assert doc["segments"][1]["translation"] == "okay" and doc["segments"][1]["speaker"] is None


# --------------------------------------------------------------------------- voices
def test_cluster_separates_synthetic_speakers():
    from pytts.voice import assign_speakers, cluster, turns_from_windows
    rng = np.random.default_rng(0)
    a, b = rng.normal(size=192), rng.normal(size=192)
    E, truth = [], []
    for k in range(60):
        who = (k // 10) % 2
        E.append((a if who == 0 else b) + rng.normal(scale=0.6, size=192))
        truth.append(who)
    E = np.array(E)
    E /= np.linalg.norm(E, axis=1, keepdims=True)
    labels = cluster(E)
    assert len(set(labels)) == 2
    agree = np.mean(np.array(labels) == np.array(truth))
    assert agree > 0.95 or agree < 0.05
    windows = [(k * 24000, k * 24000 + 48000) for k in range(60)]
    turns = turns_from_windows(windows, labels)
    assert len(turns) == 6
    segs = [(0.5, 2.0, "x"), (31.0, 33.0, "y"), (999.0, 1000.0, "far")]
    spk = assign_speakers(segs, [(a / 16000, b / 16000, f"S{l + 1}") for a, b, l in turns])
    assert spk[0] is not None and spk[2] is None


@pytest.mark.skipif(not HAVE_VOICE_MODEL, reason="no CAM++ model")
def test_fbank_matches_kaldi():
    knf = pytest.importorskip("kaldi_native_fbank")
    from pytts.voice import fbank
    rng = np.random.default_rng(1)
    x = rng.normal(0, 0.1, 16000 * 3).astype(np.float32)
    opts = knf.FbankOptions()
    opts.frame_opts.dither = 0
    opts.frame_opts.snip_edges = True
    opts.frame_opts.samp_freq = 16000
    opts.mel_opts.num_bins = 80
    opts.mel_opts.low_freq = 20
    opts.mel_opts.high_freq = 8000 if hasattr(opts.mel_opts, "high_freq") else 0
    opts.frame_opts.window_type = "hamming"
    f = knf.OnlineFbank(opts)
    f.accept_waveform(16000, (x * 32768).tolist())
    f.input_finished()
    ref = np.array([f.get_frame(i) for i in range(f.num_frames_ready)])
    ref -= ref.mean(axis=0)
    ours = fbank(x)
    assert ours.shape == ref.shape
    assert np.abs(ours - ref).max() < 1e-2


def test_ranges_bridge_one_miss():
    from pytts.commands import _ranges, parse_time
    times = [(0, 3), (3, 6), (6, 9), (9, 12), (30, 33)]
    sims = [0.8, 0.3, 0.7, 0.6, 0.9]
    assert _ranges(times, sims, 0.45) == [[0, 12, 0.8], [30, 33, 0.9]]
    assert parse_time("1:23") == 83 and parse_time("00:01:23.5") == 83.5 and parse_time(None) is None


# --------------------------------------------------------------------------- catalogue
def test_store_roundtrip(tmp_path):
    from pytts.store import Store

    async def go():
        st = await Store(str(tmp_path / "t.db")).open()
        p = tmp_path / "a.m4a"
        p.write_bytes(b"x" * 100)
        mid = await st.upsert_media(p, A.fs_info(p), {"duration": 12.5, "codec": "aac"}, "key1")
        await st.save_result(mid, None, kind="ok", status="transcribed", language="roman-urdu",
                             quality={"snr_db": 30}, transcript="a\nb")
        await st.save_segments(mid, [(0.0, 1.0, "haan bhai theek hai"), (1.0, 2.0, "the plan for today")],
                               ["S1", "S2"], ["roman-urdu", "english"])
        await st.save_translation(mid, ["yes brother fine", "the plan for today"])
        hits = await st.search("theek")
        assert hits and hits[0]["speaker"] == "S1" and "[theek]" in hits[0]["snippet"]
        assert await st.search("brother")  # translations are indexed too
        assert len(await st.search("plan", language="english")) == 1
        e = np.eye(4, dtype=np.float32)
        await st.save_voice(mid, "m", {"S1": {"seconds": 5, "turns": 2, "centroid": e[0]},
                                       "S2": {"seconds": 3, "turns": 1, "centroid": e[1]}},
                            [(0.0, 3.0, "S1", e[0]), (3.0, 6.0, "S2", e[1])], [(0.0, 3.0, "S1"), (3.0, 6.0, "S2")])
        rows, mat = await st.centroids()
        assert mat.shape == (2, 4)
        s1 = await st.speaker(f"{p}:S1")
        await st.name_speakers("Adeel", [s1["id"]])
        assert (await st.search("theek", speaker="Adeel"))
        st_ = await st.stats()
        assert st_["files"]["ok"]["count"] == 1 and st_["speakers"] == 2 and st_["named voices"] == 1
        done = await st.done(str(p), 100, A.fs_info(p)["mtime_ns"])
        assert done and done["kind"] == "ok"
        assert await st.same_audio("key1", "/elsewhere/a.m4a")
        await st.close()
    asyncio.run(go())


# --------------------------------------------------------------------------- policy
def test_decide_policies(tmp_path):
    from pytts.pipeline import Batch, outputs

    src = tmp_path / "f.wav"
    src.write_bytes(b"RIFF" + b"0" * 100)
    out = outputs(src)

    def verdict(**kw):
        cfg, _ = S.load({"db": "off", **kw}, None)
        return asyncio.run(Batch(cfg, [src], json_mode=True, quiet=True).decide(src, out))[0]

    assert verdict() == "work"
    out.transcript.write_text("hello world, a real transcript\n")
    assert verdict() == "done"
    assert verdict(skip_min_bytes=500) == "work"           # too small to count: redo (old outputs backed up)
    assert verdict(existing="backup") == "work"
    assert verdict(existing="overwrite") == "work"
    out.transcript.unlink()
    out.skipped.write_text("music\n")
    assert verdict() == "no speech"


def test_footprint_of_this_process():
    from pytts.vitals import footprint
    assert footprint(os.getpid()) > 10_000_000
    assert footprint(os.getpid(), exact=True) > 1_000_000


def test_apple_silicon_readings_and_throttle_verdict():
    from types import SimpleNamespace
    from pytts.vitals import AppleSilicon, macos_thermal_state, summary_line

    def rule(util, freq, top, temp, state, *, freq_percent):  # actop's domain_throttling
        return top > 0 and util >= 80 and freq < freq_percent / 100 * top and (state != "Nominal" or temp >= 90)

    snap = dict(thermal_state="Nominal", pcpu_util_pct=97.0, ecpu_util_pct=40.0, gpu_util_pct=99.0,
                pcpu_freq_mhz=4400, pcpu_max_freq_mhz=4500, ecpu_freq_mhz=2600, ecpu_max_freq_mhz=2900,
                gpu_freq_mhz=1000, gpu_max_freq_mhz=1400, cpu_temp_c=103.2, gpu_temp_c=96.0, cpu_watts=30.0,
                gpu_watts=25.0, ane_watts=0.0, package_watts=58.0, bandwidth_available=True, bandwidth_gbps=180.0,
                fan_available=True, fan_rpms=[4100.0, 4300.0])
    soc = AppleSilicon.__new__(AppleSilicon)
    soc.hits = {"cpu": 0, "gpu": 0}
    first = soc._convert(SimpleNamespace(**snap), 546.0, rule)
    assert first["throttle"] == ""  # GPU busy + slow + hot, but not yet sustained
    second = soc._convert(SimpleNamespace(**snap), 546.0, rule)
    assert second["gpu_throttle"] and not second["cpu_throttle"] and second["throttle"] == "GPU"
    assert second["mem_bw_pct"] == 33 and second["fan_rpm"] == 4300 and second["thermal"] == "nominal"
    line = summary_line({"cpu_pct": 60, **second})
    assert "P 4.40/4.50 GHz 103°C" in line and "GPU 99% 1.00/1.40 GHz 96°C" in line
    assert "DRAM 180 GB/s (33%)" in line and "THROTTLING GPU" in line
    cool = soc._convert(SimpleNamespace(**{**snap, "gpu_freq_mhz": 1390}), 546.0, rule)
    assert cool["throttle"] == ""  # full clock at 103 °C is not throttling
    assert macos_thermal_state() is None or isinstance(macos_thermal_state(), str)



def test_grouping_rules(tmp_path):
    import numpy as np
    from pytts.store import Store
    rng = np.random.default_rng(0)
    people = {k: rng.normal(size=64) for k in "ABCD"}

    def print_of(who):
        x = people[who] + rng.normal(scale=0.15, size=64)
        return x / np.linalg.norm(x)

    async def go():
        st = await Store(str(tmp_path / "g.db")).open()

        async def add(name, spk):  # spk: label -> (person, seconds)
            p = tmp_path / name
            p.write_bytes(b"x")
            mid = await st.upsert_media(p, A.fs_info(p), {}, name)
            await st.save_voice(mid, "m", {lab: {"seconds": sec, "turns": 1, "centroid": print_of(who)}
                                           for lab, (who, sec) in spk.items()}, [], [])
            return mid, await st.group_speakers(mid)

        def voice_of(name, label):
            return st._one("SELECT v.name FROM speakers sp JOIN media m ON m.id = sp.media_id LEFT JOIN voices v "
                           "ON v.id = sp.voice_id WHERE m.name = ? AND sp.label = ?", (name, label))

        _, g = await add("f1", {"S1": ("A", 20), "S2": ("B", 15)})
        assert g == {"linked": 0, "new": 2, "short": 0}
        _, g = await add("f2", {"S1": ("B", 20), "S2": ("C", 12)})
        assert g["linked"] == 1 and g["new"] == 1
        assert (await voice_of("f2", "S1"))["name"] == (await voice_of("f1", "S2"))["name"]
        _, g = await add("f3", {"S1": ("A", 5)})  # too little speech to trust
        assert g["short"] == 1 and (await voice_of("f3", "S1"))["name"] is None
        _, g = await add("f4", {"S1": ("D", 30), "S2": ("D", 10)})  # one file, two speakers, same print
        names = {(await voice_of("f4", s))["name"] for s in ("S1", "S2")}
        assert len(names) == 2  # never both into one voice
        b = (await voice_of("f1", "S2"))["name"]
        assert await st.rename_voice(b, "Bilal") == "renamed"
        _, g = await add("f5", {"S1": ("B", 25)})
        assert (await voice_of("f5", "S1"))["name"] == "Bilal" and g["linked"] == 1
        vs = {v["name"]: v for v in await st.voices()}
        assert vs["Bilal"]["auto"] == 0 and vs["Bilal"]["speakers"] == 3
        assert [v["name"] for v in await st.voices()][0] == "Bilal"  # named first, Unknown N after
        g = await st.group_speakers(regroup=True)
        assert (await voice_of("f5", "S1"))["name"] == "Bilal"
        await st.close()
    asyncio.run(go())


# --------------------------------------------------------------------------- selection
def test_selection_values():
    from pytts.select import parse_media_date, parse_seconds, parse_size, parse_when
    assert parse_size("500k") == 500_000 and parse_size("1.5G") == 1_500_000_000
    assert parse_size("2GiB") == 2 * 1024 ** 3 and parse_size("123") == 123
    assert [parse_seconds(v) for v in ("90", "5m", "2h30m", "1:30:00", "45:10")] == [90, 300, 9000, 5400, 2710]
    now = 1_750_000_000.0
    assert now - parse_when("30d", now) == 30 * 86400 and now - parse_when("36h", now) == 36 * 3600
    assert parse_when("2024-03-01 14:30") - parse_when("2024-03-01") == 14.5 * 3600
    assert parse_media_date("2023-05-02T10:11:12.000000Z") == 1683022272.0
    assert parse_media_date("nonsense") is None
    for bad in (("size", parse_size, "lots"), ("dur", parse_seconds, "5 parsecs"), ("when", parse_when, "soonish")):
        with pytest.raises(ValueError):
            bad[1](bad[2])
    with pytest.raises(SystemExit):
        S.load({"within": "a while"}, None)


def test_ignore_globs():
    from pytts.select import Ignore
    ig = Ignore(["*.tmp", "Backups.backupdb", "2019/**", "**/WhatsApp Audio/*.opus", "cache/", "/top",
                 "/Volumes/X/junk", "!keep.tmp"])
    cases = [("a/b/x.tmp", False, True), ("a/keep.tmp", False, False), ("x/Backups.backupdb", True, True),
             ("2019", True, True), ("2019/a.m4a", False, True), ("2020/2019/a.m4a", False, False),
             ("p/whatsapp audio/V.OPUS", False, True), ("cache", True, True), ("cache", False, False),
             ("top", True, True), ("a/top", True, False)]
    for rel, is_dir, want in cases:
        assert ig.match(rel, is_dir, "/Volumes/Y/" + rel) == want, rel
    assert ig.match("junk", True, "/Volumes/X/junk") and not Ignore().match("a.m4a", False)


def test_discover_filters(tmp_path):
    """Globs (config + .pyttsignore in a subfolder), size and date limits; counts say what was left out."""
    from pytts.pipeline import discover
    root = tmp_path / "rec"
    now = 1_750_000_000.0
    files = {"a.m4a": (5_000, 1), "b.m4a": (50_000, 1), "c.tmp.m4a": (50_000, 1), "old.m4a": (50_000, 400),
             "sub/d.m4a": (50_000, 1), "sub/skip/e.m4a": (50_000, 1), "sub/f.m4a": (50_000, 1),
             "2019/g.m4a": (50_000, 1), "x.m4a.transcription.txt": (10, 1)}
    for name, (size_, days) in files.items():
        p = root / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(b"\0" * size_)
        os.utime(p, (now - days * 86400, now - days * 86400))
    (root / "sub" / ".pyttsignore").write_text("# comment\nskip/\nf.m4a\n")
    cfg, _ = S.load({"inputs": [str(root)], "ignore": ["*.tmp.*", "2019/**"], "min_size": "10k",
                     "within": f"{(time_now() - now) / 86400 + 30:.4f}d", "date_field": "modified"}, None)
    counts = {}
    got = sorted(p.relative_to(root).as_posix() for p in discover(cfg, counts))
    assert got == ["b.m4a", "sub/d.m4a"]
    assert counts == {"ignored": 4, "size": 1, "date": 1}
    named = discover(dataclasses_replace(cfg, inputs=[str(root / "c.tmp.m4a")]), {})
    assert [p.name for p in named] == ["c.tmp.m4a"]  # named on the command line: no glob applies


def time_now():
    import time
    return time.time()


def dataclasses_replace(cfg, **kw):
    import dataclasses
    return dataclasses.replace(cfg, **kw)


def test_media_filters():
    import types
    from pytts.select import Filters
    st = os.stat(__file__)
    f = Filters(types.SimpleNamespace(min_duration="1m", max_duration="2h", within="", after="2023-01-01",
                                      before="2024-01-01", date_field="recorded", min_size="", max_size=""))
    assert f.needs_media
    assert f.media_reason(30, None, st) == "duration" and f.media_reason(3 * 3600, None, st) == "duration"
    from pytts.select import parse_when
    assert f.media_reason(600, parse_when("2023-06-01"), st) == ""
    assert f.media_reason(600, parse_when("2022-06-01"), st) == "date"
    assert f.media_reason(None, parse_when("2023-06-01"), st) == ""  # unknown duration: kept


# --------------------------------------------------------------------------- scheduling
def test_gate_serves_the_most_urgent_first():
    from pytts.pipeline import Gate

    async def go():
        gate, order = Gate(1), []
        await gate.acquire(0)

        async def want(prio, tag):
            await gate.acquire(prio)
            order.append(tag)
            await asyncio.sleep(0)
            gate.release()
        tasks = [asyncio.ensure_future(want(p, t)) for p, t in ((2, "backfill"), (1, "voiceprint"), (0, "vad"),
                                                                 (2, "backfill2"))]
        await asyncio.sleep(0)
        gate.release()
        await asyncio.gather(*tasks)
        return order
    assert asyncio.run(go()) == ["vad", "voiceprint", "backfill", "backfill2"]


def test_work_queue_lanes():
    from pytts.pipeline import WorkQueue

    async def go():
        q = WorkQueue()
        q.put((0, 1, Path("a")))
        q.put((2, 2, Path("b")), background=True)
        q.put((1, 3, Path("c")))
        bg = await q.get(background_only=True)
        main = [await q.get(), await q.get()]
        for _ in range(3):
            q.done()
        await asyncio.wait_for(q.join(), 1)
        return bg, main
    bg, main = asyncio.run(go())
    assert bg[2] == Path("b") and [m[2] for m in main] == [Path("a"), Path("c")]


# --------------------------------------------------------------------------- partial progress
def test_pieces_and_checkpoint_roundtrip(tmp_path):
    """What's left of a file is cut at pauses into ~checkpoint-sized pieces; saved pieces are skipped."""
    from pytts.pipeline import Batch, Job, Partial
    sr = A.SR
    cfg, _ = S.load({"checkpoint_minutes": 1.0, "db": "off"}, None)
    b = Batch(cfg, [], quiet=True)
    job = Job(Path("x.wav"), tmp_path, samples=600 * sr)  # 10 min, identity clock
    job.junctions = [i * sr for i in range(5, 600, 7)]       # a pause every 7 s
    part = Partial("fp", True, "", {}, [])
    pieces = b.plan_pieces(job, 0, part)
    assert pieces[0][0] == 0 and pieces[-1][1] == job.samples
    assert all(x[1] == y[0] for x, y in zip(pieces, pieces[1:]))
    assert all(48 * sr <= bb - aa <= 90 * sr for aa, bb in pieces[:-1])
    assert all(bb in job.junctions for _, bb in pieces[:-1])  # cut at pauses
    part.done = [(0.0, pieces[0][1] / sr, [(1.0, 2.0, "ek")]), (pieces[2][0] / sr, pieces[2][1] / sr, [])]
    left = b.plan_pieces(job, 0, part)
    assert left[0] == pieces[1] and pieces[2] not in left and left[-1][1] == job.samples
    path = tmp_path / "x.partial"
    path.write_text(part.dumps())
    again = Partial.load(path)
    assert again.done[0][2] == [(1.0, 2.0, "ek")] and again.fingerprint == "fp"
    cfg0, _ = S.load({"checkpoint_minutes": 0, "db": "off"}, None)
    assert Batch(cfg0, [], quiet=True).plan_pieces(job, 0, Partial("fp", True, "", {}, [])) == [(0, job.samples)]


def test_batched_vad_matches_one_pass():
    """Silero over 32 streams at once gives the same spans as one pass (needs the real silero-vad)."""
    pytest.importorskip("silero_vad.utils_vad")
    if not HAVE_SPEECH:
        pytest.skip("no speech clips")
    import types
    import torch
    from silero_vad import get_speech_timestamps
    from pytts import pipeline as P
    meta = json.loads((SPEECH / "meta.json").read_text())
    rng = np.random.default_rng(5)
    parts = []
    while sum(len(p) for p in parts) < 420 * A.SR:
        x, _ = sf.read(SPEECH / meta[rng.integers(len(meta))]["file"], dtype="float32")
        parts += [x * rng.uniform(0.2, 1.0), np.zeros(int(rng.uniform(0.2, 4.0) * A.SR), np.float32)]
    audio = (np.concatenate(parts) + rng.normal(0, 0.003, sum(len(p) for p in parts))).astype(np.float32)
    P._CFG = types.SimpleNamespace(vad_min_silence_ms=500, vad_speech_pad_ms=200)
    P._VAD = None
    got = P._silero_spans(audio, A.SR)
    from silero_vad import load_silero_vad
    ref = get_speech_timestamps(torch.from_numpy(audio), load_silero_vad(), sampling_rate=A.SR,
                                min_silence_duration_ms=500, speech_pad_ms=200)
    assert [(d["start"], d["end"]) for d in got] == [(d["start"], d["end"]) for d in ref]


def test_music_check_samples_long_files():
    """A long file's music/speech check hears ~classify_sample_minutes of it; speech only Silero heard,
    outside the excerpts, still keeps the file from being called music."""
    import types
    from pytts import pipeline as P
    sr = A.SR

    class Seg:  # loud = speech, quiet = music
        def __init__(self):
            self.heard = 0.0

        def __call__(self, audio):
            self.heard += len(audio) / sr
            n = len(audio) // sr
            loud = np.abs(audio[:n * sr]).reshape(n, sr).max(axis=1) > 0.5
            return [("speech" if v else "music", float(i), float(i + 1)) for i, v in enumerate(loud)]
    P._CFG = types.SimpleNamespace(classify_sample_minutes=5.0)
    audio = np.full(40 * 60 * sr, 0.1, np.float32)          # 40 min of "music"
    P._SEGMENTER = seg = Seg()
    assert P.classify_category(audio, [])[0] == "music_likely"
    assert seg.heard <= 5 * 60 + 1                            # heard 5 min, not 40
    audio[1234 * sr:1250 * sr] = 0.9                          # 16 s of speech between excerpts
    P._SEGMENTER = seg = Seg()
    cat, ina, cmp = P.classify_category(audio, [(1234 * sr, 1250 * sr)])
    assert cat == "mixed" and cmp["sampled"]
    audio[:] = 0.9                                            # all speech: the estimate scales up
    P._SEGMENTER = Seg()
    cat, ina, cmp = P.classify_category(audio, [(0, len(audio))])
    assert cat == "speech_likely" and abs(ina - 2400) < 30 and cmp["ina_cmp"] <= 5 * 60
    P._CFG.classify_sample_minutes = 0                       # 0: the whole file, as before
    P._SEGMENTER = seg = Seg()
    P.classify_category(audio, [(0, len(audio))])
    assert seg.heard == 2400
    P._SEGMENTER = None
