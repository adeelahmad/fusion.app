"""Unit 5's proof for fusion-audio (rust/audio: audio.py, prep.py and restore.py): every function against the
original's, call for call, on generated inputs and real files. The probe (rust/audio/examples/audio_probe.rs)
takes the same calls as this script makes to the Python and answers in JSON; answers are compared as JSON text
(so 1 and 1.0, key order and error words all count), files byte for byte.

    cd rust/audio && CARGO_TARGET_DIR=../app/target cargo build --release --example audio_probe
    python3.11 -I rust/tools/audio_parity.py            # everything, the two 30-minute WAVs too
    python3.11 -I rust/tools/audio_parity.py --quick    # without /tmp/a.wav and /tmp/b.wav

What it covers: the prepare chain's filters and readers (astats and silencedetect output, generated and real),
the silence threshold's int-or-float, TimeMap (call at and between junctions, inverse in gaps) and choose_split
over thousands of random cases, speech_pieces, ffprobe JSON and `ffmpeg -i` text (real files' and mutated),
sniff and mp4_boxes (crafted headers and real files), rescue (every kind, untrunc through a stand-in script),
fs_info, content_key, audio_key (streamed and odd WAVs), archive_meta (.whisper zips), quality (LibriSpeech
clips, noise, clipping, clicks, hum, silence, other rates and widths, stereo, the 30-minute WAVs: the rounded
answer exactly and the unrounded figures within 1e-9), frames and duration, soundfile's reads, cut_spans and
write_pieces byte for byte, resample against python-soxr, parse_steps/plan_steps/dsp_filter over every option,
prep.py, run, the tools, and restore's run_steps with GTCRN.

Two differences are the user's (2026-12-02) and are checked as such: `dereverb` is a step name (the original is
given it here too), and a DSP step with `:cathar` runs cathar's version in run_steps instead of being an ffmpeg
filter. The last part measures cathar's steps against ffmpeg's and GTCRN on damaged LibriSpeech (not a parity
check: numbers for choosing the defaults).
"""

import argparse
import glob
import json
import math
import os
import random
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import types
import zipfile
from pathlib import Path
from types import SimpleNamespace

import numpy as np
import soundfile as sf

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
PROBE = os.path.join(ROOT, "rust", "app", "target", "release", "examples", "audio_probe")
SPEECH = os.environ.get("SILERO_SPEECH", "/home/claude/tb/speech")
GTCRN = os.environ.get("GTCRN", "/home/claude/tb/models/gtcrn_simple.onnx")
LONG = ["/tmp/a.wav", "/tmp/b.wav"]
sys.path.insert(0, ROOT)

from pytts import audio as A  # noqa: E402
from pytts import prep as P  # noqa: E402
from pytts import preflight as PF  # noqa: E402
from pytts import restore as R  # noqa: E402
from pytts import tools as T  # noqa: E402

# the user's addition: `dereverb` is a step (the port's parse_steps takes it)
A.MODEL_STEPS = A.MODEL_STEPS + ("dereverb",)
A.ALL_STEPS = A.DSP_STEPS + A.MODEL_STEPS


def cathar(step):
    name, _, arg = step.partition(":")
    return name in A.DSP_STEPS and arg.strip().lower() == "cathar"


def unrounded_quality(path):
    """The original's quality() with round(x, n) left out (round(x) kept: it picks the hum bins)."""
    g = dict(A.__dict__)
    g["round"] = lambda x, n=None: round(x) if n is None else x
    return types.FunctionType(A.quality.__code__, g)(path)


def configure(setting):
    T.configure(ffmpeg=setting)


def py_call(name, a):
    """The original's answer to one of the probe's calls."""
    if name == "level_filter":
        return A.level_filter(a[0])
    if name == "auto_lift":
        return A.auto_lift(a[0], a[1])
    if name == "noise_floor_from_astats":
        return A.noise_floor_from_astats(a[0])
    if name == "speech_level_from_astats":
        return A.speech_level_from_astats(a[0])
    if name == "speech_segments_from_silencedetect":
        return [list(p) for p in A.speech_segments_from_silencedetect(a[0], a[1])]
    if name == "silence_filter":  # pipeline.py's prepare lines
        floor, cut = a
        margin, shortest = A.SILENCE.get(cut, A.SILENCE["normal"])
        thresh = min(max(floor + margin, A.THRESH_FLOOR_DB), A.THRESH_CEIL_DB)
        return [thresh, f"silencedetect=noise={thresh}dB:d={shortest}"]
    if name == "timemap":
        m = A.TimeMap([tuple(p) for p in a[0]])
        return [[m(t, bool(end)) for t, end in a[1]], [m.inverse(t) for t in a[2]], m.total]
    if name == "speech_pieces":
        spans = None if a[0] is None else [tuple(p) for p in a[0]]
        return [list(p) for p in A.speech_pieces(spans, a[1], a[2])]
    if name == "choose_split":
        return A.choose_split(a[0], a[1], a[2])
    if name == "media_info":
        return A.media_info(a[0])
    if name == "media_info_from_ffmpeg":
        return A.media_info_from_ffmpeg(a[0])
    if name == "mp4_boxes":
        return A.mp4_boxes(Path(a[0]), a[1])
    if name == "sniff":
        return A.sniff(Path(a[0]))
    if name == "fs_info":
        return A.fs_info(Path(a[0]))
    if name == "content_key":
        return A.content_key(Path(a[0]), a[1])
    if name == "audio_key":
        return A.audio_key(Path(a[0]))
    if name == "archive_meta":
        return A.archive_meta(Path(a[0]))
    if name == "quality":
        return A.quality(a[0])
    if name == "quality_unrounded":
        return unrounded_quality(a[0])
    if name == "clicks":
        return A._clicks(np.fromfile(a[0], np.float64), a[1])
    if name == "parse_steps":
        return A.parse_steps(a[0])
    if name == "plan_steps":
        return A.plan_steps(a[0], a[1], a[2], a[3])
    if name == "dsp_filter":  # the user's change: a `:cathar` step is cathar's, not a filter
        return A.dsp_filter([s for s in a[0] if not cathar(s)], a[1])
    if name == "model_steps":
        return [s for s in a[0] if s.split(":")[0] in A.MODEL_STEPS or cathar(s)]
    if name == "prep_clean":
        return P.clean(a[0])
    if name == "prep_values":
        return P.values(a[0])
    if name == "prep_flags":
        return P.flags(a[0])
    if name == "resample":
        y = A.resample(np.fromfile(a[0], np.float32), a[1], a[2])
        np.asarray(y, np.float32).tofile(a[0] + ".py")
        return len(y)
    if name == "fit_length":
        return [float(v) for v in A.fit_length(np.asarray(a[0], np.float64), a[1])]
    if name == "cut_spans":
        return [list(r) for r in A.cut_spans(a[0], [tuple(s) for s in a[1]], a[2])]
    if name == "write_pieces":
        return A.write_pieces(a[0], a[1], [tuple(p) for p in a[2]])
    if name == "frames":
        return A.frames(a[0])
    if name == "duration":
        return A.duration(a[0])
    if name == "read_f32":
        x, sr = sf.read(a[0], dtype="float32", always_2d=True)
        x.tofile(a[1])
        return [sr, x.shape[1], x.shape[0]]
    if name == "read_i16":
        x, sr = sf.read(a[0], dtype="int16", always_2d=True)
        x.tofile(a[1])
        return int(x.size)
    if name in ("ffmpeg_exe", "ffprobe_exe", "need_ffmpeg", "tool_report"):
        configure(a[0])
        return getattr(A, name)()
    if name == "probe_cmd":
        configure(a[1])
        return A.probe_cmd(a[0])
    if name == "run":
        p = A.run(a[0], a[1])
        return [p.returncode, p.stdout, p.stderr]
    if name == "rescue":
        configure(a[2])
        args, f, what = A.rescue(Path(a[0]), Path(a[1]), lambda m: None)
        return [args, str(f), what]
    if name == "run_steps":
        return R.run_steps(a[0], a[1], a[2], "cpu", a[3], "", a[4], 1)
    raise KeyError(name)


