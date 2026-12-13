"""Audio plumbing: the prepare chain, timelines, media metadata, quality measurements and the DSP half
of restoration. numpy / soundfile are imported inside functions so `pytts --help` needs neither."""

import bisect
import hashlib
import json
import math
import os
import re
import shutil
import subprocess
import time
import zipfile
from pathlib import Path
from typing import Any, Callable, Dict, Iterable, List, Optional, Sequence, Tuple

from . import tools

# --------------------------------------------------------------------------- #
# Prepare: denoise -> noise floor -> silence removal -> level
# --------------------------------------------------------------------------- #
SR = 16000
FRAME = 160                # 10 ms; segment boundaries snap to this grid
MIN_SILENCE_S = 1.5        # only cut pauses at least this long
PAD_S = 0.4                # speech kept on each side of a cut
NOISE_MARGIN_DB = 4        # silence threshold = measured peak noise floor + margin
THRESH_FLOOR_DB, THRESH_CEIL_DB = -60, -35
# afftdn delays its output by exactly 400 samples at 16 kHz; trim that and pad the
# tail so den/enh stay sample-aligned with the source.
DENOISE = ("highpass=f=80,lowpass=f=7600,afftdn=nr=15:nf=-45:tn=1,"
           "atrim=start_sample=400,asetpts=N/SR/TB,apad=pad_len=400")
# speechnorm expands quiet half-cycles up to e x (~+18 dB), which lifts whispers without
# pumping loud speakers; it runs after denoise so noise isn't lifted with it, and after
# silence detection because once room tone is lifted nothing reads as silent.
LEVEL = "speechnorm=e=8:r=0.0001:l=1,alimiter=limit=0.95:level=false:latency=1"
# how far quiet voices are lifted (speechnorm's expansion: normal ~+18 dB, strong ~+24, whisper ~+30)
LIFTS = {"normal": 8, "strong": 16, "whisper": 30}
# the silence cut: how far above the room's noise a sound must be to count as speech (dB), and the shortest pause
# cut (s); gentle cuts only long, clearly silent pauses, so whispers stay
SILENCE = {"normal": (NOISE_MARGIN_DB, MIN_SILENCE_S), "gentle": (1.5, 3.0)}


def level_filter(lift: str) -> Optional[str]:
    """The -af chain that lifts quiet voices this much (None: off), a limiter after it so nothing clips."""
    e = LIFTS.get(lift)
    return f"speechnorm=e={e}:r=0.0001:l=1,alimiter=limit=0.95:level=false:latency=1" if e else None


def auto_lift(floor: Optional[float], speech: Optional[float]) -> str:
    """How much to lift for `level: auto`: whisper when the speech is within 12 dB of the room's noise, strong
    within 20 (far voices, a phone in a pocket), else normal."""
    if floor is None or speech is None:
        return "normal"
    gap = speech - floor
    return "whisper" if gap < 12 else "strong" if gap < 20 else "normal"