def as_json(v):
    return json.dumps(v, ensure_ascii=False)


def probe(calls):
    """The port's answers: (kind, value) per call, kind "ok" or "err"."""
    with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
        json.dump(calls, f)
        name = f.name
    try:
        out = subprocess.run([PROBE, name], capture_output=True, text=True, check=True).stdout
    finally:
        os.unlink(name)
    rows = [json.loads(line) for line in out.splitlines()]
    return [("ok", r["ok"]) if "ok" in r else ("err", r["err"]) for r in rows]


def original(name, args):
    try:
        return "ok", py_call(name, args)
    except Exception as e:  # what the original raises is part of the answer
        return "err", [type(e).__name__, str(e)]


def side(args, tag):
    """`@OUT@` in an argument: this side's own copy of the path (so each side writes its own files)."""
    if isinstance(args, list):
        return [side(a, tag) for a in args]
    if isinstance(args, str) and "@OUT@" in args:
        return args.replace("@OUT@", tag)
    return args


class Report:
    def __init__(self):
        self.sections = []

    def check(self, title, cases, normalize=None, files=None, close=None):
        """cases: [(name, args)]; files(args_py, args_rs) -> [(py_path, rs_path)] compared byte for byte;
        close(py_value, rs_value) -> error string or None, for answers compared by tolerance."""
        rs_calls = [[n, side(a, ".rs")] for n, a in cases]
        got = probe(rs_calls)
        same, diffs = 0, []
        for (n, a), (rk, rv) in zip(cases, got):
            pa = side(a, ".py")
            pk, pv = original(n, pa)
            if normalize:
                pv, rv = normalize(pv, pa), normalize(rv, side(a, ".rs"))
            if close and pk == rk == "ok":
                why = close(pv, rv)
            else:
                why = None if (pk, as_json(pv)) == (rk, as_json(rv)) else f"original {pk} {as_json(pv)[:300]}\n      port     {rk} {as_json(rv)[:300]}"
            if why is None and files:
                for fp, fr in files(pa, side(a, ".rs")):
                    bp = open(fp, "rb").read() if os.path.exists(fp) else None
                    br = open(fr, "rb").read() if os.path.exists(fr) else None
                    if bp != br:
                        why = f"{os.path.basename(fp)}: {len(bp or b'')} bytes vs {len(br or b'')}"
                        break
            if why is None:
                same += 1
            else:
                diffs.append(f"  {n}({as_json(a)[:160]}): {why}")
        self.sections.append((title, same, len(cases), diffs))
        mark = "same  " if not diffs else "DIFFER"
        print(f"{mark} {title:58s} {same}/{len(cases)}")
        for d in diffs[:8]:
            print(d)
        sys.stdout.flush()

    def ok(self):
        return all(not d for _, _, _, d in self.sections)


# --------------------------------------------------------------------------- #
# Generated inputs
# --------------------------------------------------------------------------- #
def number_text(rng, v):
    return rng.choice([f"{v:.6f}", f"{v:.1f}", f"{v:.2f}", f"{int(v)}", repr(v), f"{v:.0f}."])


def astats_texts(rng, real):
    out = list(real)
    for _ in range(300):
        lines = []
        for i in range(int(rng.integers(0, 80))):
            r = rng.random()
            if r < 0.08:
                lines.append("lavfi.astats.1.Peak_level=-inf")
            elif r < 0.14:
                lines.append(f"frame:{i}    pts:{i * 800}    pts_time:{i * 0.05:.2f}")
            else:
                lines.append("lavfi.astats.1.Peak_level=" + number_text(rng, float(rng.uniform(-95, 0))))
        out.append("\n".join(lines))
    out += ["", "Peak_level=-12.5", "Peak_level=1.2.3", "Peak_level=.", "Peak_level=-inf\nPeak_level=-inf",
            "lavfi.astats.1.Peak_level=-0.0\nlavfi.astats.1.Peak_level=0"]
    return out


def silencedetect_texts(rng, real):
    out = [(t, d) for t, d in real]
    for _ in range(400):
        t, lines, total = 0.0, [], float(rng.uniform(0.5, 600))
        for _ in range(int(rng.integers(0, 25))):
            t += float(rng.exponential(5))
            start = t - (0.3 if rng.random() < 0.05 else 0)
            lines.append(f"[silencedetect @ 0x55] silence_start: {number_text(rng, start)}")
            t += float(rng.exponential(3))
            if rng.random() < 0.9 or t > total:
                lines.append(f"[silencedetect @ 0x55] silence_end: {t:.6f} | silence_duration: 1.5")
        if rng.random() < 0.2:
            lines.append("size=N/A time=00:00:10.00 bitrate=N/A speed= 500x\r")
        out.append(("\n".join(lines), total))
    out += [("silence_start: 1.0\nsilence_end: 1.2.3", 5.0), ("silence_start: .", 5.0),
            ("silence_start: -0.3\nsilence_end: 2.0", 3.0), ("silence_end: 4.0", 10.0),
            ("silence_start: 0.0\nsilence_end: 10.0", 10.0), ("silence_start: 2.0", float("nan"))]
    return out


def timemap_cases(rng):
    cases = []
    for _ in range(1500):
        k = int(rng.integers(0, 9))
        t, pieces = float(rng.uniform(-1, 5)), []
        for _ in range(k):
            t += float(rng.choice([0.0, rng.exponential(2)]))
            length = float(rng.choice([0.0, -0.5, rng.exponential(3), 1 / 3, 0.1]))
            pieces.append([t, t + length])
            t += max(length, 0)
        if rng.random() < 0.1:
            rng.shuffle(pieces)
        m = A.TimeMap([tuple(p) for p in pieces])
        qs = [[d, e] for d in m.dst for e in (0, 1)] + [[d + m.len[i], e] for i, d in enumerate(m.dst) for e in (0, 1)]
        qs += [[float(rng.uniform(-2, m.total + 2)), int(rng.integers(0, 2))] for _ in range(6)]
        qs += [[m.total, 1], [0.0, 0], [-1.0, 1]]
        inv = list(m.src) + [s + n for s, n in zip(m.src, m.len)] + [float(rng.uniform(-2, t + 2)) for _ in range(6)]
        inv += [s + n + 0.001 for s, n in zip(m.src, m.len)]
        cases.append(("timemap", [pieces, qs, inv]))
    cases.append(("timemap", [[[1.0, 2.0]], [[float("nan"), 0], [float("inf"), 1]], [float("nan"), float("-inf")]]))
    return cases


def split_cases(rng):
    cases = []
    for _ in range(1500):
        target = int(rng.integers(0, 5_000_000))
        total = int(rng.integers(0, 8_000_000))
        lo, hi = target * 0.8, target * 1.25
        cuts = [int(rng.integers(0, 9_000_000)) for _ in range(int(rng.integers(0, 12)))]
        cuts += [int(math.ceil(lo)), int(math.floor(hi)), target, target + 7, target - 7, total, 0]
        rng.shuffle(cuts)
        cases.append(("choose_split", [target, total, cuts[: int(rng.integers(0, len(cuts) + 1))]]))
    return cases


def pieces_cases(rng):
    cases = []
    for _ in range(600):
        spans, t = [], int(rng.integers(-1000, 1000))
        for _ in range(int(rng.integers(0, 8))):
            a = t + int(rng.integers(-500, 3000))
            spans.append([a, a + int(rng.integers(-200, 5000))])
            t = a
        start = int(rng.integers(-1000, 20000))
        cases.append(("speech_pieces", [None if rng.random() < 0.2 else spans, start, start + int(rng.integers(-100, 20000))]))
    return cases


def steps_cases(rng):
    names = list(A.ALL_STEPS) + ["denoise", "nr", "superres", "sr", "bwe", "demucs", "voice", "isolator",
                                 "voice-isolator", "inworld", "NR", " Declick ", "bogus", "", "off", "auto", "None"]
    args = ["", ":", ":cathar", ":CATHAR", ": cathar ", ":a woman speaking", ":8s", ":wpe", ":3", ":denoise"]
    specs = ["", "off", "OFF", "none", "auto", " Auto ", "declip, gtcrn, audiosep:a woman speaking", ",,", "x:y:z"]
    for _ in range(400):
        specs.append(",".join(rng.choice(names) + rng.choice(args) for _ in range(int(rng.integers(1, 5)))))
    cases = [("parse_steps", [s]) for s in specs]
    qs = [{}, {"empty": True}]
    for _ in range(300):
        q = {}
        for key, lo, hi, edge in (("clipped_ratio", 0, 0.001, 1e-4), ("clicks_per_min", 0, 20, 8), ("hum_db", 0, 20, 10),
                                  ("snr_db", 0, 40, 18), ("bandwidth_hz", 1000, 8000, 5000)):
            r = rng.random()
            if r < 0.6:
                q[key] = float(rng.uniform(lo, hi)) if key != "bandwidth_hz" else int(rng.integers(lo, hi))
            elif r < 0.75:
                q[key] = edge
        if rng.random() < 0.5:
            q["hum_hz"] = rng.choice([50.0, 60.0, None, 49.95, "60"])
        qs.append(q)
    qs += [{"snr_db": None}, {"hum_db": "12"}, {"clipped_ratio": True}, {"bandwidth_hz": [1]}]
    avail = [list(A.ALL_STEPS), ["gtcrn"], ["isolate", "lavasr"], [], ["lavasr"], ["gtcrn", "isolate", "lavasr"]]
    for q in qs:
        spec = str(rng.choice(["auto", "AUTO", "off", "", "declip,dehum", rng.choice(specs)]))
        cases.append(("plan_steps", [spec, q, avail[int(rng.integers(0, len(avail)))], str(rng.choice(["gtcrn", "isolate", "x"]))]))
        steps = [rng.choice(names[:9]) + rng.choice(args) for _ in range(int(rng.integers(0, 5)))]
        cases.append(("dsp_filter", [steps, q]))
        cases.append(("model_steps", [steps]))
    return cases


def prep_cases(rng):
    values = {"preset": ["standard", "Quiet", " whispers ", "noisy", "as_recorded", "custom", "nope", "", None, 3],
              "prepare": [True, False, 0, 1, "", None, "no"], "vad": [True, False, "x", 0.0],
              "denoise": ["light", "OFF", "heavy", 1], "denoiser": ["gtcrn", "Isolate", "demucs"],
              "level": ["auto", "normal", "Strong", "whisper", "off", "loud"],
              "silence": ["auto", "normal", "gentle", "off", "short"],
              "enhance": ["off", "auto", "gtcrn", "declip, nr", "bogus", "dereverb:wpe", " Auto "],
              "vad_threshold": [0.5, 0.05, 0.95, 0.04, 0.951, "0.3", "x", None, True, 0.33333333, 1]}
    preps = [None, "", [], "x", 0, {}]
    for _ in range(500):
        d = {}
        for k, vs in values.items():
            if rng.random() < 0.45:
                d[k] = vs[int(rng.integers(0, len(vs)))]
        preps.append(d)
    cases = []
    for p in preps:
        cases += [("prep_clean", [p]), ("prep_values", [p]), ("prep_flags", [p])]
    return cases


# --------------------------------------------------------------------------- #
# Files
# --------------------------------------------------------------------------- #
def ff(*args):
    return subprocess.run(["ffmpeg", "-hide_banner", "-y", "-nostdin", *args], capture_output=True, text=True)


def speech_clips(n=6):
    return sorted(glob.glob(os.path.join(SPEECH, "*.wav")))[:n]


def make_media(work):
    """Real files of every kind ffmpeg makes here, for ffprobe/ffmpeg -i text, sniff and rescue."""
    src = speech_clips(1)[0]
    m = {}
    def make(name, *args):
        p = os.path.join(work, name)
        r = ff(*args, p)
        if r.returncode == 0:
            m[name] = p
    make("a.wav", "-i", src, "-metadata", "title=Ünïcode tïtle", "-metadata", "date=2024-05-06", "-c:a", "pcm_s16le")
    make("a.m4a", "-i", src, "-metadata", "title=t", "-metadata", "creation_time=2024-01-02T03:04:05Z", "-c:a", "aac", "-b:a", "64k")
    make("a.mp3", "-i", src, "-metadata", "artist=x", "-c:a", "libmp3lame", "-b:a", "64k")
    make("a.aac", "-i", src, "-c:a", "aac", "-f", "adts")
    make("a.flac", "-i", src, "-c:a", "flac")
    make("v.mp4", "-f", "lavfi", "-i", "testsrc=size=64x48:rate=10", "-i", src, "-t", "3", "-c:v", "libx264", "-c:a", "aac", "-shortest")
    make("v.ts", "-f", "lavfi", "-i", "testsrc=size=64x48:rate=10", "-i", src, "-t", "3", "-c:v", "mpeg2video", "-c:a", "mp2", "-f", "mpegts")
    make("v.mpg", "-f", "lavfi", "-i", "testsrc=size=64x48:rate=10", "-i", src, "-t", "3", "-c:v", "mpeg2video", "-c:a", "mp2", "-f", "mpeg")
    make("v.h264", "-f", "lavfi", "-i", "testsrc=size=64x48:rate=10", "-t", "1", "-c:v", "libx264", "-f", "h264")
    make("v.hevc", "-f", "lavfi", "-i", "testsrc=size=64x48:rate=10", "-t", "1", "-c:v", "libx265", "-f", "hevc")
    make("silent.mp4", "-f", "lavfi", "-i", "testsrc=size=64x48:rate=10", "-t", "1", "-c:v", "libx264")
    if "a.m4a" in m:  # with a cover picture
        cover = os.path.join(work, "cover.png")
        ff("-f", "lavfi", "-i", "color=red:size=16x16", "-frames:v", "1", cover)
        make("cover.m4a", "-i", m["a.m4a"], "-i", cover, "-map", "0", "-map", "1", "-c", "copy", "-disposition:v", "attached_pic")
    return m


def crafted(work):
    """Headers of every kind sniff tells apart, and the odd ones."""
    files = {}
    def put(name, data):
        p = os.path.join(work, name)
        with open(p, "wb") as f:
            f.write(data)
        files[name] = p
    box = lambda kind, body=b"": struct.pack(">I", 8 + len(body)) + kind + body
    put("empty0.bin", b"")
    put("zeros.mp4", b"\0" * 5000)
    put("imkh.mp4", b"IMKH" + b"\1" * 36 + b"\0\0\1\xba" + b"\0" * 100)
    put("ff1.bin", b"\xff")
    put("ff2.mp4", b"\xff\xfb\x90\x00" + b"\x11" * 100)
    put("adts.mp4", b"\xff\xf1\x50\x80" + b"\x22" * 100)
    put("id3.mp4", b"ID3\x04\0\0\0\0\0\0" + b"\x33" * 50)
    put("ts.mp4", b"".join(b"\x47" + bytes(187) for _ in range(5)))
    put("ps.mp4", b"\x01\x02" * 10 + b"\0\0\1\xba" + b"\x44" * 100)
    put("h264.mp4", b"\x09\x09\0\0\1\x67" + b"\x55" * 30)
    put("hevc.mp4", b"\x09\x09\0\0\1\x40" + b"\x55" * 30)
    put("nal_late.mp4", b"\x09" * 5000 + b"\0\0\1\x67")
    put("unknown.mp4", b"hello world, not media at all" * 20)
    put("mp4_moov.mp4", box(b"ftyp", b"isom\0\0\0\0") + box(b"moov", b"\0" * 20) + box(b"mdat", b"\x66" * 40))
    put("mp4_nomoov.mp4", box(b"ftyp", b"isom\0\0\0\0") + box(b"mdat", b"\x66" * 40) + box(b"free"))
    put("mp4_big.mp4", box(b"ftyp", b"isom") + struct.pack(">I", 1) + b"mdat" + struct.pack(">Q", 32) + b"\0" * 16 + box(b"moov"))
    put("mp4_zero.mp4", box(b"ftyp", b"isom") + struct.pack(">I", 0) + b"mdat" + b"\0" * 30)
    put("mp4_bad.mp4", box(b"ftyp", b"isom") + struct.pack(">I", 4) + b"mdat" + b"\0" * 30)
    put("mp4_junk.mp4", box(b"ftyp", b"isom") + b"\0\0\0\x10\x01\x02\x03\x04" + b"\0" * 30)
    put("mp4_short.mp4", box(b"ftyp", b"isom") + b"\0\0\0\x01mdat\0\0")
    put("mdat_first.mp4", box(b"mdat", b"\x01" * 9) + box(b"moov"))
    return files