def speech_level_from_astats(stdout: str) -> Optional[float]:
    """90th percentile of 50 ms peak levels ~ how loud the speech is (the noise floor is the 10th)."""
    vals = sorted(float(v) for v in re.findall(r"Peak_level=(-?[\d.]+|-inf)", stdout) if v != "-inf")
    return vals[len(vals) * 9 // 10] if vals else None
ASTATS = ("asetnsamples=n=800:p=0,astats=metadata=1:reset=1:measure_overall=none:measure_perchannel=Peak_level,"
          "ametadata=print:key=lavfi.astats.1.Peak_level:file=-")
# ffmpeg's words for "this file has no audio to decode" (video-only recordings and the like)
NO_AUDIO = re.compile(r"does not contain any stream|matches no streams|no audio stream", re.IGNORECASE)
WHISPER_AUDIO_MEMBER = "originalAudio"


def noise_floor_from_astats(stdout: str) -> Optional[float]:
    """10th percentile of 50 ms peak levels ~ room tone after denoise. Peak, not RMS:
    silencedetect compares per-sample amplitude, and noise peaks sit 5-10 dB above RMS."""
    vals = sorted(float(v) for v in re.findall(r"Peak_level=(-?[\d.]+|-inf)", stdout) if v != "-inf")
    return vals[len(vals) // 10] if vals else None


def speech_segments_from_silencedetect(stderr: str, total: float) -> List[Tuple[float, float]]:
    """Speech spans = complement of detected silences, keeping PAD_S of speech each side."""
    starts = [float(x) for x in re.findall(r"silence_start: (-?[\d.]+)", stderr)]
    ends = [float(x) for x in re.findall(r"silence_end: ([\d.]+)", stderr)]
    ends += [total] * (len(starts) - len(ends))   # trailing silence runs to EOF
    segs, cur = [], 0.0
    for s, e in zip(starts, ends):
        s, e = max(0.0, s + PAD_S), e - PAD_S
        if s > cur:
            segs.append((cur, s))
        cur = max(cur, e)
    if cur < total:
        segs.append((cur, total))

    def snap(t: float) -> float:
        return min(round(t * SR / FRAME) * FRAME, round(total * SR)) / SR

    return [(snap(a), snap(b)) for a, b in segs if snap(b) - snap(a) > 0.05]


# --------------------------------------------------------------------------- #
# Timeline: whisper hears compacted audio; subtitles need the original clock
# --------------------------------------------------------------------------- #
class TimeMap:
    """Piecewise map from a compacted timeline (pieces of a source laid back to back) to the
    source's timeline. No pieces = identity."""

    def __init__(self, pieces: Iterable[Tuple[float, float]]):
        self.dst: List[float] = []
        self.src: List[float] = []
        self.len: List[float] = []
        t = 0.0
        for a, b in pieces:
            if b > a:
                self.dst.append(t)
                self.src.append(a)
                self.len.append(b - a)
                t += b - a
        self.total = t

    def __call__(self, t: float, end: bool = False) -> float:
        if not self.dst:
            return t
        # On a junction, a start belongs to the next piece and an end to the previous one, so a
        # subtitle never stretches across a pause that was cut out.
        i = (bisect.bisect_left if end else bisect.bisect_right)(self.dst, t) - 1
        i = min(max(i, 0), len(self.dst) - 1)
        return self.src[i] + min(max(t - self.dst[i], 0.0), self.len[i])

    def inverse(self, t: float) -> float:
        """Compacted time of source time t (inside a removed gap: where the next piece starts)."""
        if not self.dst:
            return t
        i = bisect.bisect_right(self.src, t) - 1
        if i < 0:
            return 0.0
        if t <= self.src[i] + self.len[i]:
            return self.dst[i] + (t - self.src[i])
        return self.dst[i + 1] if i + 1 < len(self.dst) else self.total


def speech_pieces(spans: Optional[Sequence[Tuple[int, int]]], start: int, end: int) -> List[Tuple[int, int]]:
    """Sample ranges of [start, end) to transcribe: the VAD spans clipped to it, or all of it."""
    if spans is None:
        return [(start, end)] if end > start else []
    out = []
    for a, b in spans:
        a, b = max(a, start), min(b, end)
        if b > a:
            out.append((a, b))
    return out


SPLIT_WINDOW = (0.8, 1.25)  # the probe cut may move this far (x probe length) to land on a pause


def choose_split(target: int, total: int, cuts: Iterable[int]) -> int:
    """Where to end the language probe: the pause nearest `target` (samples) inside SPLIT_WINDOW,
    else `target` itself. Cutting mid-word garbles the last probe line and the first tail line."""
    lo, hi = target * SPLIT_WINDOW[0], target * SPLIT_WINDOW[1]
    near = [c for c in cuts if lo <= c <= hi and 0 < c < total]
    return int(min(near, key=lambda c: abs(c - target))) if near else min(target, total)


# --------------------------------------------------------------------------- #
# Tools
# --------------------------------------------------------------------------- #
class ToolMissing(RuntimeError):
    """A program pytts needs isn't installed, or pytts can't find it. The message says how to fix it."""


FFMPEG_MISSING = ("pytts can't find ffmpeg, which it uses to read and convert audio. Install it (macOS: brew install "
                  "ffmpeg; Debian or Ubuntu: sudo apt install ffmpeg; Windows: winget install ffmpeg), or set where it "
                  "is in Settings > Audio > ffmpeg. Then try again.")


def ffmpeg_exe() -> Optional[str]:
    """Where the ffmpeg_path setting says, else on PATH, in the usual install folders (Homebrew, MacPorts, ~/.local/bin)
    or on the login shell's PATH (tools.find), else the static build in the imageio-ffmpeg wheel."""
    found = tools.find("ffmpeg")
    if found:
        return found
    return _imageio_ffmpeg()


def _imageio_ffmpeg() -> Optional[str]:
    import importlib
    try:
        import imageio_ffmpeg
    except ImportError:
        importlib.invalidate_caches()  # added since this process started (a run's preflight installs it)
        try:
            import imageio_ffmpeg
        except ImportError:
            return None
    try:
        return imageio_ffmpeg.get_ffmpeg_exe()
    except Exception:
        return None


def need_ffmpeg() -> str:
    """ffmpeg, or ToolMissing with what to do about it."""
    ff = ffmpeg_exe()
    if not ff:
        raise ToolMissing(FFMPEG_MISSING)
    return ff


def ffprobe_exe() -> Optional[str]:
    """The ffprobe next to a set ffmpeg, else one found like ffmpeg, else the one next to the ffmpeg in use."""
    set_to, _ = tools.from_setting("ffmpeg")
    if set_to:
        sibling = Path(set_to).with_name("ffprobe" + Path(set_to).suffix)
        if sibling.is_file():
            return str(sibling)
    found = tools.find("ffprobe")
    if found:
        return found
    ff = ffmpeg_exe()
    if ff:
        sibling = Path(ff).with_name("ffprobe" + Path(ff).suffix)
        if sibling.is_file():
            return str(sibling)
    return None


def tool_report() -> Dict[str, Any]:
    """ffmpeg and ffprobe: where they are and how they were found, for System and pytts doctor."""
    out: Dict[str, Any] = {}
    path, how = tools.locate("ffmpeg")
    if not path:
        own = _imageio_ffmpeg()
        path, how = (own, "pytts's own copy (imageio-ffmpeg)") if own else (None, how)
    _, bad = tools.from_setting("ffmpeg")
    out["ffmpeg"] = {"path": path, "how": how if path else "", "missing": None if path else FFMPEG_MISSING,
                     "setting": bad or None}
    probe = ffprobe_exe()
    out["ffprobe"] = {"path": probe, "missing": None if probe else "ffprobe wasn't found (pytts reads what ffmpeg -i "
                      "prints instead, which knows less about a file)"}
    return out


def run(cmd: List[str], check: bool = True) -> subprocess.CompletedProcess:
    from . import logs
    t = time.monotonic()
    p = subprocess.run(cmd, capture_output=True, text=True, errors="replace")
    logs.ran(cmd, time.monotonic() - t, p.returncode, p.stderr)
    if check and p.returncode != 0:
        tail = " | ".join([l for l in p.stderr.splitlines() if l.strip()][-2:])
        raise RuntimeError(f"{Path(cmd[0]).name} exit {p.returncode}: {tail}")
    return p


# --------------------------------------------------------------------------- #
# Media metadata ("capture everything the file already says about itself")
# --------------------------------------------------------------------------- #
def fs_info(path: Path) -> Dict[str, Any]:
    st = path.stat()
    return {"size": st.st_size, "mtime_ns": st.st_mtime_ns, "ctime_ns": st.st_ctime_ns,
            "birthtime": getattr(st, "st_birthtime", None)}


def content_key(path: Path, size: Optional[int] = None, chunk: int = 65536) -> str:
    """Same recording under another name or folder: size + first and last 64 KiB."""
    size = path.stat().st_size if size is None else size
    h = hashlib.sha1(str(size).encode())
    with open(path, "rb") as f:
        h.update(f.read(chunk))
        if size > 2 * chunk:
            f.seek(size - chunk)
            h.update(f.read(chunk))
    return h.hexdigest()


def audio_key(wav: Path, chunk: int = 1 << 20) -> str:
    """The sound itself, hashed: the samples of a decoded WAV (its data chunk, not the header ffmpeg writes), so the
    same recording re-tagged or in another container gets the same key while its bytes (content_key) differ."""
    import struct
    h = hashlib.sha1(b"pcm1")
    with open(wav, "rb") as f:
        head = f.read(12)
        if head[:4] != b"RIFF" or head[8:12] != b"WAVE":
            raise ValueError(f"{wav}: not a WAV")
        while True:
            hdr = f.read(8)
            if len(hdr) < 8:
                raise ValueError(f"{wav}: no data chunk")
            cid, size = hdr[:4], struct.unpack("<I", hdr[4:])[0]
            if cid == b"fmt ":
                h.update(f.read(size + (size & 1))[:16])  # format, channels, rate, bits
                continue
            if cid == b"data":
                left = size if size not in (0, 0xFFFFFFFF) else None  # streamed WAVs say 0 / -1: read to the end
                while left is None or left > 0:
                    buf = f.read(chunk if left is None else min(chunk, left))
                    if not buf:
                        break
                    h.update(buf)
                    if left is not None:
                        left -= len(buf)
                return h.hexdigest()
            f.seek(size + (size & 1), 1)


CREATED_TAGS = ("com.apple.quicktime.creationdate", "creation_time", "date", "creation_date", "recorded_date")


def media_info(doc: Dict[str, Any]) -> Dict[str, Any]:
    """The useful parts of ffprobe's JSON, plus every tag from the container and its streams."""
    fmt = doc.get("format") or {}
    streams = doc.get("streams") or []
    audio = next((s for s in streams if s.get("codec_type") == "audio"), {})
    tags: Dict[str, Any] = {}
    for k, v in (fmt.get("tags") or {}).items():
        tags[k] = v
    for s in streams:
        for k, v in (s.get("tags") or {}).items():
            tags.setdefault(k, v)
            tags[f"{s.get('codec_type', 'stream')}{s.get('index', '')}.{k}"] = v
    lowered = {k.lower(): v for k, v in tags.items()}
    created = next((lowered[k] for k in CREATED_TAGS if k in lowered), None)

    def num(v, cast=float):
        try:
            return cast(v) if v not in (None, "", "N/A") else None
        except (TypeError, ValueError):
            return None

    return {"duration": num(fmt.get("duration")) or num(audio.get("duration")),
            "format_name": fmt.get("format_name"), "codec": audio.get("codec_name"),
            "sample_rate": num(audio.get("sample_rate"), int), "channels": audio.get("channels"),
            "bit_rate": num(fmt.get("bit_rate"), int), "has_audio": bool(audio),
            "has_video": any(s.get("codec_type") == "video" and not (s.get("disposition") or {}).get("attached_pic")
                             for s in streams),
            "created": created, "tags": tags}


def media_info_from_ffmpeg(stderr: str) -> Dict[str, Any]:
    """Fallback when there's no ffprobe: what `ffmpeg -i` prints."""
    info: Dict[str, Any] = {"tags": {}}
    m = re.search(r"Duration: (\d+):(\d+):([\d.]+)", stderr)
    if m:
        info["duration"] = int(m[1]) * 3600 + int(m[2]) * 60 + float(m[3])
    m = re.search(r"Audio: (\w+)[^,\n]*, (\d+) Hz, ([^,\n]+)", stderr)
    info["has_audio"] = bool(m)
    if m:
        info.update(codec=m[1], sample_rate=int(m[2]), channels=m[3].strip())
    info["has_video"] = bool(re.search(r"Stream #\S+.*: Video:", stderr))
    for k, v in re.findall(r"^\s{4}(\w[\w.\-]*)\s*:\s(.*)$", stderr, re.MULTILINE):
        info["tags"].setdefault(k, v.strip())
    info["created"] = next((info["tags"][k] for k in info["tags"] if k.lower() in CREATED_TAGS), None)
    return info


# --------------------------------------------------------------------------- #
# Files ffmpeg won't open: what they are (by their bytes), and other ways in
# --------------------------------------------------------------------------- #
UNREADABLE = re.compile(r"Invalid data found when processing input|moov atom not found|Error opening input"
                        r"|could not find codec parameters|Failed to read frame size", re.IGNORECASE)


def mp4_boxes(path: Path, limit: int = 400) -> List[str]:
    """The top-level MP4 boxes, by walking their headers as far as the file goes."""
    out: List[str] = []
    total = path.stat().st_size
    with open(path, "rb") as f:
        pos = 0
        while pos + 8 <= total and len(out) < limit:
            f.seek(pos)
            h = f.read(16)
            size, kind = int.from_bytes(h[:4], "big"), h[4:8]
            if len(kind) < 4 or not all(32 <= c < 127 for c in kind):
                break
            if size == 1 and len(h) == 16:
                size = int.from_bytes(h[8:16], "big")
            elif size == 0:
                size = total - pos
            if size < 8:
                break
            out.append(kind.decode("latin-1"))
            pos += size
    return out


def sniff(path: Path) -> str:
    """What a file is by its first bytes: mp4 / mp4-unfinished (no index: the recording was cut off), imkh
    (Hikvision), ps, ts, adts, mp3, h264, hevc, empty (zeros), or unknown."""
    with open(path, "rb") as f:
        head = f.read(1 << 16)
    if not head.strip(b"\x00"):
        return "empty"
    if head[:4] == b"IMKH":
        return "imkh"
    if head[4:8] in (b"ftyp", b"mdat", b"moov", b"free", b"wide", b"skip", b"uuid"):
        boxes = mp4_boxes(path)
        return "mp4" if "moov" in boxes else "mp4-unfinished"
    if len(head) >= 188 * 4 and all(head[i * 188] == 0x47 for i in range(4)):
        return "ts"
    if b"\x00\x00\x01\xba" in head[:4096]:
        return "ps"
    if head[:3] == b"ID3" or (head[0] == 0xFF and (head[1] & 0xE0) == 0xE0 and (head[1] & 0x06) != 0):
        return "mp3"
    if head[0] == 0xFF and (head[1] & 0xF6) == 0xF0:
        return "adts"
    at = head.find(b"\x00\x00\x01", 0, 4096)
    if at >= 0 and at + 3 < len(head):
        nal = head[at + 3]
        if (nal & 0x1F) in (1, 5, 6, 7, 8, 9):
            return "h264"
        if ((nal >> 1) & 0x3F) in (32, 33, 34, 35, 39):
            return "hevc"
    return "unknown"


WHAT = {"empty": "it's all zeros: an empty recording, or a copy that went wrong (copy it from the device again)",
        "imkh": "a Hikvision recording (an MPEG stream behind a 40-byte header, named .mp4)",
        "ps": "an MPEG program stream named like something else",
        "ts": "an MPEG transport stream named like something else",
        "adts": "raw AAC audio", "mp3": "MP3 audio named like something else",
        "h264": "a bare H.264 video stream: no sound in it to transcribe",
        "hevc": "a bare H.265 video stream: no sound in it to transcribe",
        "mp4": "an MP4 ffmpeg can't read (damaged inside)",
        "mp4-unfinished": "an MP4 that was never finished (the recording was cut off - battery, card pulled - before "
                          "its index was written)",
        "unknown": "not a format ffmpeg knows"}


def _has_audio(ffprobe: str, args: List[str], path: Path) -> bool:
    try:
        p = subprocess.run([ffprobe, "-v", "error", *args, "-i", str(path), "-select_streams", "a", "-show_entries",
                            "stream=codec_name", "-of", "csv=p=0"], capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.SubprocessError):
        return False
    return p.returncode == 0 and bool(p.stdout.strip())


def untrunc_exe() -> Optional[str]:
    return os.environ.get("PYTTS_UNTRUNC") or tools.find("untrunc")


def _reference(path: Path, ffprobe: str) -> Optional[Path]:
    """A good recording from the same device to rebuild an unfinished one from: the same kind of file in the
    same folder (or its siblings), with sound, closest in size."""
    near = [p for d in [path.parent, *[x for x in path.parent.parent.iterdir() if x.is_dir()][:20]]
            for p in d.glob("*" + path.suffix) if p != path and p.is_file()] if path.parent.parent.is_dir() else []
    near.sort(key=lambda p: (p.parent != path.parent, abs(p.stat().st_size - path.stat().st_size)))
    for p in near[:12]:
        if sniff(p) == "mp4" and _has_audio(ffprobe, [], p):
            return p
    return None


def rescue(path: Path, tmp: Path, log: Callable[[str], None] = lambda m: None) -> Tuple[Optional[List[str]], Path, str]:
    """For a file ffmpeg won't open: (input options, the file to read, what it is) for another way in; the
    options are None when there's none (the third part then says why, and what would help)."""
    ffprobe = ffprobe_exe()
    kind = sniff(path)
    what = WHAT[kind]
    if not ffprobe:
        return None, path, what
    tries = {"imkh": [["-skip_initial_bytes", "40", "-f", "mpeg"], ["-f", "mpeg"]], "ps": [["-f", "mpeg"]],
             "ts": [["-f", "mpegts"]], "adts": [["-f", "aac"]], "mp3": [["-f", "mp3"]],
             "mp4": [["-err_detect", "ignore_err"]],
             "unknown": [["-f", "mpeg"], ["-f", "mpegts"], ["-f", "aac"], ["-f", "mp3"]]}.get(kind, [])
    for args in tries:
        if _has_audio(ffprobe, args, path):
            return args, path, what
    if kind == "mp4-unfinished":
        tool = untrunc_exe()
        if not tool:
            return None, path, (what + ". It can be rebuilt with untrunc (github.com/anthwlock/untrunc) and a good "
                                "recording from the same device: install it, then run pytts on this file again")
        ref = _reference(path, ffprobe)
        if ref is None:
            return None, path, what + "; untrunc needs a good recording from the same device next to it, and there's none"
        copy = tmp / ("broken" + path.suffix)
        shutil.copyfile(path, copy)
        log(f"rebuilding it with untrunc, from {ref.name}")
        try:
            subprocess.run([tool, str(ref), str(copy)], cwd=str(tmp), capture_output=True, text=True, timeout=3600)
        except (OSError, subprocess.SubprocessError) as e:
            return None, path, f"{what}; untrunc failed ({e})"
        fixed = sorted(tmp.glob("broken*_fixed*" + path.suffix))
        if fixed and _has_audio(ffprobe, [], fixed[0]):
            return [], fixed[0], what + "; rebuilt with untrunc"
        return None, path, f"{what}; untrunc couldn't rebuild it from {ref.name}"
    return None, path, what


def probe_cmd(path: str) -> Optional[List[str]]:
    exe = ffprobe_exe()
    return [exe, "-v", "error", "-print_format", "json", "-show_format", "-show_streams", path] if exe else None


def archive_meta(path: Path) -> Optional[Dict[str, Any]]:
    """What a MacWhisper .whisper archive says about itself (its metadata.json and members)."""
    if path.suffix.lower() != ".whisper":
        return None
    try:
        with zipfile.ZipFile(path) as z:
            names = z.namelist()
            meta = json.loads(z.read("metadata.json") or b"{}") if "metadata.json" in names else {}
            return {"members": names[:50], "metadata": meta}
    except (zipfile.BadZipFile, ValueError, KeyError) as e:
        return {"error": str(e)}


def extract_whisper_audio(archive: Path, dest_dir: Path) -> Path:
    """MacWhisper `.whisper` files are zips: originalAudio (no extension) + metadata.json
    (originalMediaExtension) + version. Stream the audio into dest_dir; the archive is only
    ever opened read-only."""
    try:
        with zipfile.ZipFile(archive) as z:
            names = z.namelist()
            member = next((n for n in names if Path(n).name == WHISPER_AUDIO_MEMBER), None)
            if member is None:
                raise RuntimeError(f".whisper archive has no {WHISPER_AUDIO_MEMBER} (members: {names[:5]})")
            ext = ""
            if "metadata.json" in names:
                meta = json.loads(z.read("metadata.json") or b"{}")
                ext = re.sub(r"[^A-Za-z0-9]", "", str(meta.get("originalMediaExtension") or ""))
            out = dest_dir / (WHISPER_AUDIO_MEMBER + (f".{ext}" if ext else ""))
            with z.open(member) as fin, open(out, "wb") as fout:
                shutil.copyfileobj(fin, fout, 1024 * 1024)
            return out
    except zipfile.BadZipFile as e:
        raise RuntimeError(f"not a valid .whisper (zip) file: {e}") from None


# --------------------------------------------------------------------------- #
# Quality: what's wrong with this recording? (stored for every file; drives enhance=auto)
# --------------------------------------------------------------------------- #
CLICK_RATIO = 12.0   # an impulse's 2nd difference vs its local (20 ms) RMS; clean speech: ~2 false/min


def _clicks(x, sr: int) -> int:
    """Impulsive clicks: 2nd-difference samples far above their local RMS (so loud fricatives and
    high tones don't count), away from clipped peaks, at most 2 ms long; one per burst."""
    import numpy as np
    if len(x) < 8:
        return 0
    d2 = np.abs(x[2:] - 2 * x[1:-1] + x[:-2])
    half = max(4, int(0.01 * sr))
    c = np.concatenate([[0.0], np.cumsum(d2 * d2)])
    i = np.arange(len(d2))
    lo, hi = np.clip(i - half, 0, len(d2)), np.clip(i + half + 1, 0, len(d2))
    local = np.sqrt((c[hi] - c[lo]) / (hi - lo))
    idx = np.flatnonzero((d2 > CLICK_RATIO * local) & (d2 > 0.02) & (np.abs(x[1:-1]) < 0.98))
    if not len(idx):
        return 0
    breaks = np.flatnonzero(np.diff(idx) > max(1, int(0.001 * sr)))
    starts, ends = np.r_[idx[0], idx[breaks + 1]], np.r_[idx[breaks], idx[-1]]
    return int(((ends - starts) <= 0.002 * sr).sum())


def quality(wav: str) -> Dict[str, Any]:
    """Chunked measurements of a mono WAV: level, clipping, clicks, noise/SNR, bandwidth, mains hum."""
    import numpy as np
    import soundfile as sf
    info = sf.info(wav)
    sr = info.samplerate
    frame, nfft = max(1, int(0.05 * sr)), 8192
    win = np.hanning(nfft)
    psd = np.zeros(nfft // 2 + 1)
    nseg = clipped = clicks = total = 0
    peak = sumsq = dc = 0.0
    rms = []
    for block in sf.blocks(wav, blocksize=sr * 10, dtype="float32", always_2d=True):
        x = block.mean(axis=1).astype(np.float64)
        n = len(x)
        if not n:
            continue
        total += n
        a = np.abs(x)
        peak = max(peak, float(a.max()))
        sumsq += float(x @ x)
        dc += float(x.sum())
        hot = (a >= 0.999).astype(np.int8)
        if hot.any():
            d = np.diff(np.concatenate([[0], hot, [0]]))
            lens = np.flatnonzero(d == -1) - np.flatnonzero(d == 1)
            clipped += int(lens[lens >= 3].sum())
        m = n // frame
        if m:
            rms.append(np.sqrt((x[:m * frame].reshape(m, frame) ** 2).mean(axis=1) + 1e-12))
        for i in range(0, n - nfft + 1, nfft):
            psd += np.abs(np.fft.rfft(x[i:i + nfft] * win)) ** 2
            nseg += 1
        clicks += _clicks(x, sr)
    if not total:
        return {"empty": True}
    seconds = total / sr
    out: Dict[str, Any] = {"seconds": round(seconds, 2), "sample_rate": sr,
                           "peak_dbfs": round(20 * math.log10(max(peak, 1e-9)), 1),
                           "rms_dbfs": round(10 * math.log10(max(sumsq / total, 1e-18)), 1),
                           "dc_offset": round(dc / total, 5), "clipped_ratio": round(clipped / total, 6),
                           "clicks_per_min": round(clicks / (seconds / 60), 1)}
    if rms:
        db = 20 * np.log10(np.concatenate(rms))
        floor, loud = float(np.percentile(db, 10)), float(np.percentile(db, 95))
        out.update(noise_floor_dbfs=round(floor, 1), speech_dbfs=round(loud, 1), snr_db=round(loud - floor, 1))
    if nseg:
        freqs = np.fft.rfftfreq(nfft, 1 / sr)
        cum = np.cumsum(psd[1:])
        if cum[-1] > 0:
            out["bandwidth_hz"] = int(freqs[1:][np.searchsorted(cum, 0.99 * cum[-1])])
        pdb = 10 * np.log10(psd / nseg + 1e-20)
        best = (0.0, None)
        for f0 in (50.0, 60.0):
            proms = []
            for k in range(1, 5):
                c = int(round(k * f0 * nfft / sr))
                lo, hi = int((k * f0 - 25) * nfft / sr), int((k * f0 + 25) * nfft / sr) + 1
                near = np.r_[pdb[max(lo, 1):c - 2], pdb[c + 3:hi]]
                if len(near):
                    proms.append(float(pdb[c - 1:c + 2].max() - np.median(near)))
            if proms and np.mean(proms) > best[0]:
                best = (float(np.mean(proms)), f0)
        out.update(hum_db=round(best[0], 1), hum_hz=best[1])
    return out


# --------------------------------------------------------------------------- #
# Restoration plan + the DSP steps (model steps live in restore.py)
# --------------------------------------------------------------------------- #
DSP_STEPS = ("declick", "declip", "dehum")
MODEL_STEPS = ("gtcrn", "isolate", "lavasr", "vocals", "audiosep")
DENOISERS = ("gtcrn", "isolate")  # what `auto` uses on noisy audio: GTCRN (fast, 16 kHz) or Inworld's isolator (48 kHz)
ALL_STEPS = DSP_STEPS + MODEL_STEPS


def parse_steps(spec: str) -> List[str]:
    """'declip, gtcrn, audiosep:a woman speaking' -> ['declip', 'gtcrn', 'audiosep:a woman speaking']."""
    steps = []
    for raw in (spec or "").split(","):
        raw = raw.strip()
        if not raw or raw.lower() in ("off", "none", "auto"):
            continue
        name, _, arg = raw.partition(":")
        name = name.strip().lower()
        if name in ("denoise", "nr"):
            name = "gtcrn"
        if name in ("superres", "sr", "bwe"):
            name = "lavasr"
        if name in ("demucs", "voice"):
            name = "vocals"
        if name in ("isolator", "voice-isolator", "inworld"):
            name = "isolate"
        if name not in ALL_STEPS:
            raise ValueError(f"unknown enhance step {name!r}; choose from {', '.join(ALL_STEPS)} or auto")
        steps.append(f"{name}:{arg.strip()}" if arg.strip() else name)
    return steps


def plan_steps(spec: str, q: Dict[str, Any], available: Iterable[str] = ALL_STEPS, denoiser: str = "gtcrn") -> List[str]:
    """The steps to run: the explicit list, or for `auto` what the measurements call for (noisy audio
    goes through `denoiser` when it's available, else GTCRN)."""
    spec = (spec or "off").strip()
    if spec.lower() in ("", "off", "none"):
        return []
    if spec.lower() != "auto":
        return parse_steps(spec)
    have, steps = set(available), []
    if q.get("clipped_ratio", 0) > 1e-4:
        steps.append("declip")
    if q.get("clicks_per_min", 0) > 8:
        steps.append("declick")
    if q.get("hum_db", 0) > 10:
        steps.append("dehum")
    if q.get("snr_db", 99) < 18:
        pick = denoiser if denoiser in have else ("gtcrn" if "gtcrn" in have else None)
        if pick:
            steps.append(pick)
    if q.get("bandwidth_hz", 8000) < 5000 and "lavasr" in have:
        steps.append("lavasr")
    return steps


def dsp_filter(steps: Sequence[str], q: Dict[str, Any]) -> Optional[str]:
    """ffmpeg -af chain for the DSP steps (in a fixed, sensible order), or None."""
    parts = []
    names = {s.split(":")[0] for s in steps}
    if "dehum" in names:
        f0 = float(q.get("hum_hz") or 50.0)
        parts += [f"bandreject=f={f0 * k:g}:width_type=q:w=25" for k in range(1, 5)]
    if "declip" in names:
        parts.append("adeclip")
    if "declick" in names:
        parts.append("adeclick")
    return ",".join(parts) or None


def resample(x, sr_from: int, sr_to: int):
    """High-quality, zero-delay resampling (soxr, else scipy, else linear)."""
    import numpy as np
    if sr_from == sr_to:
        return x
    try:
        import soxr
        return soxr.resample(x, sr_from, sr_to, quality="HQ").astype(np.float32)
    except ImportError:
        pass
    try:
        from scipy.signal import resample_poly
        g = math.gcd(sr_from, sr_to)
        return resample_poly(x, sr_to // g, sr_from // g).astype(np.float32)
    except ImportError:
        n = int(round(len(x) * sr_to / sr_from))
        return np.interp(np.linspace(0, len(x) - 1, n), np.arange(len(x)), x).astype(np.float32)


def fit_length(x, n: int):
    """Pad with zeros or trim to exactly n samples (model outputs can be a frame short or long)."""
    import numpy as np
    if len(x) >= n:
        return x[:n]
    return np.concatenate([x, np.zeros(n - len(x), dtype=x.dtype)])


# --------------------------------------------------------------------------- #
# Sample-exact copies (CPU pool)
# --------------------------------------------------------------------------- #
def cut_spans(src_wav: str, spans: List[Tuple[float, float]], out_wav: str) -> List[Tuple[int, int]]:
    """Exact sample copy of the kept spans, back to back. Returns the sample ranges kept."""
    import numpy as np
    import soundfile as sf
    audio, sr = sf.read(src_wav, dtype="int16")
    n = len(audio)
    ranges = [(min(round(a * sr), n), min(round(b * sr), n)) for a, b in spans]
    ranges = [(a, b) for a, b in ranges if b > a]
    out = np.concatenate([audio[a:b] for a, b in ranges]) if ranges else audio[:0]
    sf.write(out_wav, out, sr, subtype="PCM_16")
    return ranges


def write_pieces(in_wav: str, out_wav: str, pieces: List[Tuple[int, int]]) -> float:
    """Copy sample ranges of in_wav back to back into out_wav (16-bit, streamed). Returns seconds."""
    import soundfile as sf
    n = 0
    with sf.SoundFile(in_wav) as src:
        sr = src.samplerate
        with sf.SoundFile(out_wav, "w", samplerate=sr, channels=1, subtype="PCM_16") as dst:
            for a, b in pieces:
                src.seek(a)
                block = src.read(b - a, dtype="int16")
                if block.ndim > 1:
                    block = block.mean(axis=1).astype("int16")
                dst.write(block)
                n += len(block)
    return n / sr


def frames(path: str) -> int:
    import soundfile as sf
    return sf.info(str(path)).frames


def duration(path: str) -> float:
    import soundfile as sf
    return sf.info(str(path)).duration