def write_wavs(work, rng):
    """Generated WAVs for quality, frames, soundfile's reads and the copies."""
    sr = 16000
    t = np.arange(sr * 25) / sr
    clips = [sf.read(p, dtype="float32")[0] for p in speech_clips(6)]
    speech = np.concatenate(clips)[: sr * 25].astype(np.float64)
    speech = np.pad(speech, (0, max(0, sr * 25 - len(speech))))
    w = {}
    def put(name, x, rate=sr, subtype="PCM_16"):
        p = os.path.join(work, name)
        sf.write(p, x, rate, subtype=subtype)
        w[name] = p
    put("speech.wav", speech * 0.8)
    put("noise.wav", rng.standard_normal(sr * 12) * 0.1)
    noisy = speech * 0.5 + 0.05 * rng.standard_normal(len(speech))
    put("noisy.wav", noisy)
    clipped = np.clip(speech * 6, -1, 1)
    put("clipped.wav", clipped)
    clicky = speech * 0.5
    for at in rng.integers(100, len(clicky) - 100, 60):
        clicky[at:at + int(rng.integers(1, 4))] += rng.choice([-0.6, 0.6])
    put("clicks.wav", np.clip(clicky, -1, 1))
    for f0 in (50, 60):
        hum = sum(a * np.sin(2 * np.pi * f0 * k * t) for k, a in ((1, 0.05), (2, 0.03), (3, 0.02), (4, 0.01)))
        put(f"hum{f0}.wav", speech * 0.5 + hum)
    put("silence.wav", np.zeros(sr * 3))
    put("dc.wav", speech * 0.3 + 0.2)
    put("tiny.wav", rng.standard_normal(5) * 0.1)
    put("short.wav", rng.standard_normal(799) * 0.1)
    put("subnfft.wav", rng.standard_normal(8191) * 0.1)
    put("empty.wav", np.zeros(0))
    put("stereo.wav", np.stack([speech, np.roll(speech, 300) * 0.5], axis=1) * 0.7)
    put("stereo3.wav", np.stack([speech, speech * 0.3, -speech * 0.2], axis=1) * 0.7)
    x44 = np.interp(np.arange(int(len(speech) * 44100 / sr)) * sr / 44100, np.arange(len(speech)), speech)
    put("speech44k.wav", x44 * 0.7, 44100)
    put("speech8k.wav", speech[::2] * 0.7, 8000)
    put("float.wav", (speech * 0.7).astype(np.float32), subtype="FLOAT")
    put("double.wav", speech * 0.7, subtype="DOUBLE")
    put("pcm24.wav", speech * 0.7, subtype="PCM_24")
    put("pcm32.wav", speech * 0.7, subtype="PCM_32")
    put("u8.wav", speech * 0.7, subtype="PCM_U8")
    put("loudfloat.wav", (speech * 3).astype(np.float32), subtype="FLOAT")
    nanf = (speech * 0.5).astype(np.float32)
    nanf[1000:1010] = np.nan
    put("nan.wav", nanf, subtype="FLOAT")
    # a streamed WAV (ffmpeg to a pipe: sizes left unknown), one cut short, extra chunks, odd sizes
    piped = subprocess.run(["ffmpeg", "-hide_banner", "-v", "error", "-i", w["speech.wav"], "-t", "3", "-f", "wav", "-"],
                           capture_output=True).stdout
    p = os.path.join(work, "streamed.wav")
    open(p, "wb").write(piped)
    w["streamed.wav"] = p
    full = open(w["noise.wav"], "rb").read()
    p = os.path.join(work, "truncated.wav")
    open(p, "wb").write(full[: len(full) // 2 + 1])
    w["truncated.wav"] = p
    pcm = (speech[: sr * 2] * 8000).astype("<i2").tobytes()
    fmt = struct.pack("<HHIIHH", 1, 1, sr, sr * 2, 2, 16)
    def riff(chunks, riff_size=None):
        body = b"WAVE" + b"".join(chunks)
        return b"RIFF" + struct.pack("<I", len(body) if riff_size is None else riff_size) + body
    def chunk(cid, data, pad=True):
        return cid + struct.pack("<I", len(data)) + data + (b"\0" if pad and len(data) % 2 else b"")
    variants = {
        "chunks.wav": riff([chunk(b"LIST", b"INFOISFT\5\0\0\0Lavf\0"), chunk(b"fmt ", fmt), chunk(b"junk", b"abc"), chunk(b"data", pcm)]),
        "notclosed.wav": riff([chunk(b"fmt ", fmt), b"data" + struct.pack("<I", 0) + pcm], riff_size=8),
        "minus1.wav": riff([chunk(b"fmt ", fmt), b"data" + struct.pack("<I", 0xFFFFFFFF) + pcm]),
        "oddlen.wav": riff([chunk(b"fmt ", fmt), b"data" + struct.pack("<I", len(pcm) - 1) + pcm]),
        "nodata.wav": riff([chunk(b"fmt ", fmt), chunk(b"LIST", b"xx")]),
        "notwav.wav": b"RIFX" + b"\0" * 40,
        "fmtlong.wav": riff([chunk(b"fmt ", fmt + b"\0\0"), chunk(b"data", pcm)]),
    }
    for name, data in variants.items():
        p = os.path.join(work, name)
        open(p, "wb").write(data)
        w[name] = p
    return w


def whisper_archives(work):
    z = {}
    def put(name, members, suffix=".whisper"):
        p = os.path.join(work, name + suffix)
        with zipfile.ZipFile(p, "w") as f:
            for n, data in members:
                f.writestr(n, data)
        z[name] = p
    put("good", [("originalAudio", b"x" * 100), ("metadata.json", json.dumps({"originalMediaExtension": "m4a", "n": [1, 2.5, None]})), ("version", "1")])
    put("nometa", [("originalAudio", b"x")])
    put("emptymeta", [("metadata.json", b"")])
    put("badjson", [("metadata.json", b"{nope")])
    put("listmeta", [("metadata.json", b"[1, 2]")])
    put("bom", [("metadata.json", b"\xef\xbb\xbf{\"a\": 1}")])
    put("latin1", [("metadata.json", b"{\"a\": \"\xe9\"}")])
    put("many", [(f"m{i:03d}", b"") for i in range(70)])
    put("upper", [("metadata.json", b"{}")], suffix=".WHISPER")
    put("other", [("metadata.json", b"{}")], suffix=".zip")
    p = os.path.join(work, "notzip.whisper")
    open(p, "wb").write(b"not a zip")
    z["notzip"] = p
    z["missing"] = os.path.join(work, "missing.whisper")
    return z


def probe_texts(media):
    """ffprobe's JSON and ffmpeg -i's text for the real files, and mutations of them."""
    docs, texts = [], []
    for p in media.values():
        r = subprocess.run(["ffprobe", "-v", "error", "-print_format", "json", "-show_format", "-show_streams", p],
                           capture_output=True, text=True)
        if r.returncode == 0:
            docs.append(json.loads(r.stdout))
        texts.append(ff("-i", p).stderr)
    rng = random.Random(5)
    mutated = []
    for d in docs:
        for _ in range(6):
            e = json.loads(json.dumps(d))
            fmt, streams = e.get("format", {}), e.get("streams", [])
            choice = rng.randrange(12)
            if choice == 0:
                fmt["duration"] = rng.choice(["N/A", "", "0", "0.000000", None, "abc", "1e3", " 12.5 ", True, 7, 3.5, "inf", "1_000"])
            elif choice == 1 and streams:
                streams[0]["sample_rate"] = rng.choice(["44100", "N/A", "", "44100.5", 48000, 22050.7, None, True, "x", " 16000 ", "١٦٠٠٠"])
            elif choice == 2:
                fmt["bit_rate"] = rng.choice(["128000", "N/A", 64000.9, "1e5", None, False])
            elif choice == 3:
                e.pop("format", None)
            elif choice == 4:
                e["streams"] = []
            elif choice == 5 and streams:
                streams[0].pop("codec_type", None)
            elif choice == 6:
                fmt["tags"] = {"Creation_Time": "2020", "DATE": "2021", "creation_time": "2022", "com.apple.quicktime.creationdate": "2019"}
            elif choice == 7 and streams:
                streams[-1]["tags"] = {"date": "2001", "Title": "s"}
                streams[-1]["index"] = rng.choice([0, "7", None])
            elif choice == 8 and streams:
                streams[0]["disposition"] = rng.choice([{}, {"attached_pic": 1}, {"attached_pic": 0}, None, {"attached_pic": "0"}])
                streams[0]["codec_type"] = "video"
            elif choice == 9:
                fmt["tags"] = None
            elif choice == 10 and streams:
                streams[0]["duration"] = rng.choice(["2.5", "N/A", 0])
                fmt["duration"] = rng.choice(["0", None])
            else:
                e["format"] = {}
            mutated.append(e)
    weird = [{}, {"format": None, "streams": None}, {"streams": [{"codec_type": "audio"}]}, {"streams": "ab"},
             {"streams": [1]}, {"format": [1]}, {"format": {"tags": [1]}}, {"streams": 3}, [],
             {"streams": [{"codec_type": "video", "disposition": [1]}]},
             {"streams": [{"codec_type": "audio", "sample_rate": float("inf")}]},
             {"streams": [{"codec_type": "audio", "sample_rate": float("nan")}]}]
    more = ["", "Duration: 01:02:03.45, start", "Duration: 1:2:3.4.5", "  Stream #0:0: Audio: pcm_s16le, 16000 Hz, mono, s16",
            "Stream #0:1(eng): Video: h264\n    Stream #0:0: Audio: aac (LC), 48000 Hz, 5.1(side), fltp\n",
            "Input #0\n  Metadata:\n    date            : 2024\n    Encoder         : Lavf\n    creation_time   :  x y \n     deep: no\n",
            "Input #0\r\n  Metadata:\r\n    title           : crlf\r\n", "    a.b-c : v\n    a.b-c : second\n    ü : 1\n"]
    return docs + mutated + weird, texts + more


# --------------------------------------------------------------------------- #
# Comparisons by tolerance
# --------------------------------------------------------------------------- #
def close_dict(rel=1e-9):
    def check(p, r):
        if not isinstance(p, dict) or not isinstance(r, dict) or list(p) != list(r):
            return f"keys {list(p) if isinstance(p, dict) else p} vs {list(r) if isinstance(r, dict) else r}"
        for k in p:
            a, b = p[k], r[k]
            if type(a) is not type(b) and not (isinstance(a, float) and isinstance(b, float)):
                return f"{k}: {a!r} vs {b!r}"
            if isinstance(a, float):
                if math.isnan(a) and math.isnan(b):
                    continue
                if not (a == b or abs(a - b) <= rel * max(abs(a), abs(b), 1e-300)):
                    return f"{k}: {a!r} vs {b!r} (relative {abs(a - b) / max(abs(a), abs(b)):.1e})"
            elif a != b:
                return f"{k}: {a!r} vs {b!r}"
        return None
    return check


WORST = {}


def unrounded_close(p, r):
    """quality's unrounded figures: the same keys and types; floats within 1e-9 (relative), and the worst kept."""
    why = close_dict(1e-9)(p, r)
    if isinstance(p, dict) and isinstance(r, dict) and list(p) == list(r):
        for k in p:
            if isinstance(p[k], float) and isinstance(r[k], float) and not (math.isnan(p[k]) or math.isnan(r[k])):
                d = abs(p[k] - r[k]) / max(abs(p[k]), abs(r[k]), 1e-300)
                WORST[k] = max(WORST.get(k, 0.0), d)
    return why


# --------------------------------------------------------------------------- #
def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--quick", action="store_true", help="leave out the two 30-minute WAVs")
    ap.add_argument("--no-measure", action="store_true", help="leave out cathar's measurements")
    opts = ap.parse_args()
    if not os.path.exists(PROBE):
        sys.exit(f"build the probe first: {PROBE}")
    work = tempfile.mkdtemp(prefix="audio-parity-")
    rng = np.random.default_rng(1234)
    rep = Report()
    try:
        run_all(rep, work, rng, opts)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    total = sum(n for _, _, n, _ in rep.sections)
    same = sum(s for _, s, _, _ in rep.sections)
    print(f"\n{same}/{total} the same" + ("" if rep.ok() else "  (DIFFERENCES above)"))
    if WORST:
        print("quality, unrounded, largest relative differences: " + ", ".join(f"{k} {v:.1e}" for k, v in sorted(WORST.items())))
    sys.exit(0 if rep.ok() else 1)


def run_all(rep, work, rng, opts):
    media = make_media(work)
    crafted_files = crafted(work)
    wavs = write_wavs(work, rng)
    real_astats, real_silence = [], []
    for name in ("speech.wav", "noisy.wav", "silence.wav", "hum50.wav"):
        p = wavs[name]
        real_astats.append(ff("-i", p, "-af", A.ASTATS, "-f", "null", "-").stdout)
        for th, d in ((-35, 0.5), (-45, 1.5), (-60, 3.0)):
            r = ff("-i", p, "-af", f"silencedetect=noise={th}dB:d={d}", "-f", "null", "-")
            real_silence.append((r.stderr, A.duration(p)))

    # the prepare chain
    rep.check("level_filter, auto_lift",
              [("level_filter", [x]) for x in ["normal", "strong", "whisper", "off", "", "Normal", "auto"]]
              + [("auto_lift", [f, s]) for f in (None, -60.0, -45.5) for s in (None, -48.0, -48.0000001, -40.0, -40.0001, -30.0, -60.0)])
    texts = astats_texts(rng, real_astats)
    rep.check("noise_floor_from_astats, speech_level_from_astats (ffmpeg's and generated)",
              [("noise_floor_from_astats", [t]) for t in texts] + [("speech_level_from_astats", [t]) for t in texts])
    rep.check("speech_segments_from_silencedetect (ffmpeg's and generated)",
              [("speech_segments_from_silencedetect", [t, d]) for t, d in silencedetect_texts(rng, real_silence)])
    floors = [float(x) for x in rng.uniform(-95, 0, 200)] + [-64.0, -64.5, -39.0, -39.5, -60.0, -35.0, -63.99999, float("nan")]
    rep.check("the silence threshold and filter (pipeline.py's lines)",
              [("silence_filter", [f, c]) for f in floors for c in ("normal", "gentle", "x")])

    # timelines
    rep.check("TimeMap: call at/between junctions, inverse in gaps", timemap_cases(rng))
    rep.check("choose_split", split_cases(rng))
    rep.check("speech_pieces", pieces_cases(rng))

    # media metadata
    docs, ff_texts = probe_texts(media)
    rep.check("media_info (ffprobe JSON: real files, mutated, odd)", [("media_info", [d]) for d in docs])
    rep.check("media_info_from_ffmpeg (ffmpeg -i text: real files and crafted)", [("media_info_from_ffmpeg", [t]) for t in ff_texts])
    every = list(crafted_files.values()) + list(media.values()) + [os.path.join(work, "nope.mp4"), work]
    rep.check("sniff (crafted headers and real files)", [("sniff", [p]) for p in every])
    rep.check("mp4_boxes", [("mp4_boxes", [p, lim]) for p in every for lim in (400, 1)])
    files = list(wavs.values()) + list(media.values()) + [os.path.join(work, "nope.wav")]
    big = os.path.join(work, "big.bin")
    with open(big, "wb") as f:
        f.write(np.random.default_rng(3).integers(0, 256, 300_000, dtype=np.uint8).tobytes())
    files.append(big)
    rep.check("fs_info", [("fs_info", [p]) for p in files])
    rep.check("content_key (sizes given and not)", [("content_key", [p, s]) for p in files[:12] + [big] for s in (None, 10, 131072, 131073)])
    rep.check("audio_key (WAVs, streamed, odd, not WAVs)", [("audio_key", [p]) for p in files])
    z = whisper_archives(work)
    rep.check("archive_meta (.whisper zips)", [("archive_meta", [p]) for p in z.values()] + [("archive_meta", [wavs["speech.wav"]])])

    # soundfile: what's read, frames, duration
    readable = [p for n, p in wavs.items()] + [media["a.flac"]] + speech_clips(3) + [os.path.join(work, "nope.wav"), media["a.m4a"]]
    def raw_files(pa, ra):
        return [(pa[1], ra[1])]
    rep.check("frames, duration", [(n, [p]) for p in readable for n in ("frames", "duration")])
    rep.check("soundfile's reads as float32 and int16 (every width, FLAC)",
              [("read_f32", [p, os.path.join(work, f"r{i}@OUT@.f32")]) for i, p in enumerate(readable)]
              + [("read_i16", [p, os.path.join(work, f"r{i}@OUT@.i16")]) for i, p in enumerate(readable)], files=raw_files)

    # the copies, byte for byte
    cases = []
    for k, name in enumerate(["speech.wav", "stereo.wav", "stereo3.wav", "speech44k.wav", "float.wav", "pcm24.wav", "empty.wav", "u8.wav"]):
        src = wavs[name]
        n = sf.info(src).frames
        sr = sf.info(src).samplerate
        for j in range(5):
            spans = []
            t = float(rng.uniform(-0.5, 1))
            for _ in range(int(rng.integers(0, 7))):
                a = t + float(rng.uniform(0, 3))
                spans.append([a, a + float(rng.choice([rng.uniform(0, 4), -0.1, 0.0, 1 / 3]))])
                t = a + 1
            if j == 0:
                spans = [[0.0, n / sr + 5]]
            cases.append(("cut_spans", [src, spans, os.path.join(work, f"cut{k}_{j}@OUT@.wav")]))
            pieces, t = [], 0
            for _ in range(int(rng.integers(0, 7))):
                a = t + int(rng.integers(0, sr))
                pieces.append([a, a + int(rng.choice([rng.integers(0, 3 * sr), 0, -5]))])
                t = a
            if j == 1:
                pieces = [[0, n], [n, n + 10]]
            if j == 2:
                pieces = [[n - 3, n + 100]]
            cases.append(("write_pieces", [src, os.path.join(work, f"pc{k}_{j}@OUT@.wav"), pieces]))
    cases.append(("cut_spans", [wavs["speech.wav"], [[0.5, 1.0], [float("nan"), 2.0]], os.path.join(work, "cutnan@OUT@.wav")]))
    cases.append(("cut_spans", [wavs["speech.wav"], [[0.5, 1.0]], os.path.join(work, "cutflac@OUT@.flac")]))
    cases.append(("write_pieces", [wavs["speech.wav"], os.path.join(work, "pcneg@OUT@.wav"), [[-5, 10]]]))
    def copies(pa, ra):
        outs = lambda args, tag: [x for x in args if isinstance(x, str) and tag in x]
        return list(zip(outs(pa, ".py."), outs(ra, ".rs.")))
    rep.check("cut_spans, write_pieces (byte for byte)", cases, files=copies)

    # quality
    qfiles = [p for n, p in wavs.items() if n not in ("notwav.wav", "nodata.wav")] + speech_clips(12) + [media["a.flac"]]
    if not opts.quick:
        qfiles += [p for p in LONG if os.path.exists(p)]
    t0 = time.time()
    rep.check("quality (rounded, as stored)", [("quality", [p]) for p in qfiles])
    rep.check("quality (unrounded figures, within 1e-9)", [("quality_unrounded", [p]) for p in qfiles], close=unrounded_close)
    print(f"       (quality: {len(qfiles)} files, {time.time() - t0:.0f} s both sides)")
    sigs = []
    for i in range(40):
        x = rng.standard_normal(int(rng.integers(0, 5000))) * 0.01
        for at in rng.integers(0, max(1, len(x)), 5):
            x[at:at + int(rng.integers(1, 6))] += rng.choice([-0.5, 0.5, 0.985, 0.03])
        p = os.path.join(work, f"clk{i}.f64")
        x.astype(np.float64).tofile(p)
        sigs.append(("clicks", [p, int(rng.choice([16000, 8000, 44100, 300]))]))
    rep.check("_clicks", sigs)

    # the plan
    rep.check("parse_steps, plan_steps, dsp_filter, model_steps (every option)", steps_cases(rng))
    rep.check("prep.py: clean, values, flags", prep_cases(rng))
    rep.check("fit_length", [("fit_length", [[1.0, 2.0, 3.0], n]) for n in (0, 2, 3, 5)] + [("fit_length", [[], 2])])
    # preflight: the explicit steps as preflight.explicit_steps finds them; one that can't run stops the run
    # with the original's words (here only audiosep can't: the reason is this build's)
    specs = ["auto", "off", "", "declip", "NR, dereverb:wpe", "bogus", "isolate:4s", "declip, audiosep:speech"]
    rows = probe([["preflight", [e]] for e in specs])
    bad = []
    for e, (k, v) in zip(specs, rows):
        try:
            steps = PF.explicit_steps(SimpleNamespace(enhance=e))
        except Exception as err:
            if (k, v) != ("err", [type(err).__name__, str(err)]):
                bad.append(f"{e!r}: {k} {v}")
            continue
        if "audiosep" in steps:
            ok = k == "err" and v[0] == "SystemExit" and v[1].startswith("enhance step audiosep can't run: ")
        else:
            ok = k == "ok" and list(v) == list(A.DSP_STEPS) + ["gtcrn", "lavasr", "vocals", "isolate", "audiosep", "dereverb"]
        if not ok:
            bad.append(f"{e!r}: {k} {v}")
    print(f"{'same  ' if not bad else 'DIFFER'} {'preflight: explicit steps, SystemExit for one that cannot run':58s} {len(specs) - len(bad)}/{len(specs)}")
    for b in bad:
        print("  " + b)
    rep.sections.append(("preflight", len(specs) - len(bad), len(specs), bad))

    # resample against python-soxr
    res = []
    for i, (a, b) in enumerate([(48000, 16000), (44100, 16000), (16000, 48000), (22050, 16000), (8000, 16000), (16000, 8000), (32000, 16000), (16000, 6800)]):
        for n in (0, 1, 2, 999, 48000 + i, int(rng.integers(1000, 200000))):
            x = (rng.standard_normal(n) * 0.2).astype(np.float32)
            if n > 2000 and i % 2 == 0:
                x[: len(x) // 2] = np.sin(2 * np.pi * 440 * np.arange(len(x) // 2) / a).astype(np.float32) * 0.5
            p = os.path.join(work, f"rs{i}_{n}.f32")
            x.tofile(p)
            res.append(("resample", [p, a, b]))
    rows = probe(res)
    worst, bad = 0.0, []
    for (n, args), (k, v) in zip(res, rows):
        want = len(A.resample(np.fromfile(args[0], np.float32), args[1], args[2]))
        got_x = np.fromfile(args[0] + ".out", np.float32) if k == "ok" else None
        want_x = np.asarray(A.resample(np.fromfile(args[0], np.float32), args[1], args[2]), np.float32)
        if k != "ok" or v != want or got_x is None or len(got_x) != len(want_x):
            bad.append(f"{args[1:]}: {k} {v} vs {want}")
            continue
        if len(want_x):
            worst = max(worst, float(np.abs(got_x - want_x).max()))
    ok = not bad and worst < 1e-5
    print(f"{'same  ' if ok else 'DIFFER'} {'resample vs python-soxr (lengths exact; samples)':58s} {len(res) - len(bad)}/{len(res)}  largest difference {worst:.1e}")
    rep.sections.append(("resample", len(res) - len(bad), len(res), bad if not ok else []))

    # the tools
    ffdir = os.path.dirname(shutil.which("ffmpeg") or "/usr/bin/ffmpeg")
    settings = ["", shutil.which("ffmpeg") or "", ffdir, "ffmpeg", "/nonexistent/ffmpeg", "~/nothing-here", "  "]
    rep.check("ffmpeg_exe, ffprobe_exe, need_ffmpeg, tool_report, probe_cmd",
              [(n, [s]) for s in settings for n in ("ffmpeg_exe", "ffprobe_exe", "need_ffmpeg", "tool_report")]
              + [("probe_cmd", [wavs["speech.wav"], s]) for s in settings])
    cmds = [(["sh", "-c", "printf 'a\\r\\nb\\rc'; printf 'e1\\ne2\\n\\n e3 \\n' >&2; exit 3"], c) for c in (True, False)]
    cmds += [(["sh", "-c", "echo ok"], True), (["sh", "-c", "kill -9 $$"], True), (["no-such-program-x"], True),
             (["sh", "-c", "printf '\\377\\376 bad utf8'"], False)]
    rep.check("run", [("run", [c, k]) for c, k in cmds])

    # rescue (untrunc through a stand-in script that copies the reference)
    rdir = os.path.join(work, "cam", "day1")
    os.makedirs(rdir)
    os.makedirs(os.path.join(work, "cam", "day2"))
    shutil.copy(media["v.mp4"], os.path.join(rdir, "good1.mp4"))
    shutil.copy(media["v.mp4"], os.path.join(work, "cam", "day2", "good2.mp4"))
    full = open(media["v.mp4"], "rb").read()
    cut = full[: full.find(b"moov") - 4] if b"moov" in full else full[: len(full) // 2]
    if b"moov" in cut:
        cut = full[:400]
    open(os.path.join(rdir, "broken.mp4"), "wb").write(cut)
    rescue_files = {"imkh": None, "ps": media.get("v.mpg"), "ts": media.get("v.ts"), "adts": media.get("a.aac"),
                    "mp3": media.get("a.mp3"), "h264": media.get("v.h264"), "hevc": media.get("v.hevc")}
    cases = []
    for kind, src in rescue_files.items():
        if src is None:
            continue
        p = os.path.join(work, f"as_{kind}.mp4")
        shutil.copy(src, p)
        cases.append(p)
    imkh = os.path.join(work, "cam_imkh.mp4")
    open(imkh, "wb").write(b"IMKH" + b"\0" * 36 + open(media["v.mpg"], "rb").read())
    cases += [imkh, crafted_files["zeros.mp4"], crafted_files["unknown.mp4"], crafted_files["mp4_moov.mp4"],
              os.path.join(rdir, "broken.mp4")]
    def tmpdirs(tag):
        d = os.path.join(work, f"tmp{tag}")
        os.makedirs(d, exist_ok=True)
        return d
    def norm(v, args):
        if isinstance(v, list) and len(v) == 3 and isinstance(v[1], str):
            v = [v[0], v[1].replace(args[1], "<tmp>"), v[2]]
        return v
    os.environ.pop("PYTTS_UNTRUNC", None)
    for t in (".py", ".rs"):
        tmpdirs(t)
    rep.check("rescue (every kind; no untrunc)", [("rescue", [p, os.path.join(work, "tmp@OUT@"), ""]) for p in cases],
              normalize=norm)
    fake = os.path.join(work, "untrunc.sh")
    open(fake, "w").write('#!/bin/sh\ncp "$1" "$2_fixed.mp4"\n')
    os.chmod(fake, 0o755)
    os.environ["PYTTS_UNTRUNC"] = fake
    for t in (".py", ".rs"):
        shutil.rmtree(os.path.join(work, f"tmp{t}"), ignore_errors=True)
        tmpdirs(t)
    rep.check("rescue (an unfinished MP4 rebuilt by untrunc)", [("rescue", [os.path.join(rdir, "broken.mp4"), os.path.join(work, "tmp@OUT@"), ""])],
              normalize=norm)
    os.environ.pop("PYTTS_UNTRUNC", None)

    # restore: GTCRN through run_steps
    cache = os.path.join(work, "cache")
    os.makedirs(os.path.join(cache, "models"))
    if os.path.exists(GTCRN):
        os.symlink(GTCRN, os.path.join(cache, "models", "gtcrn_simple.onnx"))
        n48 = os.path.join(work, "noisy48.wav")
        ff("-i", wavs["noisy.wav"], "-ar", "48000", "-c:a", "pcm_s16le", n48)
        cases = [("run_steps", [wavs["noisy.wav"], os.path.join(work, "rs_a@OUT@.wav"), ["gtcrn"], cache, None]),
                 ("run_steps", [n48, os.path.join(work, "rs_b@OUT@.wav"), ["gtcrn"], cache, None]),
                 ("run_steps", [wavs["stereo.wav"], os.path.join(work, "rs_c@OUT@.wav"), ["declip", "gtcrn"], cache, None]),
                 ("run_steps", [wavs["loudfloat.wav"], os.path.join(work, "rs_d@OUT@.wav"), [], cache, None]),
                 ("run_steps", [wavs["tiny.wav"], os.path.join(work, "rs_e@OUT@.wav"), ["gtcrn"], cache, None])]
        def steps_close(p, r):
            return None if p == r else f"{p} vs {r}"
        rep.check("restore.run_steps with GTCRN (the report)", cases, close=steps_close)
        worst, bad = 0, []
        for n, args in cases:
            a, b = side(args, ".py")[1], side(args, ".rs")[1]
            xa, xb = sf.read(a, dtype="int16")[0].astype(np.int32), sf.read(b, dtype="int16")[0].astype(np.int32)
            if xa.shape != xb.shape:
                bad.append(f"{os.path.basename(a)}: {xa.shape} vs {xb.shape}")
                continue
            if xa.size:
                d = int(np.abs(xa - xb).max())
                worst = max(worst, d / max(1, int(np.abs(xa).max())))
        ok = not bad and worst < 1e-3
        print(f"{'same  ' if ok else 'DIFFER'} {'restore.run_steps with GTCRN (the audio, within 1e-3 of the peak)':58s} {len(cases) - len(bad)}/{len(cases)}  largest {worst:.1e} of the peak")
        rep.sections.append(("run_steps audio", len(cases) - len(bad), len(cases), bad if not ok else []))

    if not opts.no_measure:
        measure_cathar(work, wavs, cache)


# --------------------------------------------------------------------------- #
# cathar's steps, measured (not parity: what each does to damaged speech)
# --------------------------------------------------------------------------- #
def si_sdr(ref, est):
    n = min(len(ref), len(est))
    ref, est = np.asarray(ref[:n], np.float64), np.asarray(est[:n], np.float64)
    a = np.dot(est, ref) / max(np.dot(ref, ref), 1e-20)
    e = est - a * ref
    return 10 * np.log10(max(np.dot(a * ref, a * ref), 1e-20) / max(np.dot(e, e), 1e-20))


def lsd(ref, est, sr, lo, hi):
    """Log-spectral distance (dB) between two signals over [lo, hi] Hz."""
    n = min(len(ref), len(est))
    def spec(x):
        frames = np.lib.stride_tricks.sliding_window_view(x[:n], 1024)[::512] * np.hanning(1024)
        return np.abs(np.fft.rfft(frames, axis=1)) ** 2 + 1e-12
    f = np.fft.rfftfreq(1024, 1 / sr)
    band = (f >= lo) & (f <= hi)
    d = 10 * np.log10(spec(ref)[:, band]) - 10 * np.log10(spec(est)[:, band])
    return float(np.mean(np.sqrt(np.mean(d ** 2, axis=1))))


def measure_cathar(work, wavs, cache):
    print("\ncathar's steps on damaged LibriSpeech (16 kHz, 25 s), next to ffmpeg's filter or GTCRN:")
    rng = np.random.default_rng(99)
    sr = 16000
    clean = sf.read(wavs["speech.wav"], dtype="float32")[0].astype(np.float64)
    def save(name, x, subtype="PCM_16"):
        p = os.path.join(work, name)
        sf.write(p, x, sr, subtype=subtype)
        return p
    def port(src, steps, hum=None):
        out = src + "." + "_".join(s.replace(":", "-") for s in steps) + ".wav"
        t = time.time()
        r = probe([["run_steps", [src, out, steps, cache, None, hum]]])[0]
        dt = time.time() - t
        if r[0] != "ok":
            return None, r[1], dt
        y, rate = sf.read(out, dtype="float64")
        return y, rate, dt
    def ffmpeg_filter(src, flt):
        out = src + ".ff.wav"
        t = time.time()
        ff("-i", src, "-af", flt, "-c:a", "pcm_f32le", out)
        return sf.read(out, dtype="float64")[0], time.time() - t
    rows = []
    # clicks
    x = clean * 0.5
    y = x.copy()
    for at in rng.integers(100, len(y) - 100, 200):
        y[at:at + int(rng.integers(1, 4))] += rng.choice([-0.4, 0.4])
    p = save("m_clicks.wav", y)
    yf, tf = ffmpeg_filter(p, A.dsp_filter(["declick"], {}))
    yc, _, tc = port(p, ["declick:cathar"])
    rows.append(("declick", "SI-SDR vs the clean speech", si_sdr(x, y), ("ffmpeg adeclick", si_sdr(x, yf), tf), ("cathar declick", si_sdr(x, yc) if yc is not None else None, tc)))
    # clipping at full scale
    ref = clean * (1.6 / max(1e-9, np.abs(clean).max()))
    y = np.clip(ref, -0.999, 0.999)
    p = save("m_clip.wav", y)
    yf, tf = ffmpeg_filter(p, A.dsp_filter(["declip"], {}))
    yc, _, tc = port(p, ["declip:cathar"])
    rows.append(("declip", f"SI-SDR vs the unclipped speech ({100 * np.mean(np.abs(ref) >= 0.999):.1f}% clipped)", si_sdr(ref, y), ("ffmpeg adeclip", si_sdr(ref, yf), tf), ("cathar declip", si_sdr(ref, yc) if yc is not None else None, tc)))
    # hum
    t = np.arange(len(clean)) / sr
    x = clean * 0.5
    hum = sum(a * np.sin(2 * np.pi * 50 * k * t + k) for k, a in ((1, 0.08), (2, 0.04), (3, 0.03), (4, 0.02)))
    p = save("m_hum.wav", x + hum)
    yf, tf = ffmpeg_filter(p, A.dsp_filter(["dehum"], {"hum_hz": 50.0}))
    yc, _, tc = port(p, ["dehum:cathar"], 50.0)
    ya, _, ta = port(p, ["dehum:cathar"], None)
    rows.append(("dehum", "SI-SDR vs the clean speech", si_sdr(x, x + hum), ("ffmpeg bandreject x4", si_sdr(x, yf), tf), ("cathar dehum (50 Hz)", si_sdr(x, yc) if yc is not None else None, tc), ("cathar dehum (finds it)", si_sdr(x, ya) if ya is not None else None, ta)))
    # noise: isolate / vocals vs GTCRN
    x = clean * 0.5
    noise = rng.standard_normal(len(x))
    noise *= np.sqrt(np.mean(x ** 2) / np.mean(noise ** 2) / 10 ** (5 / 10))
    p = save("m_noise.wav", x + noise)
    yg, _, tg = port(p, ["gtcrn"])
    yi, _, ti = port(p, ["isolate"])
    rows.append(("isolate/vocals", "SI-SDR vs the clean speech (white noise at 5 dB)", si_sdr(x, x + noise), ("GTCRN", si_sdr(x, yg) if yg is not None else None, tg), ("cathar voice_isolate", si_sdr(x, yi) if yi is not None else None, ti)))
    chords = sum(np.sin(2 * np.pi * f * t) for f in (220, 277.2, 329.6, 440)) * (0.5 + 0.5 * np.sin(2 * np.pi * 0.5 * t))
    chords *= np.sqrt(np.mean(x ** 2) / np.mean(chords ** 2) / 10 ** (5 / 10))
    p = save("m_music.wav", x + chords)
    yg, _, tg = port(p, ["gtcrn"])
    yi, _, ti = port(p, ["vocals"])
    rows.append(("isolate/vocals", "SI-SDR vs the clean speech (chords at 5 dB)", si_sdr(x, x + chords), ("GTCRN", si_sdr(x, yg) if yg is not None else None, tg), ("cathar voice_isolate", si_sdr(x, yi) if yi is not None else None, ti)))
    # bandwidth: low-passed at 4 kHz, extended, compared over 4-8 kHz with the full-band original
    lp = os.path.join(work, "m_lp.wav")
    ff("-i", save("m_full.wav", clean * 0.5), "-af", "lowpass=f=3800,lowpass=f=3800,lowpass=f=3800", "-c:a", "pcm_s16le", lp)
    ylp = sf.read(lp, dtype="float64")[0]
    yb, rb, tb = port(lp, ["lavasr"])
    yb16 = A.resample(np.asarray(yb, np.float32), rb, sr) if yb is not None else None
    rows.append(("lavasr", "log-spectral distance over 4-8 kHz to the full-band speech (dB, lower is better; 4 kHz low-passed)", lsd(clean * 0.5, ylp, sr, 4000, 8000), ("cathar bandwidth_extend", lsd(clean * 0.5, yb16, sr, 4000, 8000) if yb16 is not None else None, tb)))
    # reverb: a synthetic room (exponential decay, RT60 0.5 s)
    n = int(0.6 * sr)
    rir = rng.standard_normal(n) * np.exp(-6.9 * np.arange(n) / (0.5 * sr))
    rir[0] = 1.0
    x = clean * 0.3
    wet = np.convolve(x, rir)[: len(x)]
    wet *= 0.5 / np.abs(wet).max()
    p = save("m_reverb.wav", wet)
    yd, _, td = port(p, ["dereverb"])
    yw, _, tw = port(p, ["dereverb:wpe"])
    rows.append(("dereverb", "SI-SDR vs the dry speech (RT60 0.5 s)", si_sdr(x, wet), ("cathar dereverb (strength 2)", si_sdr(x, yd) if yd is not None else None, td), ("cathar WPE", si_sdr(x, yw) if yw is not None else None, tw)))
    secs = len(clean) / sr
    for step, what, before, *others in rows:
        print(f"  {step:15s} {what}: damaged {before:6.2f}")
        for label, value, dt in others:
            v = "failed" if value is None else f"{value:6.2f}"
            print(f"  {'':15s}   {label:26s} {v}   ({secs / max(dt, 1e-9):5.0f}x real time)")


if __name__ == "__main__":
    main()
