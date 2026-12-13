"""The batch: find media -> decide (skip / backup / redo) -> prepare (decode, measure, restore, denoise,
silence removal, level) -> speech check (inaVAMOS + Silero, one pass) -> whisper.cpp (language probe
first; English deferred or, with only_urdu, left for later) + voiceprints in parallel -> cleanup ->
outputs (txt, srt, dialog, json) -> translation, with everything recorded in the catalogue.

Runtime: asyncio drives ffmpeg + whisper.cpp as async subprocesses (whisper.cpp at most `workers` at
once). At most workers + cpu_workers files are in flight. VAD/classification/voice/restore and
translation run in two self-healing process pools. Ctrl-C once: finish what's on the GPU; twice:
kill everything and exit at once.
"""

import asyncio
import collections
import dataclasses
import gc
import hashlib
import heapq
import itertools
import json
import logging
import multiprocessing
import os
import re
import shlex
import shutil
import signal
import sys
import tempfile
import time
import types
from concurrent.futures import ProcessPoolExecutor
from concurrent.futures.process import BrokenProcessPool
from pathlib import Path
from typing import Any, Dict, Iterator, List, NamedTuple, Optional, Set, Tuple

from . import audio as A
from . import prints as P
from . import text as T
from .settings import CACHE_DIR, Settings, as_dict, torch_device
from .ui import State, make_reporter

logger = logging.getLogger("pytts")

SUFFIXES = {"transcript": ".transcription.txt", "translation": ".transcription.translated.eng.txt",
            "skipped": ".transcription.skipped", "srt": ".transcription.srt",
            "translation_srt": ".transcription.translated.eng.srt", "deferred": ".transcription.deferred",
            "dialog": ".transcription.dialog.txt", "json": ".transcription.json", "restored": ".restored.flac",
            "partial": ".transcription.partial"}
OUTPUT_SUFFIXES = tuple(SUFFIXES.values())
OWN_DIRS = (".speakers",)  # pytts extract writes <file>.speakers/: never media to transcribe
VAD_AGREEMENT_MIN = 0.5   # Silero must keep >= this share of inaVAMOS speech, else VAD is skipped
EXIT_INTERRUPTED = 130
MAX_POOL_BREAKS = 3       # a pool dying this often with no successful call between halts the run
MARKER_VERSION = 2        # bump when the .deferred layout or what it depends on changes
RECYCLE_CALLS = int(os.environ.get("PYTTS_RECYCLE_CALLS") or 400)  # fresh workers after this many calls (~50 files)
PROGRESS = re.compile(r"progress\s*=\s*(\d+)%")


class Skip(Exception):
    """Nothing to transcribe (silent, no speech, music only, no audio). Recorded, not an error."""


class Deferred(Exception):
    """Language probe read English: requeue behind everything else (final: leave it for a later run)."""

    def __init__(self, reason: str, final: bool = False):
        super().__init__(reason)
        self.final = final


class Abandoned(Exception):
    """Stopping, and this file hadn't reached the GPU yet: dropped (a rerun redoes it)."""


class VoicesOnly(Exception):
    """only_known_voices: no named voice speaks in it. Its voices are indexed and it's catalogued, untranscribed."""

    def __init__(self, reason: str, vp: Optional[Dict[str, Any]], audio_s: float):
        super().__init__(reason)
        self.vp, self.audio_s = vp, audio_s


class Reuse(Exception):
    """The same recording was done before as another file (found by its sound, once decoded): its transcript is
    this file's too, and nothing is transcribed."""

    def __init__(self, dup: Dict[str, Any], audio_key: Optional[str] = None):
        super().__init__(f"same recording as {dup.get('path')}")
        self.dup, self.audio_key = dup, audio_key


class Park(Exception):
    """Another lane is transcribing the same recording right now: this copy waits for it, then reuses it."""

    def __init__(self, key: str):
        super().__init__(key)
        self.key = key


class PoolDead(RuntimeError):
    """A worker pool keeps dying; the run is halting."""


class ToolError(RuntimeError):
    """A tool exited non-zero. The message has the last lines; .stderr keeps everything it said."""

    def __init__(self, message: str, stderr: str):
        super().__init__(message)
        self.stderr = stderr


class Outputs(NamedTuple):
    transcript: Path
    translation: Path
    skipped: Path
    srt: Path
    translation_srt: Path
    deferred: Path
    dialog: Path
    json: Path
    restored: Path
    partial: Path      # pieces finished so far of a long file (removed once it's done)


MARKERS = (".deferred", ".partial")  # bookkeeping next to a file, not outputs (never backed up)


NAME_MAX = 255  # bytes in a file name (macOS, Linux, Windows)


def output_base(src: Path) -> str:
    """What a recording's outputs are named from: its own name; shortened (with a hash of it, so it stays its own)
    when the longest output name would pass the file system's limit - recordings named with a whole sentence."""
    name = src.name
    raw = name.encode("utf-8", "surrogateescape")
    longest = max(len(s.encode()) for s in SUFFIXES.values()) + len(".partial")
    if len(raw) + longest <= NAME_MAX:
        return name
    room = NAME_MAX - longest - 9  # "~" + 8 hex
    return raw[:room].decode("utf-8", "ignore").rstrip() + "~" + hashlib.sha1(raw).hexdigest()[:8]


def outputs(src: Path) -> Outputs:
    base = output_base(src)
    return Outputs(*(src.with_name(base + s) for s in SUFFIXES.values()))


def size(path: Path) -> int:
    try:
        return path.stat().st_size
    except OSError:
        return 0


def write_atomic(path: Path, text: str) -> None:
    tmp = path.with_name(path.name + ".partial")
    tmp.write_text(text, encoding="utf-8")
    os.replace(tmp, path)


def unlink(path: Path) -> None:
    try:
        path.unlink()
    except FileNotFoundError:
        pass
    except OSError as e:
        logger.warning("can't remove %s: %s", path, e)


# --------------------------------------------------------------------------- #
# Discovery
# --------------------------------------------------------------------------- #
def discover(cfg: Settings, counts: Optional[Dict[str, int]] = None) -> Iterator[Path]:
    """Media files under cfg.inputs (recursive, sorted, deduplicated) that the ignore globs and the
    size / date limits keep; our own outputs are never media. `counts` gets what was left out, by reason."""
    from . import select
    return select.discover(cfg, counts, OUTPUT_SUFFIXES, OWN_DIRS)


async def select_files(cfg: Settings, log=print) -> Tuple[List[Path], Dict[str, int], Dict[Path, float]]:
    """discover() plus the duration / recording-date limits (catalogue, else ffprobe).
    Returns (files, left out by reason, durations learnt on the way)."""
    from . import select
    counts: Dict[str, int] = {}
    files = list(discover(cfg, counts))
    flt = select.Filters(cfg)
    if not flt.needs_media or not files:
        return files, counts, {}
    store = None
    if cfg.db and Path(cfg.db).is_file():
        try:
            from .store import Store
            store = await Store(cfg.db).open()
        except Exception:
            store = None
    try:
        files, durations = await select.by_media(cfg, files, counts, store, log)
    finally:
        if store is not None:
            await store.close()
    return files, counts, durations


# --------------------------------------------------------------------------- #
# Worker side (process pools)
# --------------------------------------------------------------------------- #
_CFG = None
_SEGMENTER = None
_VAD = None
_TRANSLATOR = None


def _init_worker(cfg) -> None:
    global _CFG
    _CFG = cfg
    # The parent owns shutdown: a terminal Ctrl-C (or the terminal closing) must not kill a worker mid-file.
    signal.signal(signal.SIGINT, signal.SIG_IGN)
    if hasattr(signal, "SIGHUP"):
        signal.signal(signal.SIGHUP, signal.SIG_IGN)
    try:
        import torch
    except Exception:  # only some stages need torch; they'll say so if it's missing
        return
    torch.set_num_threads(cfg.threads)


def _release() -> None:
    """Give cached GPU memory back after each call. PyTorch's MPS/CUDA allocators otherwise keep every
    buffer they ever used, so a long-lived worker grows by gigabytes (Activity Monitor counts it even
    though RSS doesn't)."""
    torch = sys.modules.get("torch")
    if torch is None:
        return
    try:
        gc.collect()
        mps = getattr(torch.backends, "mps", None)
        if mps is not None and mps.is_available():
            torch.mps.empty_cache()
        elif torch.cuda.is_available():
            torch.cuda.empty_cache()
    except Exception:
        pass


def _call(fn, *args):
    """Every pool call runs through here (in the worker)."""
    try:
        return fn(*args)
    finally:
        _release()


CLASSIFY_PIECE_S = 30.0    # sampled music/speech check: 30 s excerpts spread over the file


def _segmenter():
    global _SEGMENTER
    if _SEGMENTER is None:
        from inavamos import Segmenter
        dev = _CFG.classify_device if _CFG.classify_device != "auto" else torch_device(_CFG.device)
        _SEGMENTER = Segmenter(device=dev, batch_size=_CFG.classify_batch_size)
    return _SEGMENTER


def _tally(segments, offset_ranges=None) -> Tuple[bool, bool, float]:
    found_speech = found_music = False
    speech_s = 0.0
    for label, start, end in segments:
        is_speech = label in ("speech", "speech+music")
        found_speech |= is_speech
        found_music |= label in ("music", "speech+music")
        speech_s += (end - start) if is_speech else 0.0
    return found_speech, found_music, speech_s


def _overlap(spans: Optional[List[Tuple[int, int]]], ranges: List[Tuple[int, int]]) -> int:
    if not spans:
        return 0
    total = 0
    for a, b in ranges:
        for s0, s1 in spans:
            total += max(0, min(b, s1) - max(a, s0))
    return total


def classify_category(audio, spans: Optional[List[Tuple[int, int]]] = None) -> Tuple[str, float, Dict[str, Any]]:
    """inaVAMOS over the prepared audio: (mixed | speech_likely | music_likely | uncertain, speech seconds,
    what to compare Silero against). A long file is judged on classify_sample_minutes of 30 s excerpts
    spread over it (its speech seconds scaled up); when those hold no speech but Silero heard some
    elsewhere, those parts are checked too before the file is called music."""
    import numpy as np
    seg = _segmenter()
    sr = A.SR
    n = len(audio)
    silero_all = sum(b - a for a, b in spans) / sr if spans else 0.0
    sample = max(0.0, float(getattr(_CFG, "classify_sample_minutes", 0.0) or 0.0)) * 60
    piece = int(CLASSIFY_PIECE_S * sr)
    if not sample or n <= sample * sr * 1.25 or n < 4 * piece:
        found_speech, found_music, speech_s = _tally(seg(audio))
        cmp = {"sampled": False, "ina_cmp": speech_s, "silero_cmp": silero_all}
    else:
        k = max(4, int(sample // CLASSIFY_PIECE_S))
        starts = np.linspace(0, n - piece, k).astype(int)
        ranges = [(int(a), int(a) + piece) for a in starts]
        found_speech, found_music, speech_in = _tally(seg(np.concatenate([audio[a:b] for a, b in ranges])))
        silero_in = _overlap(spans, ranges) / sr
        checked = len(ranges) * piece
        if not found_speech and spans:
            # Silero heard something outside the excerpts: listen there before calling it music
            extra, budget = [], int(sample * sr)
            for a, b in spans:
                a, b = max(0, a - sr), min(n, b + sr)
                if any(min(b, r1) > max(a, r0) for r0, r1 in ranges):
                    continue
                extra.append((a, min(b, a + budget)))
                budget -= extra[-1][1] - a
                if budget <= 0:
                    break
            if extra:
                more_speech, more_music, _ = _tally(seg(np.concatenate([audio[a:b] for a, b in extra])))
                found_speech |= more_speech
                found_music |= more_music
                checked += sum(b - a for a, b in extra)
        speech_s = speech_in * n / max(1, len(ranges) * piece)
        cmp = {"sampled": True, "sample_s": round(checked / sr, 1), "ina_cmp": speech_in, "silero_cmp": silero_in}
    category = ("mixed" if found_speech and found_music else "speech_likely" if found_speech
                else "music_likely" if found_music else "uncertain")
    return category, speech_s, cmp


VAD_WINDOW = 512           # Silero's step at 16 kHz (32 ms)
VAD_STREAM_S = 50.0        # batched VAD: each stream owns at least this much audio...
VAD_WARM_WINDOWS = 1600    # ...after a 51 s run-in that's thrown away: Silero's state remembers that far back,
VAD_MAX_STREAMS = 32       # and with it the spans come out the same as one pass (checked on 30 min of speech)


def _silero_probs(model, audio) -> List[float]:
    """Silero's per-window speech probabilities, computed as up to 32 streams side by side (one batched
    call per step instead of one call per window: 3-5x faster). Each stream starts a run-in early and
    discards it, so the result matches the one-stream pass to within rounding."""
    import numpy as np
    import torch
    W = VAD_WINDOW
    nwin = (len(audio) + W - 1) // W
    streams = int(max(1, min(VAD_MAX_STREAMS, nwin * W / A.SR // VAD_STREAM_S)))
    per = (nwin + streams - 1) // streams
    rows = [(max(0, i * per - VAD_WARM_WINDOWS) if i else 0, i * per, min(nwin, (i + 1) * per)) for i in range(streams)]
    rows = [r for r in rows if r[2] > r[1]]
    length = max(r[2] - r[0] for r in rows)
    buf = np.zeros((len(rows), length * W), np.float32)
    for i, (first, own0, own1) in enumerate(rows):
        seg = audio[first * W: own1 * W]
        buf[i, :len(seg)] = seg
    x = torch.from_numpy(buf)
    model.reset_states()
    out = np.zeros((len(rows), length), np.float32)
    with torch.no_grad():
        for k in range(length):
            out[:, k] = model(x[:, k * W:(k + 1) * W], A.SR).reshape(-1).numpy()
    probs = np.zeros(nwin, np.float32)
    for i, (first, own0, own1) in enumerate(rows):
        probs[own0:own1] = out[i, own0 - first: own1 - first]
    model.reset_states()
    return probs.tolist()


def _silero_spans(audio, sr: int):
    global _VAD
    import torch
    from silero_vad import get_speech_timestamps, load_silero_vad
    if _VAD is None:
        _VAD = load_silero_vad()
    kw = dict(min_silence_duration_ms=_CFG.vad_min_silence_ms, speech_pad_ms=_CFG.vad_speech_pad_ms,
              threshold=float(getattr(_CFG, "vad_threshold", 0.5) or 0.5))
    try:
        from silero_vad.utils_vad import get_speech_timestamps_from_probs as from_probs
    except ImportError:  # older silero-vad: one window at a time
        from_probs = None
    if from_probs is None or sr != A.SR or len(audio) < 6 * VAD_STREAM_S * sr:  # short: one pass is as quick
        return get_speech_timestamps(torch.from_numpy(audio), _VAD, sampling_rate=sr, **kw)
    return from_probs(_silero_probs(_VAD, audio), sampling_rate=sr, audio_length_samples=len(audio), **kw)


def silero_spans(wav: str) -> List[Tuple[int, int]]:
    import soundfile as sf
    audio, sr = sf.read(wav, dtype="float32")
    if audio.ndim > 1:
        audio = audio.mean(axis=1)
    return [(int(s["start"]), int(s["end"])) for s in _silero_spans(audio, sr)] if len(audio) else []


def analyse(wav: str, classify: bool, vad: bool):
    """One worker visit per file: the Silero spans (used by the agreement check and every transcription
    slice), then inaVAMOS (category, speech seconds, what to compare). Reads the audio once."""
    import soundfile as sf
    audio, sr = sf.read(wav, dtype="float32")
    if audio.ndim > 1:
        audio = audio.mean(axis=1)
    spans = None
    if vad and len(audio):
        spans = [(int(s["start"]), int(s["end"])) for s in _silero_spans(audio, sr)]
    if not classify or not len(audio):
        return None, 0.0, spans, {}
    category, ina, cmp = classify_category(audio, spans)
    return category, ina, spans, cmp


def _translator():
    global _TRANSLATOR
    if _TRANSLATOR is None:
        # Index 0 on purpose: serve.py does `import dataset`/`import model` and must get the
        # translator's own modules, not same-named installed packages.
        sys.path.insert(0, _CFG.translator_dir)
        import serve  # roman-urdu-translator
        # Not MPS: measured 3x slower than CPU for this small model (1.58 vs 0.53 s/line).
        dev = _CFG.translate_device if _CFG.translate_device != "auto" else torch_device(_CFG.device, allow_mps=False)
        _TRANSLATOR = (serve.Translator(Path(_CFG.translator_dir) / "export", device=dev), serve.detect_target_language)
    return _TRANSLATOR


def translate_file(transcript: str, out: str, srt_in: Optional[str] = None, srt_out: Optional[str] = None) -> List[str]:
    """Translate the transcript (and its subtitles cue by cue); each distinct chunk goes through the
    model once. Returns the translated lines (one per transcript line)."""
    engine, detect = _translator()
    cache: Dict[str, str] = {}

    def tr(line: str) -> str:
        parts = []
        for chunk in T.chunks(line):
            if chunk not in cache:
                # The model only knows Roman Urdu <-> English; chunks it reads as English stay as-is.
                cache[chunk] = engine.translate(chunk, "en") if detect(chunk) == "en" else chunk
            parts.append(cache[chunk])
        return " ".join(parts)

    lines = [tr(l) for l in Path(transcript).read_text(encoding="utf-8", errors="replace").splitlines()]
    if srt_out:
        if srt_in and Path(srt_in).is_file():
            cues = T.parse_srt(Path(srt_in).read_text(encoding="utf-8", errors="replace"))
            write_atomic(Path(srt_out), T.format_srt((timing, tr(t)) for timing, t in cues))
        else:
            unlink(Path(srt_out))  # no source subtitles any more: don't leave stale English ones
    write_atomic(Path(out), "\n".join(l for l in lines if l) + "\n")
    return lines


# --------------------------------------------------------------------------- #
# Pools
# --------------------------------------------------------------------------- #
class Gate:
    """`size` slots handed out most urgent first (lowest prio), first come first served within a
    priority. Keeps the calls that feed the GPU ahead of voiceprints and catalogue backfill."""

    def __init__(self, size: int):
        self.free = size
        self.waiters: List[Tuple[int, int, asyncio.Future]] = []
        self.seq = 0

    async def acquire(self, prio: int) -> None:
        if self.free > 0 and not self.waiters:
            self.free -= 1
            return
        fut = asyncio.get_running_loop().create_future()
        self.seq += 1
        heapq.heappush(self.waiters, (prio, self.seq, fut))
        try:
            await fut
        except asyncio.CancelledError:
            if fut.done() and not fut.cancelled():
                self.release()  # granted just as we were cancelled: pass it on
            raise

    def release(self) -> None:
        if self.free < 0:  # narrowed while busy: this slot goes
            self.free += 1
            return
        while self.waiters:
            _, _, fut = heapq.heappop(self.waiters)
            if not fut.done():
                fut.set_result(None)
                return
        self.free += 1

    def resize(self, old: int, new: int) -> None:
        """Narrow or widen (what's under way finishes; waiters get the new slots)."""
        self.free += new - old
        while self.free > 0 and self.waiters:
            _, _, fut = heapq.heappop(self.waiters)
            if not fut.done():
                fut.set_result(None)
                self.free -= 1


class WorkQueue:
    """Files to do. GPU work (new files first, then deferred English ones) and background work
    (cataloguing / voice backfill / translation of files transcribed before). Every lane takes GPU
    work first; the background lane takes only background work, so it never holds up the GPU feed."""

    def __init__(self):
        self.main: List[Tuple[int, int, Path]] = []
        self.bg: "collections.deque[Tuple[int, int, Path]]" = collections.deque()
        self.changed = asyncio.Event()
        self.pending = 0
        self.idle = asyncio.Event()
        self.idle.set()

    def put(self, item: Tuple[int, int, Path], background: bool = False) -> None:
        if background:
            self.bg.append(item)
        else:
            heapq.heappush(self.main, item)
        self.pending += 1
        self.idle.clear()
        self.changed.set()

    async def get(self, background_only: bool = False) -> Tuple[int, int, Path]:
        while True:
            if not background_only and self.main:
                return heapq.heappop(self.main)
            if self.bg:
                return self.bg.popleft()
            self.changed.clear()
            await self.changed.wait()

    def done(self) -> None:
        self.pending -= 1
        if self.pending <= 0:
            self.idle.set()

    def keep(self) -> None:
        """An item taken out to wait for something (another copy of it being transcribed): it still counts, so the
        queue isn't done without it."""
        self.pending += 1
        self.idle.clear()

    def bring_back(self, item: Tuple[int, int, Path]) -> None:
        """A kept item back in line (counted already)."""
        heapq.heappush(self.main, item)
        self.changed.set()

    async def join(self) -> None:
        await self.idle.wait()


class Pool:
    """A process pool that outlives its workers. When a worker dies (OOM-killed, segfault) every call
    in flight fails; the executor is replaced and those calls are retried one at a time in a
    single-process quarantine, so only a call that kills its worker on its own fails."""

    def __init__(self, batch: "Batch", name: str, size: int):
        self.batch, self.name, self.size = batch, name, size
        self.exe: Optional[ProcessPoolExecutor] = None
        self.quarantine: Optional[ProcessPoolExecutor] = None
        self.retired: List[ProcessPoolExecutor] = []  # rotated out: finishing their calls, then exiting
        self.lock: Optional[asyncio.Lock] = None
        self.waiting = 0
        self.breaks = 0
        self.calls = 0
        self.rotated_at = 0.0
        self.gate: Optional[Gate] = None

    def rotate(self, why: str = "") -> bool:
        """Fresh workers for the next calls; the current ones finish what they're doing, then exit
        (freeing whatever they've accumulated). For memory (`why` given): at most once a minute."""
        if self.exe is None or (why and time.time() - self.rotated_at < 60):
            return False
        old, self.exe, self.calls = self.exe, None, 0
        old.shutdown(wait=False)
        self.retired.append(old)
        if why:
            self.rotated_at = time.time()
            self.batch.say(f"{self.name} workers restarted: {why}")
        return True

    def _new(self, size: int) -> ProcessPoolExecutor:
        # spawn everywhere: forking a process that runs an asyncio loop and threads is unsafe,
        # and forked workers inherit the loop's signal wakeup fd.
        return ProcessPoolExecutor(size, mp_context=multiprocessing.get_context("spawn"),
                                   initializer=_init_worker, initargs=(self.batch.worker_cfg,))

    async def __call__(self, fn, *args, prio: int = 0):
        """Run fn(*args) in a worker. prio 0 = on the way to the GPU, 1 = alongside it (voiceprints),
        2 = background (catalogue backfill): a free worker always goes to the most urgent call."""
        if self.gate is None:
            self.gate = Gate(self.size)
        await self.gate.acquire(prio)
        try:
            return await self._run(fn, *args)
        finally:
            self.gate.release()

    async def _run(self, fn, *args):
        loop = asyncio.get_running_loop()
        if self.calls >= RECYCLE_CALLS:  # bound whatever the libraries inside keep
            self.rotate()
        if self.exe is None:
            self.exe = self._new(self.size)
        exe = self.exe
        self.calls += 1
        try:
            result = await loop.run_in_executor(exe, _call, fn, *args)
        except BrokenProcessPool:
            if self.batch.aborting:
                raise
            if self.exe is exe:  # the first caller to notice replaces it
                self.exe = None
                exe.shutdown(wait=False, cancel_futures=True)
                self.breaks += 1
                if self.breaks >= MAX_POOL_BREAKS:
                    self.batch.halt(f"{self.name} worker processes keep dying ({self.breaks} restarts without a "
                                    "successful call): stopping. Check free memory and the installed packages.")
                else:
                    self.batch.say(f"{self.name} worker died; pool restarted, retrying its calls one at a time")
            if self.breaks >= MAX_POOL_BREAKS:
                raise PoolDead(f"{self.name} workers keep dying") from None
            return await self._isolated(loop, fn, args)
        self.breaks = 0
        return result

    async def _isolated(self, loop, fn, args):
        if self.lock is None:
            self.lock = asyncio.Lock()
        self.waiting += 1
        try:
            async with self.lock:
                if self.quarantine is None:
                    self.quarantine = self._new(1)
                q = self.quarantine
                try:
                    result = await loop.run_in_executor(q, _call, fn, *args)
                except BrokenProcessPool:
                    if self.quarantine is q:
                        self.quarantine = None
                        q.shutdown(wait=False, cancel_futures=True)
                    raise
        finally:
            self.waiting -= 1
            if not self.waiting and self.quarantine is not None:  # free its models once nobody needs it
                self.quarantine.shutdown(wait=False)
                self.quarantine = None
        self.breaks = 0
        return result

    def processes(self, live_only: bool = False) -> list:
        procs = []
        self.retired = [e for e in self.retired if any(p.is_alive() for p in (getattr(e, "_processes", None)
                                                                               or {}).values())]
        for exe in (self.exe, self.quarantine, *([] if live_only else self.retired)):
            if exe is not None:
                procs += list((getattr(exe, "_processes", None) or {}).values())
        return procs

    def shutdown(self, wait: bool) -> None:
        for exe in (self.exe, self.quarantine, *self.retired):
            if exe is not None:
                exe.shutdown(wait=wait, cancel_futures=True)
        self.exe = self.quarantine = None
        self.retired = []


# --------------------------------------------------------------------------- #
# Deferred-file probes
# --------------------------------------------------------------------------- #
def fingerprint(cfg: Settings, src: Path) -> str:
    """What a stored probe depends on: the media and every setting that shapes the head transcript."""
    st = src.stat()
    try:
        m = Path(cfg.model).stat()
        model = [cfg.model, m.st_size, m.st_mtime_ns]
    except OSError:
        model = [cfg.model]
    key = [MARKER_VERSION, st.st_size, st.st_mtime_ns, model, cfg.language, cfg.beam_size, cfg.with_context,
           cfg.prepare, cfg.classify, cfg.vad, cfg.vad_min_silence_ms, cfg.vad_speech_pad_ms,
           cfg.language_probe_seconds, cfg.whisper_args, cfg.enhance]
    if (cfg.enhance or "").strip().lower() == "auto" and getattr(cfg, "denoiser", "gtcrn") != "gtcrn":
        key.append(cfg.denoiser)
    prep = [[k, getattr(cfg, k, d)] for k, d in (("level", "auto"), ("silence", "auto"), ("denoise", "light"),
                                                ("vad_threshold", 0.5)) if getattr(cfg, k, d) != d]
    if prep:  # (other before-transcribing options: pieces saved with others aren't carried on)
        key.append(prep)
    return hashlib.sha1(json.dumps(key, default=str).encode()).hexdigest()[:16]


PARTIAL_VERSION = 1
SCAN_BATCH = 500   # files the catalogue is asked about at once (scan)
PROBE_MAX = 400    # files probed for their length (scan); the rest are estimated from their size
PROBE_FIRST = 24   # ... the first of them in list order, so the ETA has numbers early


@dataclasses.dataclass
class Partial:
    """What's done of a long file: transcribed pieces on the original media's clock, plus the
    decisions they were made with. Saved after every piece; a later run picks up from it."""
    fingerprint: str
    use_vad: bool
    note: str
    info: Dict[str, Any]                         # speech check / probe results, for the catalogue
    done: List[Tuple[float, float, List[T.Seg]]]  # (t0, t1, segments) per finished piece

    def dumps(self) -> str:
        return json.dumps({"version": PARTIAL_VERSION, **dataclasses.asdict(self)}, ensure_ascii=False)

    @classmethod
    def load(cls, path: Path) -> Optional["Partial"]:
        try:
            d = json.loads(path.read_text(encoding="utf-8"))
            if d.pop("version", None) != PARTIAL_VERSION:
                return None
            d["done"] = [(float(a), float(b), [(s, e, str(t)) for s, e, t in segs]) for a, b, segs in d["done"]]
            return cls(**d)
        except (OSError, ValueError, TypeError, KeyError):
            return None

    def seconds(self) -> float:
        return sum(b - a for a, b, _ in self.done)


@dataclasses.dataclass
class Resume:
    """Probe of a deferred (English) file: only the tail after `split_at` is left to transcribe."""
    fingerprint: str
    split_at: float     # where the probe ended, on the original media's clock (survives prepare changes)
    use_vad: bool
    note: str
    reason: str
    head: List[T.Seg]   # probe segments, times on the original media

    def dumps(self) -> str:
        return json.dumps({"version": MARKER_VERSION, **dataclasses.asdict(self)}, ensure_ascii=False)

    @classmethod
    def load(cls, path: Path) -> Optional["Resume"]:
        try:
            d = json.loads(path.read_text(encoding="utf-8"))
            if d.pop("version", None) != MARKER_VERSION:
                return None
            d["head"] = [(s, e, str(t)) for s, e, t in d["head"]]
            return cls(**d)
        except (OSError, ValueError, TypeError, KeyError):
            return None


# --------------------------------------------------------------------------- #
# The batch
# --------------------------------------------------------------------------- #
@dataclasses.dataclass
class Outcome:
    src: Path
    kind: str            # ok | skipped | no speech | english | deferred | voices | failed | not run
    status: str
    secs: float = 0.0
    audio_s: float = 0.0  # media seconds transcribed in this run
    trace: str = ""       # a failure's traceback (kept with the result: the recording page shows it)
    reused: bool = False  # the transcript of the same recording, done as another file (nothing transcribed)
    media_s: float = 0.0  # its length (no longer work to do: taken off the run's total)


@dataclasses.dataclass
class Job:
    """One file on its way through the stages (lives in its temp dir)."""
    src: Path
    tmp: Path
    lane: int = 0
    prepared: Optional[Path] = None
    samples: int = 0
    to_original: A.TimeMap = dataclasses.field(default_factory=lambda: A.TimeMap(()))
    junctions: List[int] = dataclasses.field(default_factory=list)
    spans: Optional[List[Tuple[int, int]]] = None
    use_vad: bool = True
    note: str = ""
    audio_s: float = 0.0
    on_gpu: bool = False
    prio: int = 0                                                    # worker-pool priority (2 = background)
    info: Dict[str, Any] = dataclasses.field(default_factory=dict)  # everything worth keeping in the DB
    done_samples: int = 0                                            # prepared samples transcribed so far
    running: Dict[str, Tuple[float, int]] = dataclasses.field(default_factory=dict)  # piece -> (fraction, samples)
    dedup: bool = False                                              # look for the same sound once decoded
    prints: bool = False                                             # print its sound (prints.py)

    def cut_points(self) -> List[int]:
        cuts = list(self.junctions)
        if self.use_vad and self.spans:
            cuts += [(e + s) // 2 for (_, e), (s, _) in zip(self.spans, self.spans[1:])]
        return cuts

    def timed(self, stage: str):
        job = self

        class _T:
            def __enter__(self):
                self.t = time.time()

            def __exit__(self, *exc):
                job.info.setdefault("timings", {})[stage] = round(time.time() - self.t, 2)
        return _T()


class Batch:
    def __init__(self, cfg: Settings, files: List[Path], json_mode: bool = False, quiet: bool = False,
                 features: Optional[Dict[str, str]] = None):
        self.cfg, self.files = cfg, files
        self.features = features or {}      # stage -> "" (on) or why it's off
        self.worker_cfg = types.SimpleNamespace(**as_dict(cfg))
        self.state = State(len(files))
        self.ui = make_reporter(self.state, json_mode, quiet)
        self.gpu: Optional[asyncio.Semaphore] = None
        self.tsem: Optional[asyncio.Semaphore] = None
        self.stopping: Optional[asyncio.Event] = None
        self.aborting = False
        self.halted = ""
        self.procs: Set[asyncio.subprocess.Process] = set()
        self.tmpdirs: Set[str] = set()
        from . import limit as LM
        self.capacity = LM.capacity(cfg)  # the most the settings or any schedule row asks (capped at the CPUs)
        self.eff_now: Dict[str, Any] = {}
        self.cpu_pool = Pool(self, "cpu", self.capacity["cpu_workers"])
        self.tr_pool = Pool(self, "translate", self.capacity["translate_workers"])
        self.finishers: Set[asyncio.Future] = set()
        self.resume: Dict[Path, Resume] = {}
        self.waiting: Set[Path] = set()
        self.failures: List[Tuple[Path, str]] = []
        self.audio_s = 0.0
        self.store = None
        self.run_id: Optional[int] = None
        self.report = open(cfg.report, "a", encoding="utf-8") if cfg.report else None
        self.voice_model = ""
        self.voices_indexed = 0
        self.voice_rules: List[Dict[str, Any]] = []  # collections' voice rules (voicerules.py), read at the start
        self.private: Set[Path] = set()  # files with parts left out by them: no partial transcripts on disk
        self.grouping: Dict[str, int] = {}
        self.last_signal = 0.0
        self.partial_saved = 0              # files stopped part-way with their finished pieces saved
        self.gpu_busy_s = 0.0               # whisper.cpp time summed over the GPU slots
        self.filtered: Dict[str, int] = {}  # files the ignore globs / filters left out, by reason
        self.stage_s: Dict[str, float] = {}  # seconds per stage, summed over this run's files
        self.started_at = 0.0
        self.known_durations: Dict[Path, float] = {}
        self.work: Optional[WorkQueue] = None
        self.keys: Dict[Path, str] = {}               # content keys decide() worked out, for process()
        self.same: Dict[Path, Dict[str, Any]] = {}    # file -> the done one whose transcript it reuses
        self.holding: Dict[str, Path] = {}            # content / sound key -> the file being transcribed with it
        self.held: Dict[Path, Set[str]] = {}          # file -> the keys it holds
        self.parked: Dict[str, List[Tuple[int, int, Path]]] = {}  # key -> copies waiting for it
        self.park_key: Dict[Path, str] = {}
        self.reused_parts = 0                         # files part of which was taken from another recording
        self.prints: Optional[P.Prints] = None        # what transcribed recordings sound like (reuse_parts)
        self.compacting: Optional[asyncio.Future] = None  # the index's runs being merged (a thread)

    # -- messages ------------------------------------------------------------ #
    def say(self, msg: str) -> None:
        self.ui.log(msg)

    def halt(self, message: str) -> None:
        if not self.halted:
            self.halted = message
            self.say(message)
        self.stopping.set()

    # -- signals ------------------------------------------------------------- #
    def on_signal(self, signame: str) -> None:
        now = time.time()
        if not self.stopping.is_set():
            self.stopping.set()
            self.last_signal = now
            self.state.stopping = (f"{signame}: finishing the files already on the GPU, starting nothing new "
                                   "(press again to quit now)")
            self.say(self.state.stopping)
            return
        self.hard_exit(signame)

    def hard_exit(self, signame: str) -> None:
        """Second signal: kill every child, drop temp dirs, exit now (finished outputs are already safe)."""
        self.aborting = True
        for p in list(self.procs):
            try:
                if p.returncode is None:
                    p.kill()
            except ProcessLookupError:
                pass
        for pool in (self.cpu_pool, self.tr_pool):
            for proc in pool.processes():
                try:
                    proc.kill()
                except Exception:
                    pass
        for d in list(self.tmpdirs):
            shutil.rmtree(d, ignore_errors=True)
        self.ui.stop()
        try:
            sys.stderr.write(f"\n{signame}: aborted\n")
            sys.stderr.flush()
        except (OSError, ValueError):
            pass
        os._exit(EXIT_INTERRUPTED)

    # -- subprocesses -------------------------------------------------------- #
    async def run_tool(self, cmd: List[str], on_line=None) -> Tuple[str, str]:
        """Run a tool in its own session (so terminal Ctrl-C doesn't hit it), streaming stderr lines to
        on_line. Raises ToolError with the last meaningful stderr lines on failure."""
        from . import logs
        started = time.monotonic()
        proc = await asyncio.create_subprocess_exec(
            *cmd, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE, start_new_session=True)
        self.procs.add(proc)
        err_lines: List[str] = []

        async def pump_err():
            while True:
                line = await proc.stderr.readline()
                if not line:
                    break
                s = line.decode(errors="replace")
                err_lines.append(s)
                if on_line:
                    on_line(s)
        try:
            out, _ = await asyncio.gather(proc.stdout.read(), pump_err())
            await proc.wait()
        finally:
            self.procs.discard(proc)
        err_text = "".join(err_lines)
        logs.ran(cmd, time.monotonic() - started, proc.returncode, err_text)
        if proc.returncode != 0:
            lines = [l for l in err_text.splitlines() if l.strip() and "_print_timings" not in l]
            raise ToolError(f"{Path(cmd[0]).name} exit {proc.returncode}: {' | '.join(lines[-2:])}", err_text)
        return out.decode(errors="replace"), err_text

    async def ffmpeg(self, *args: str) -> Tuple[str, str]:
        return await self.run_tool([self.ffmpeg_bin, "-nostdin", "-hide_banner", "-y", *args])

    def checkpoint(self, job: Job) -> None:
        """After the first signal, a file that hasn't reached the GPU yet is dropped."""
        if self.stopping.is_set() and not job.on_gpu:
            raise Abandoned()

    def stage(self, job: Job, name: str, frac: Optional[float] = None) -> None:
        self.state.lane(job.lane, job.src.name, name, frac, job.audio_s or None)

    # -- deferred-file probes ------------------------------------------------ #
    def defer(self, src: Path, resume: Resume) -> None:
        self.resume[src] = resume
        try:
            write_atomic(outputs(src).deferred, resume.dumps())
        except OSError as e:
            self.say(f"can't save the probe next to {src.name} ({e}); kept for this run only")

    def load_resume(self, src: Path) -> Optional[Resume]:
        if src in self.resume:
            return self.resume[src]
        c = self.cfg
        if c.existing == "overwrite" or not c.language_probe_seconds:
            return None
        marker = outputs(src).deferred
        if not marker.is_file():
            return None
        r = Resume.load(marker)
        if r is None or r.fingerprint != fingerprint(c, src):
            return None
        self.resume[src] = r
        return r

    def forget(self, src: Path) -> None:
        self.resume.pop(src, None)
        unlink(outputs(src).deferred)
        unlink(outputs(src).partial)

    # -- partial progress ------------------------------------------------------ #
    def load_partial(self, src: Path) -> Optional[Partial]:
        """The pieces an earlier (stopped) run finished, if they still fit the file and the settings."""
        c = self.cfg
        path = outputs(src).partial
        if c.existing == "overwrite" or not path.is_file():
            return None
        part = Partial.load(path)
        if part is None or part.fingerprint != fingerprint(c, src):
            return None
        return part

    def save_partial(self, src: Path, part: Partial) -> None:
        if src in self.private:
            return  # voice rules leave parts of it out: nothing of it is written before they're applied
        try:
            write_atomic(outputs(src).partial, part.dumps())
        except OSError as e:
            self.say(f"can't save progress next to {src.name} ({e})")

    def plan_pieces(self, job: "Job", start: int, part: Partial) -> List[Tuple[int, int]]:
        """What's left of prepared[start:] after the saved pieces, cut at pauses into pieces of about
        checkpoint_minutes (all of it in one piece when that's 0)."""
        sr = A.SR
        spans = []
        for t0, t1, _ in part.done:
            a = int(round(job.to_original.inverse(t0) * sr))
            b = int(round(job.to_original.inverse(t1) * sr))
            if b > a:
                spans.append((a, b))
        spans.sort()
        gaps, cur = [], start
        for a, b in spans:
            if a > cur:
                gaps.append((cur, a))
            cur = max(cur, b)
        if cur < job.samples:
            gaps.append((cur, job.samples))
        gaps = [(a, b) for a, b in gaps if b - a >= sr // 2]  # rounding slivers between saved pieces
        target = int(self.cfg.checkpoint_minutes * 60 * sr)
        if target <= 0:
            return gaps
        cuts = sorted(set(job.cut_points()))
        pieces = []
        for a, b in gaps:
            while b - a > target * 1.5:
                inner = [x - a for x in cuts if a < x < b]
                cut = a + A.choose_split(target, b - a, inner)
                pieces.append((a, cut))
                a = cut
            pieces.append((a, b))
        return pieces

    async def run_pieces(self, job: "Job", pieces: List[Tuple[int, int]], part: Partial, save: bool) -> None:
        """Transcribe pieces (up to one per GPU slot at a time); each finished piece is saved. When
        stopping, pieces already on the GPU finish and are kept; the rest don't start."""
        gate = asyncio.Semaphore(max(1, (self.eff_now or {}).get("workers") or self.cfg.workers))
        failed: List[BaseException] = []

        async def one(i: int, a: int, b: int) -> None:
            async with gate:
                if failed:
                    return
                # stopping: a saved file stops between pieces; an unsaved one already on the GPU finishes
                if self.stopping.is_set() and (save or not job.on_gpu):
                    raise Abandoned("stopped part-way; progress saved" if save and part.done else "")
                try:
                    segs = await self.whisper(job, a, b, f"p{i}", stoppable=save)
                except Abandoned:
                    raise
                except BaseException as e:
                    failed.append(e)
                    raise
                t0, t1 = job.to_original(a / A.SR), job.to_original(b / A.SR, True)
                part.done.append((round(t0, 3), round(t1, 3), segs))
                job.done_samples += b - a
                if save:
                    self.save_partial(job.src, part)

        tasks = [asyncio.ensure_future(one(i, a, b)) for i, (a, b) in enumerate(pieces)]
        try:
            results = await asyncio.gather(*tasks, return_exceptions=True)
        except BaseException:
            for t in tasks:
                t.cancel()
            await asyncio.gather(*tasks, return_exceptions=True)
            raise
        errors = [r for r in results if isinstance(r, BaseException)]
        real = [e for e in errors if not isinstance(e, Abandoned)]
        if real:
            raise real[0]
        if errors:
            if part.done and save:
                self.partial_saved += 1
            raise errors[0]

    # -- metadata ------------------------------------------------------------- #
    async def metadata(self, src: Path, media: Optional[Path] = None) -> Dict[str, Any]:
        """ffprobe (or ffmpeg -i) of the file, filesystem facts, .whisper archive metadata, content key."""
        meta: Dict[str, Any] = {"fs": A.fs_info(src), "archive": A.archive_meta(src)}
        try:  # everything else the filesystem says (inode, owner, flags, extended attributes...): kept, never in the way
            from . import fsmeta
            meta["fs"]["deep"] = fsmeta.capture(src)
        except Exception as e:
            from .logs import log
            log.debug("fs metadata of %s: %s", src, e)
        target = str(media or src)
        cmd = A.probe_cmd(target)
        probe = None
        if cmd:
            try:
                out, _ = await self.run_tool(cmd)
                probe = json.loads(out or "{}")
                meta["info"] = A.media_info(probe)
            except (ToolError, ValueError):
                probe = None
        if probe is None:
            try:
                await self.run_tool([self.ffmpeg_bin, "-hide_banner", "-nostdin", "-i", target])
            except ToolError as e:  # ffmpeg -i always "fails" without an output; its stderr is the report
                meta["info"] = A.media_info_from_ffmpeg(e.stderr)
        meta["probe"] = probe
        meta.setdefault("info", {})
        meta["content_key"] = await asyncio.to_thread(A.content_key, src, meta["fs"]["size"])
        return meta

    # -- stages ---------------------------------------------------------------- #
    async def prepare(self, job: Job, restore: bool = True) -> None:
        """Decode -> measure -> (restore) -> denoise -> adaptive silence removal -> level -> job.prepared.
        Intermediate WAVs are deleted as soon as they're consumed."""
        c, src, tmp = self.cfg, job.src, job.tmp
        media = src
        if src.suffix.lower() == ".whisper":
            media = await asyncio.to_thread(A.extract_whisper_audio, src, tmp)  # archives can be large
        if self.store is not None and "meta" not in job.info:
            self.stage(job, "metadata")
            job.info["meta"] = await self.metadata(src, media)
        raw = tmp / "raw.wav"
        self.stage(job, "decode")
        with job.timed("decode"):
            try:
                await self.ffmpeg("-v", "error", "-i", str(media), "-vn", "-ar", str(A.SR), "-ac", "1",
                                  "-c:a", "pcm_s16le", str(raw))
            except ToolError as e:
                if A.NO_AUDIO.search(e.stderr):
                    raise Skip("no audio stream") from None
                if not A.UNREADABLE.search(e.stderr):
                    raise
                # ffmpeg won't open it: see what it is (by its bytes) and try another way in
                args, readable, what = await asyncio.to_thread(A.rescue, Path(media), tmp,
                                                               lambda m: self.say(f"{src.name}: {m}"))
                if args is None:
                    raise ToolError(f"can't read it: {what}", e.stderr) from None
                self.say(f"{src.name}: {what}; read it that way")
                job.info["read_as"] = {"what": what, "options": args}
                await self.ffmpeg("-v", "error", *args, "-i", str(readable), "-vn", "-ar", str(A.SR), "-ac", "1",
                                  "-c:a", "pcm_s16le", str(raw))
        job.audio_s = await asyncio.to_thread(A.frames, raw) / A.SR
        if job.dedup:
            await self.same_sound(job, raw)
        if job.prints:
            self.stage(job, "print")
            try:
                with job.timed("print"):
                    job.info["_print"] = await self.cpu_pool(P.compute, str(raw), prio=job.prio)
            except (OSError, ValueError, RuntimeError) as e:
                logger.debug("%s: not printed: %s", job.src, e)
        self.stage(job, "measure")
        with job.timed("quality"):
            job.info["quality"] = q = await self.cpu_pool(A.quality, str(raw), prio=job.prio)
        steps = []
        try:
            steps = A.plan_steps(c.enhance, q, [s for s, why in self.features.get("restore", {}).items() if not why],
                                 c.denoiser)
        except ValueError as e:
            self.say(str(e))
        if restore and (steps or c.save_restored):
            raw = await self.restore(job, media, raw, steps, q)
        if media != src:
            unlink(media)
        if not c.prepare:
            job.prepared, job.samples = raw, await asyncio.to_thread(A.frames, raw)
            return
        den, enh, prepared = tmp / "den.wav", tmp / "enh.wav", tmp / "prepared.wav"
        self.stage(job, "denoise")
        with job.timed("prepare"):
            if (c.denoise or "light") == "off":  # (as decoded: the light filter left out)
                os.replace(raw, den)
            else:
                await self.ffmpeg("-v", "error", "-i", str(raw), "-af", A.DENOISE, "-c:a", "pcm_s16le", str(den))
                unlink(raw)
            stdout, _ = await self.ffmpeg("-i", str(den), "-af", A.ASTATS, "-f", "null", "-")
            floor = A.noise_floor_from_astats(stdout)
            if floor is None:
                raise Skip("decodes to digital silence")
            speech = A.speech_level_from_astats(stdout)
            # how far quiet voices are lifted, and how eagerly pauses are cut (auto: by how close the speech is
            # to the room's noise - whispers and far voices get a strong lift and only long pauses cut)
            lift = (c.level or "auto").lower()
            if lift == "auto":
                lift = A.auto_lift(floor, speech)
            cut = (c.silence or "auto").lower()
            if cut == "auto":
                cut = "gentle" if lift in ("strong", "whisper") else "normal"
            total = await asyncio.to_thread(A.duration, den)
            thresh: Optional[float] = None
            if cut == "off":
                spans = [(0.0, total)]
            else:
                margin, shortest = A.SILENCE.get(cut, A.SILENCE["normal"])
                thresh = min(max(floor + margin, A.THRESH_FLOOR_DB), A.THRESH_CEIL_DB)
                self.stage(job, "silence")
                _, stderr = await self.ffmpeg("-i", str(den), "-af", f"silencedetect=noise={thresh}dB:d={shortest}",
                                              "-f", "null", "-")
                spans = A.speech_segments_from_silencedetect(stderr, total)
                if not spans:
                    raise Skip(f"nothing above silence threshold ({thresh:.1f} dB)")
            self.stage(job, "level")
            chain = A.level_filter(lift)
            if chain:
                await self.ffmpeg("-v", "error", "-i", str(den), "-af", chain, "-c:a", "pcm_s16le", str(enh))
                unlink(den)
            else:
                os.replace(den, enh)
            ranges = await self.cpu_pool(A.cut_spans, str(enh), spans, str(prepared), prio=job.prio)
            unlink(enh)
        job.prepared, job.samples = prepared, sum(b - a for a, b in ranges)
        job.to_original = A.TimeMap((a / A.SR, b / A.SR) for a, b in ranges)
        job.junctions = list(itertools.accumulate(b - a for a, b in ranges))[:-1]
        job.info["speech"] = {"noise_floor_db": floor, "silence_threshold_db": thresh,
                              "kept_s": round(job.samples / A.SR, 2), "media_s": round(job.audio_s, 2),
                              "speech_db": speech, "lift": lift, "silence": cut,
                              **({"light_filter": False} if (c.denoise or "light") == "off" else {})}

    async def same_sound(self, job: Job, raw: Path) -> None:
        """Decoded: the same sound done before as another file (re-tagged, in another container) -> Reuse; being
        transcribed in another lane right now -> Park. Its key is kept with it either way."""
        try:
            key = await asyncio.to_thread(A.audio_key, raw)
        except (OSError, ValueError) as e:
            logger.debug("%s: no sound key: %s", job.src, e)
            return
        job.info["audio_key"] = key
        self.hold(job.src, key)  # from here on another copy waits for this one
        dup = await self.store.same_sound(key, str(job.src.resolve()))
        if dup:
            raise Reuse(dup, key)

    async def reuse_parts(self, job: Job, part: Partial) -> None:
        """Stretches of this recording that are the same sound as part of one transcribed before (prints.find):
        that one's lines there are this one's (moved to its times), as pieces already done - whisper gets the rest.
        A stretch's lines are those well inside it, from the pause before the first to the pause after the last."""
        me = await self.store.media_id(str(job.src.resolve()))
        try:
            found = await asyncio.to_thread(P.find, self.prints, job.info["_print"], [me] if me else [])
        except Exception as e:  # a damaged prints file costs this, not the transcript
            self.say(f"{job.src.name}: couldn't look for parts heard before ({type(e).__name__}: {e})")
            return
        used: List[Dict[str, Any]] = []
        margin = 0.4  # a stretch starts at its first landmark: lines from a little after it (its end reaches past
        #               its last landmark already: prints.find adds the landmarks' reach)
        for mid, start, end, shift in found:
            row = await self.store._one("SELECT m.name, m.content_key, r.kind FROM media m JOIN results r ON "
                                        "r.media_id = m.id WHERE m.id = ?", (mid,))
            kept = await asyncio.to_thread(self.prints.get, mid)
            if not row or not kept or (row["content_key"] and kept["content_key"]
                                       and row["content_key"] != kept["content_key"]):
                await asyncio.to_thread(self.prints.forget, [mid])  # a recording the catalogue no longer has
                continue
            if row["kind"] != "ok":
                continue
            segs = [r for r in await self.store.segments(mid)
                    if r["text"] and r["t0"] is not None and r["t1"] is not None]
            there0, there1 = start + shift, end + shift
            inside = [i for i, r in enumerate(segs) if r["t0"] >= there0 + margin and r["t1"] <= there1]
            if not inside:
                continue
            i0, i1 = inside[0], inside[-1]
            first, last = segs[i0]["t0"], segs[i1]["t1"]
            lo = (segs[i0 - 1]["t1"] + first) / 2 if i0 > 0 and segs[i0 - 1]["t1"] <= first else first - 0.2
            hi = (last + segs[i1 + 1]["t0"]) / 2 if i1 + 1 < len(segs) and segs[i1 + 1]["t0"] >= last else last + 0.2
            lo, hi = max(lo, there0, first - 1.0), min(hi, there1, last + 1.0)
            a, z = max(0.0, lo - shift), min(job.audio_s or hi - shift, hi - shift)
            if z - a < 1.0 or any(not (z <= d0 or a >= d1) for d0, d1, _ in part.done):
                continue
            lines = [(round(r["t0"] - shift, 3), round(r["t1"] - shift, 3), r["text"]) for r in segs[i0:i1 + 1]]
            part.done.append((round(a, 3), round(z, 3), lines))
            used.append({"media_id": mid, "name": row["name"], "start": round(a, 2), "end": round(z, 2),
                         "at": round(lo, 2), "lines": len(lines)})
        if used:
            part.done.sort(key=lambda d: d[0])
            job.info["reused_parts"] = used
            job.info["reused_s"] = secs = round(sum(u["end"] - u["start"] for u in used), 1)
            self.say(f"{job.src.name}: {_fmt(secs)} of it heard before in "
                     f"{', '.join(dict.fromkeys(u['name'] for u in used))}: those lines are taken from there")

    async def keep_print(self, mid: Optional[int], info: Dict[str, Any]) -> None:
        """The print of a recording just transcribed, kept for finding parts of it in others later."""
        made = info.pop("_print", None)
        if not made or mid is None or self.prints is None:
            return
        key = (info.get("meta") or {}).get("content_key")
        try:
            await asyncio.to_thread(self.prints.save, mid, key, made)
            if self.compacting is None and await asyncio.to_thread(self.prints.due):
                self.compacting = asyncio.ensure_future(self.compact_prints())
        except Exception as e:
            self.say(f"prints: couldn't keep the print of #{mid} ({type(e).__name__}: {e})")

    async def compact_prints(self) -> None:
        """Merge the index's runs in the background (a thread; the lanes don't wait for it)."""
        try:
            await asyncio.to_thread(self.prints.compact)
        except P.Stopped:
            pass
        except Exception as e:
            self.say(f"prints: merging the index failed ({type(e).__name__}: {e}); it's tried again later")
        finally:
            self.compacting = None

    async def tidy_prints(self) -> None:
        """Prints of recordings no longer in the catalogue go (their ids could be another recording's later)."""
        try:
            have = await asyncio.to_thread(self.prints.ids)
            gone = []
            for i in range(0, len(have), 500):
                part = have[i:i + 500]
                rows = await self.store._all(f"SELECT id FROM media WHERE id IN ({','.join('?' * len(part))})", part)
                gone += sorted(set(part) - {r["id"] for r in rows})
            if gone:
                await asyncio.to_thread(self.prints.forget, gone)
        except Exception as e:
            self.say(f"prints: {type(e).__name__}: {e} (parts heard before aren't looked for in this run)")
            self.prints = None

    async def print_wanted(self, row: Optional[Dict[str, Any]]) -> bool:
        """A file transcribed before has no print yet (transcribed by an older pytts, or the prints were deleted)."""
        if self.prints is None or not row or row.get("kind") != "ok" or row.get("reused_from"):
            return False
        try:
            return not await asyncio.to_thread(self.prints.has, row["id"])
        except Exception:
            return False

    async def print_only(self, src: Path, lane: int) -> Optional[Dict[str, Any]]:
        """Decode a file and print its sound, nothing else (a file transcribed before)."""
        with tempfile.TemporaryDirectory(prefix="pytts_") as t:
            self.tmpdirs.add(t)
            try:
                tmp, media = Path(t), src
                if src.suffix.lower() == ".whisper":
                    media = await asyncio.to_thread(A.extract_whisper_audio, src, tmp)
                raw = tmp / "raw.wav"
                self.state.lane(lane, src.name, "print")
                await self.ffmpeg("-v", "error", "-i", str(media), "-vn", "-ar", str(A.SR), "-ac", "1",
                                  "-c:a", "pcm_s16le", str(raw))
                return await self.cpu_pool(P.compute, str(raw), prio=2)
            except Exception as e:  # (a file that won't decode now: no print, nothing else changes)
                logger.debug("%s: not printed: %s", src, e)
                return None
            finally:
                self.tmpdirs.discard(t)

    async def restore(self, job: Job, media: Path, raw: Path, steps: List[str], q: Dict[str, Any]) -> Path:
        """Repair the recording before the ASR chain: DSP steps (ffmpeg) then model steps (worker),
        sample-aligned throughout. Returns the 16 kHz input for the rest of prepare."""
        c, tmp = self.cfg, job.tmp
        names = {s.split(":")[0] for s in steps}
        hi_rate = c.save_restored or bool(names & {"isolate", "lavasr", "vocals", "audiosep"})
        src_wav = raw
        self.stage(job, "restore")
        with job.timed("restore"):
            if hi_rate:  # work from a 48 kHz decode so the listening copy keeps the full band
                src_wav = tmp / "rin.wav"
                await self.ffmpeg("-v", "error", "-i", str(media), "-vn", "-ar", "48000", "-ac", "1",
                                  "-c:a", "pcm_s16le", str(src_wav))
            flt = A.dsp_filter(steps, q)
            if flt:
                dsp = tmp / "rdsp.wav"
                await self.ffmpeg("-v", "error", "-i", str(src_wav), "-af", flt, "-c:a", "pcm_s16le", str(dsp))
                if src_wav != raw:
                    unlink(src_wav)
                src_wav = dsp
            model_steps = [s for s in steps if s.split(":")[0] in A.MODEL_STEPS]
            report: Dict[str, Any] = {"steps": steps}
            if model_steps:
                out = tmp / "rmodel.wav"
                report.update(await self.cpu_pool(
                    _restore_worker, str(src_wav), str(out), model_steps, c.device, str(CACHE_DIR), c.audiosep_dir,
                    q.get("bandwidth_hz"), c.threads))
                if src_wav != raw:
                    unlink(src_wav)
                src_wav = out
            report["steps"] = steps
            job.info["restore"] = report
            if c.save_restored:
                dest = outputs(job.src).restored
                await self.ffmpeg("-v", "error", "-i", str(src_wav), "-af", "loudnorm=I=-18:TP=-1.5:LRA=11",
                                  "-ar", str(report.get("sample_rate") or 48000), "-c:a", "flac", str(dest) + ".partial.flac")
                os.replace(str(dest) + ".partial.flac", dest)
                job.info.setdefault("outputs", []).append(str(dest))
            if src_wav == raw:
                return raw
            out16 = tmp / "raw16.wav"
            await self.ffmpeg("-v", "error", "-i", str(src_wav), "-ar", str(A.SR), "-ac", "1", "-c:a", "pcm_s16le",
                              str(out16))
            unlink(src_wav)
            unlink(raw)
            return out16

    async def speech_check(self, job: Job) -> None:
        """inaVAMOS + Silero in one worker visit: skip music, and decide whether to trust Silero."""
        c = self.cfg
        classify = c.classify and not self.features.get("classify")
        vad = c.vad and not self.features.get("vad")
        job.use_vad = vad
        if not (classify or vad):
            return
        self.stage(job, "speech check")
        with job.timed("speech_check"):
            category, ina, job.spans, cmp = await self.cpu_pool(analyse, str(job.prepared), classify, vad)
        sp = job.info.setdefault("speech", {})
        sp.update(category=category, inavamos_speech_s=round(ina, 1))
        if cmp.get("sampled"):
            sp["inavamos_checked_s"] = cmp.get("sample_s")
        if classify:
            if category == "music_likely":
                raise Skip("music only (inaVAMOS)")
            if vad and cmp.get("ina_cmp", 0) > 0 and job.spans is not None:
                # Silero misses quiet/far-field speech (max prob < 0.5). When it keeps under half of
                # what inaVAMOS calls speech, the detectors disagree: keep the audio rather than drop speech.
                silero = sum(b - a for a, b in job.spans) / A.SR
                sp["silero_speech_s"] = round(silero, 1)
                if cmp["silero_cmp"] < VAD_AGREEMENT_MIN * cmp["ina_cmp"]:
                    job.use_vad, job.note = False, f"vad off: silero {silero:.0f}s vs inaVAMOS {ina:.0f}s"
        sp["use_vad"] = job.use_vad

    async def whisper(self, job: Job, start: int, end: int, tag: str, stoppable: bool = False) -> List[T.Seg]:
        """Transcribe prepared[start:end) (samples), keeping only VAD speech when job.use_vad.
        Returns segments timed on the original media (None times if whisper.cpp gave none)."""
        pieces = A.speech_pieces(job.spans if job.use_vad else None, start, end)
        if not pieces:
            return []
        speech = job.tmp / f"{tag}.speech.wav"
        await self.cpu_pool(A.write_pieces, str(job.prepared), str(speech), pieces)
        c, base = self.cfg, job.tmp / f"{tag}.out"
        cmd = [c.whisper_bin, "-m", c.model, "-l", c.language, "-t", str(c.threads),
               "-bs", str(c.beam_size), "-np", "-pp", "-otxt", "-oj", "-of", str(base)]
        cmd += ([] if c.with_context else ["-mc", "0"]) + shlex.split(c.whisper_args) + ["-f", str(speech)]
        label = "whisper" if tag != "head" else "whisper probe"
        piece = tag.startswith("p")
        self.checkpoint(job)
        if not job.running:
            self.stage(job, label + " (queued)", self.file_fraction(job) if piece else None)
        async with self.gpu:
            self.checkpoint(job)
            if stoppable and self.stopping.is_set():  # queued piece of a checkpointed file: it waits for the next run
                raise Abandoned("stopped part-way; progress saved")
            job.on_gpu = True

            def progress(line: str) -> None:
                m = PROGRESS.search(line)
                if not m:
                    return
                frac = min(int(m[1]), 100) / 100
                if piece:
                    job.running[tag] = (frac, end - start)
                    self.stage(job, label, self.file_fraction(job))
                else:
                    self.stage(job, label, frac)
            progress("progress = 0%")
            t = time.time()
            try:
                await self.run_tool(cmd, on_line=progress)
            finally:
                dt = time.time() - t
                self.gpu_busy_s += dt
                job.running.pop(tag, None)
            timings = job.info.setdefault("timings", {})
            if piece:
                timings["whisper"] = round(timings.get("whisper", 0.0) + dt, 2)
                timings["whisper_pieces"] = timings.get("whisper_pieces", 0) + 1
            else:
                timings[f"whisper_{tag}"] = round(dt, 2)
        unlink(speech)
        to_prepared = A.TimeMap((a / A.SR, b / A.SR) for a, b in pieces)

        def clock(t: Optional[float], end_: bool) -> Optional[float]:
            return None if t is None else round(job.to_original(to_prepared(t, end_), end_), 3)

        return [(clock(s, False), clock(e, True), text) for s, e, text in T.read_whisper_output(base)]

    @staticmethod
    def file_fraction(job: "Job") -> float:
        """How much of a file's prepared audio is transcribed, counting pieces still on the GPU."""
        if not job.samples:
            return 0.0
        live = sum(f * n for f, n in job.running.values())
        return min(1.0, (job.done_samples + live) / job.samples)

    def voices_wanted(self) -> bool:
        return self.cfg.diarize != "off" and not self.features.get("voice")

    def gating(self) -> bool:
        """Who speaks decides what's transcribed (only_known_voices, or collections' voice rules), and it can be
        told: voiceprints work and there's a catalogue of voices."""
        # (a transcribe rule only matters with only_known_voices; a don't rule always does)
        leave_out = any(r["action"] == "skip" for r in self.voice_rules)
        return bool((self.cfg.only_known_voices or leave_out) and self.voices_wanted() and self.store is not None)

    def named_count(self) -> bool:
        """Voices you've named count as known (known_voices: named), not just those of collections' rules."""
        return (getattr(self.cfg, "known_voices", "named") or "named") != "collections"

    async def rule_hits(self, vp: Optional[Dict[str, Any]], min_seconds: float = 2.0) -> Dict[int, Set[str]]:
        """For each voice the rules name: the file's speakers (labels) that are that voice, by its prints."""
        if not vp or self.store is None or not self.voice_rules:
            return {}
        import numpy as np
        from .voice import centroids
        ids = {v for r in self.voice_rules for v in r["voices"]}
        voices = await self.store.voice_vectors(ids)
        talk: Dict[str, float] = {}
        for a, b, lab in vp["turns_s"]:
            talk[lab] = talk.get(lab, 0.0) + max(0.0, b - a)
        out: Dict[int, Set[str]] = {}
        for lab, vec in centroids(vp["embs"], vp["labels"]).items():
            if talk.get(lab, 0.0) < min_seconds:
                continue
            c = np.asarray(vec, dtype=np.float32)
            c = c / max(float(np.linalg.norm(c)), 1e-9)
            for vid, _, vc, members in voices:
                if vc.shape != c.shape or float(vc @ c) < self.cfg.group_sim:
                    continue
                alike = [float(m @ c) for m in members if m.shape == c.shape]
                if not alike or max(alike) >= self.cfg.group_sim:
                    out.setdefault(vid, set()).add(lab)
        return out

    async def voice_decision(self, vp: Optional[Dict[str, Any]], decided: bool,
                             info: Dict[str, Any]) -> Tuple[Optional[Set[str]], Set[str], str]:
        """What of a file is transcribed, by who speaks in it: (the speakers to keep, None = everyone; the
        speakers to leave out; why it isn't transcribed at all, '' when it is). decided: an earlier run already
        chose to transcribe it (resuming), so only the leaving out still applies."""
        from . import voicerules as VR
        hits = await self.rule_hits(vp)  # a couple of seconds is enough to leave someone out ...
        names = {vid: name for vid, name, _, _ in await self.store.voice_vectors(hits)} if hits else {}
        talk: Dict[str, float] = {}
        for a, b, lab in (vp or {}).get("turns_s") or []:
            talk[lab] = talk.get(lab, 0.0) + max(0.0, b - a)

        def matched(action: str, scope: str) -> List[Tuple[Dict[str, Any], Set[str], List[str]]]:
            out = []
            for r in self.voice_rules:
                if r["action"] == action and r["scope"] == scope:
                    labs = set().union(*[hits.get(v, set()) for v in r["voices"]]) if r["voices"] else set()
                    if action == "transcribe":  # ... to make a recording transcribed, as for named voices: 4 s
                        labs = {lab for lab in labs if talk.get(lab, 0.0) >= 4.0}
                    if labs:
                        out.append((r, labs, sorted({names[v] for v in r["voices"] if hits.get(v, set()) & labs})))
            return out
        skip_file = matched("skip", "file")
        if skip_file:
            r, _, who = skip_file[0]
            info["voice_rules"] = {"skipped": VR.describe(r), "voices": who}
            return None, set(), f"{', '.join(who)} speaks in it, and {VR.describe(r)}"
        drop = set().union(*[labs for _, labs, _ in matched("skip", "parts")])
        applied = [VR.describe(r) for r, _, _ in matched("skip", "parts")]
        keep: Optional[Set[str]] = None
        if self.cfg.only_known_voices and not decided:
            known = await self.known_voices(vp) if self.named_count() else []
            whole = matched("transcribe", "file")
            parts = matched("transcribe", "parts")
            if known or whole:
                info["known_voices"] = sorted(set(known) | {n for _, _, who in whole for n in who})
            elif parts:
                keep = set().union(*[labs for _, labs, _ in parts]) - drop
                applied += [VR.describe(r) for r, _, _ in parts]
                info["known_voices"] = sorted({n for _, _, who in parts for n in who})
            else:
                return None, set(), ("no known voice speaks in it" if vp else "no voices found")
        if applied:
            info["voice_rules"] = {"applied": applied}
        return keep, drop, ""

    async def mute(self, job: "Job", vp: Dict[str, Any], keep: Optional[Set[str]], drop: Set[str]) -> None:
        """Silence what isn't to be transcribed, before whisper hears any of it: the speakers left out (a little
        either side), and with keep, everything but those speakers' turns."""
        import numpy as np
        import soundfile as sf
        if Path(job.tmp) not in Path(job.prepared).parents:
            return  # (only ever the working copy)
        pad = int(0.25 * A.SR)
        turns = vp.get("turns") or []
        data, sr = sf.read(str(job.prepared), dtype="float32", always_2d=False)
        n = len(data)
        quiet = np.zeros(n, dtype=bool)
        if keep is not None:
            quiet[:] = True
            for a, b, lab in turns:
                if lab in keep:
                    quiet[max(0, int(a) - pad):min(n, int(b) + pad)] = False
        for a, b, lab in turns:
            if lab in drop:
                quiet[max(0, int(a) - pad):min(n, int(b) + pad)] = True
        if quiet.any():
            data[quiet] = 0.0
            info = sf.info(str(job.prepared))
            sf.write(str(job.prepared), data, sr, subtype=info.subtype)

    async def known_voices(self, vp: Optional[Dict[str, Any]], min_seconds: float = 4.0) -> List[str]:
        """Named voices (not "Unknown N") that speak in a file, by its voiceprints. Same test as grouping:
        alike enough to the voice and to one of its speakers."""
        if not vp or self.store is None:
            return []
        import numpy as np
        from .voice import centroids
        named = await self.store.named_voice_vectors()
        if not named:
            return []
        talk: Dict[str, float] = {}
        for a, b, lab in vp["turns_s"]:
            talk[lab] = talk.get(lab, 0.0) + max(0.0, b - a)
        sim, found = self.cfg.group_sim, set()
        for lab, vec in centroids(vp["embs"], vp["labels"]).items():
            if talk.get(lab, 0.0) < min_seconds:
                continue  # a few words aren't enough to say who it is
            c = np.asarray(vec, dtype=np.float32)
            c = c / max(float(np.linalg.norm(c)), 1e-9)
            for name, vc, members in named:
                if vc.shape != c.shape or float(vc @ c) < sim:
                    continue
                alike = [float(m @ c) for m in members if m.shape == c.shape]
                if not alike or max(alike) >= sim:
                    found.add(name)
        return sorted(found)

    async def voiceprints(self, job: Job) -> Optional[Dict[str, Any]]:
        """Speaker turns + voiceprints for the whole prepared file, mapped to the media clock."""
        c = self.cfg
        spans = job.spans if job.use_vad else None
        backend = "pyannote" if c.diarize == "pyannote" else "windows"
        from .voice import voiceprint
        t = time.time()
        vp = await self.cpu_pool(voiceprint, str(job.prepared), spans, self.voice_model, c.device, c.threads,
                                 backend, c.pyannote_model, prio=max(1, job.prio))
        job.info.setdefault("timings", {})["voiceprints"] = round(time.time() - t, 2)
        job.info["voice_model"] = vp.get("model")  # indexed (even when no voice was found): not redone
        if vp.get("note"):
            self.say(f"{job.src.name}: {vp['note']}")
        if not vp["windows"]:
            return None
        m = job.to_original
        vp["windows_s"] = [(round(m(a / A.SR), 3), round(m(b / A.SR, True), 3)) for a, b in vp["windows"]]
        vp["turns_s"] = [(round(m(a / A.SR), 3), round(m(b / A.SR, True), 3), lab) for a, b, lab in vp["turns"]]
        return vp

    async def transcribe(self, src: Path, out: Outputs, deferred: bool, lane: int,
                         job_info: Dict[str, Any]) -> Tuple[str, float, List[T.Seg], List[Optional[str]],
                                                            Optional[Dict[str, Any]]]:
        """Returns (label, media seconds, segments, speakers, voiceprints)."""
        c = self.cfg
        resume = self.resume.get(src) if deferred else None
        part = self.load_partial(src)
        with tempfile.TemporaryDirectory(prefix="pytts_") as t:
            self.tmpdirs.add(t)
            try:
                fresh = resume is None and part is None
                job = Job(src, Path(t), lane=lane, info=job_info, dedup=self.dedup(),
                          prints=self.prints is not None)
                await self.prepare(job)
                self.checkpoint(job)
                if resume is not None or part is not None:
                    # decisions already made for this file: keep them, so every piece agrees
                    job.use_vad, job.note = (resume.use_vad, resume.note) if resume else (part.use_vad, part.note)
                    if part is not None:
                        job.info.update({k: v for k, v in part.info.items() if v is not None})
                    if job.use_vad:
                        self.stage(job, "vad")
                        _, _, job.spans, _ = await self.cpu_pool(analyse, str(job.prepared), False, True,
                                                                 prio=job.prio)
                else:
                    await self.speech_check(job)
                self.checkpoint(job)
                resumed = part is not None and bool(part.done)
                if part is None:
                    part = Partial(fingerprint(c, src), job.use_vad, job.note,
                                   {"speech": job.info.get("speech")}, [])
                elif resumed:
                    self.say(f"{src.name}: resuming, {_fmt(part.seconds())} of it done in an earlier run")
                    job_info["resumed_s"] = round(part.seconds(), 1)
                gate_vp = None
                keep: Optional[Set[str]] = None
                drop: Set[str] = set()
                decided = resume is not None or bool(part.done)
                if self.gating() and (not decided or self.voice_rules):
                    # who speaks decides what's transcribed: voiceprints before any whisper
                    self.stage(job, "voiceprints")
                    gate_vp = await self.voiceprints(job)
                    keep, drop, why = await self.voice_decision(gate_vp, decided, job_info)
                    if why:
                        raise VoicesOnly(why, gate_vp, job.audio_s)
                    if gate_vp and (keep is not None or drop):
                        self.private.add(src)
                        await self.mute(job, gate_vp, keep, drop)
                if job.info.get("_print") and fresh and not part.done:
                    await self.reuse_parts(job, part)  # lines heard before in another recording: pieces done
                target = c.checkpoint_minutes * 60 * A.SR
                # Language probe: transcribe the opening (ending at a pause); if it reads English, defer
                # the file so Roman Urdu goes first. A deferred file comes back for its tail only.
                probe = 0.0 if deferred else c.language_probe_seconds
                head: List[T.Seg] = []
                start = 0
                vtask = None
                if resume is not None:
                    head = list(resume.head)
                    start = min(max(int(round(job.to_original.inverse(resume.split_at) * A.SR)), 0), job.samples)
                elif part.done or part.info.get("probe"):
                    pass  # an earlier run probed this file (Roman Urdu) and saved pieces
                elif probe and job.samples > probe * 1.5 * A.SR:
                    choose = A.choose_split(int(probe * A.SR), job.samples, job.cut_points())
                    first = await self.whisper(job, 0, choose, "head")
                    label, share, hits = T.language_probe([s[2] for s in first])
                    job.info["probe"] = {"label": label, "urdu_share": round(share, 3), "hits": hits,
                                         "seconds": round(choose / A.SR, 1)}
                    if label == "english":
                        reason = f"English in first {choose / A.SR:.0f}s (roman-urdu share {share:.2f}, {hits} hits)"
                        self.defer(src, Resume(fingerprint(c, src), job.to_original(choose / A.SR), job.use_vad,
                                               job.note, reason, first))
                        raise Deferred(reason, final=c.only_urdu)
                    part.info["probe"] = job.info["probe"]
                    part.done.append((0.0, round(job.to_original(choose / A.SR, True), 3), first))
                    job.done_samples = choose
                    if target > 0 and job.samples - choose > target:
                        self.save_partial(src, part)  # long enough to be worth resuming
                if resume is not None:  # pieces saved for this file's tail only
                    part.done = [d for d in part.done if d[0] >= resume.split_at - 0.5]
                pieces = self.plan_pieces(job, start, part)
                job.done_samples = job.samples - sum(b - a for a, b in pieces)
                save = target > 0 and (len(pieces) > 1 or resumed)
                if self.voices_wanted() and gate_vp is None:
                    vtask = asyncio.ensure_future(self.voiceprints(job))
                try:
                    if len(pieces) == 1 and not save and not part.done:
                        a, b = pieces[0]
                        whole = await self.whisper(job, a, b, "tail" if start else "all")
                        part.done.append((round(job.to_original(a / A.SR), 3),
                                          round(job.to_original(b / A.SR, True), 3), whole))
                    elif pieces:
                        await self.run_pieces(job, pieces, part, save)
                except BaseException:
                    if vtask:
                        vtask.cancel()
                    raise
                segs = head + [seg for _, _, ss in sorted(part.done, key=lambda d: d[0]) for seg in ss]
                label, share, hits = T.language_probe([s[2] for s in segs])
                if c.only_urdu and label == "english" and resume is None:
                    # short files have no probe: the whole transcript was the probe
                    self.defer(src, Resume(fingerprint(c, src), job.audio_s + 1.0, job.use_vad, job.note,
                                           f"English ({hits} hits)", segs))
                    unlink(out.partial)  # all of it is in the marker now
                    if vtask:
                        vtask.cancel()
                    raise Deferred(f"English (roman-urdu share {share:.2f}, {hits} hits)", final=True)
                vp = gate_vp
                if vtask:
                    self.stage(job, "voiceprints")
                    try:
                        vp = await vtask
                    except (Exception, BrokenProcessPool) as e:
                        self.say(f"{src.name}: voiceprints failed ({type(e).__name__}: {e}); transcript kept")
                audio_s, note = job.audio_s, job.note
            finally:
                self.tmpdirs.discard(t)
        job_info["language"] = {"label": label, "urdu_share": round(share, 3), "hits": hits}
        segs = T.clean_segments(segs, label) if c.cleanup else [(a, b, s.strip()) for a, b, s in segs if s.strip()]
        if not segs:
            raise Skip("no speech after VAD/cleanup")
        from .voice import assign_speakers
        speakers = assign_speakers(segs, vp["turns_s"]) if vp else [None] * len(segs)
        if vp and (keep is not None or drop):  # any line still from someone left out goes too
            kept = [(sg, sp) for sg, sp in zip(segs, speakers) if (keep is None or sp in keep) and sp not in drop]
            job_info.setdefault("voice_rules", {})["lines_left_out"] = len(segs) - len(kept)
            if not kept:
                raise VoicesOnly("only voices the voice rules leave out speak in it", vp, audio_s)
            segs, speakers = [k[0] for k in kept], [k[1] for k in kept]
        self.write_outputs(src, out, segs, speakers, job_info)
        return (f"{label}; {note}" if note else label), audio_s, segs, speakers, vp

    def write_outputs(self, src: Path, out: Outputs, segs: List[T.Seg], speakers: List[Optional[str]],
                      info: Dict[str, Any], translations: Optional[List[str]] = None) -> None:
        c = self.cfg
        written = []
        srt = T.to_srt(segs) if "srt" in c.outputs else ""
        if srt:
            write_atomic(out.srt, srt)
            written.append(out.srt)
        elif translations is None:
            unlink(out.srt)  # an older .srt would no longer match the new transcript
        if "dialog" in c.outputs and any(speakers):
            write_atomic(out.dialog, T.to_dialog(segs, speakers))
            written.append(out.dialog)
        if "json" in c.outputs:
            extra = {"language": info.get("language"), "media": (info.get("meta") or {}).get("info"),
                     "quality": info.get("quality"), "restore": info.get("restore"), "speech": info.get("speech")}
            write_atomic(out.json, T.transcript_doc(src, segs, speakers, translations, extra))
            written.append(out.json)
        if translations is None:
            write_atomic(out.transcript, "\n".join(s[2] for s in segs) + "\n")  # the commit point
            written.append(out.transcript)
        info.setdefault("outputs", []).extend(str(p) for p in written)

    # -- existing outputs ------------------------------------------------------ #
    async def decide(self, src: Path, out: Outputs) -> Tuple[str, str]:
        """work | done | no speech | in db | reuse (and why) for a file under the current `existing` policy.
        reuse: the same file was done before under another path (same_recording: reuse), see self.same."""
        c = self.cfg
        if c.existing in ("overwrite", "backup"):
            return "work", ""
        tsize = size(out.transcript)
        if tsize >= max(2, c.skip_min_bytes):
            return "done", f"transcript {tsize} B"
        if not tsize and out.skipped.is_file():
            return "no speech", "no speech earlier"
        if self.store is not None:
            st = src.stat()
            path = str(src.resolve())
            row = await self.store.done(path, st.st_size, st.st_mtime_ns)
            if row:
                return "in db", f"in db ({row['kind']}{', ' + row['language'] if row.get('language') else ''})"
            if self.gating():
                waiting = await self.store.voices_only(path, st.st_size, st.st_mtime_ns)
                if waiting:
                    from . import voicerules as VR
                    why = await VR.waiting(self.store, waiting["id"], self.voice_rules,
                                           bool(self.cfg.only_known_voices), self.named_count())
                    if why:
                        return "in db", why
            key = await asyncio.to_thread(A.content_key, src, st.st_size)
            self.keys[src] = key
            dup = await self.store.same_audio(key, path)
            if dup and c.same_recording == "skip":
                return "in db", f"same audio as {dup['path']}"
            if dup and c.same_recording == "reuse":
                self.same[src] = dup
                return "reuse", f"same recording as {dup['path']}"
        return "work", ""

    # -- the same recording twice ------------------------------------------------ #
    def dedup(self) -> bool:
        return self.store is not None and self.cfg.same_recording == "reuse" and self.cfg.existing == "skip"

    def hold(self, src: Path, key: str) -> None:
        """This file is being transcribed with this key (its bytes', or its sound's): another copy waits for it
        (Park) instead of transcribing the same thing at the same time."""
        other = self.holding.get(key)
        if other is not None and other != src:
            raise Park(key)
        self.holding[key] = src
        self.held.setdefault(src, set()).add(key)

    def let_go(self, src: Path) -> None:
        """Done with this file (whatever came of it): the copies waiting for it go back in line - first, they'll
        find its transcript."""
        for key in self.held.pop(src, set()):
            if self.holding.get(key) == src:
                del self.holding[key]
            for item in self.parked.pop(key, []):
                if self.work is not None:
                    self.work.bring_back(item)

    def backup(self, out: Outputs) -> List[str]:
        """Rename existing outputs to <name>.bak-<time> before they're replaced."""
        stamp = time.strftime("%Y%m%d-%H%M%S")
        moved = []
        for p in out:
            if p.is_file() and p.suffix not in MARKERS:
                dest = p.with_name(f"{p.name}.bak-{stamp}")
                try:
                    os.replace(p, dest)
                    moved.append(dest.name)
                except OSError as e:
                    self.say(f"can't back up {p.name}: {e}")
        return moved

    # -- catalogue -------------------------------------------------------------- #
    async def record_db(self, src: Path, o: Outcome, info: Dict[str, Any], segs: Optional[List[T.Seg]] = None,
                        speakers: Optional[List[Optional[str]]] = None, vp: Optional[Dict[str, Any]] = None,
                        source: str = "run") -> Optional[int]:
        if self.store is None or o.kind == "not run":
            return None
        try:
            meta = info.get("meta") or await self.metadata(src)
            path = src.resolve()
            mid = await self.store.upsert_media(path, meta["fs"], meta.get("info") or {}, meta.get("content_key"),
                                                meta.get("probe"), meta.get("archive"), info.get("audio_key"))
            lang = info.get("language") or {}
            probe = info.get("probe") or {}
            await self.store.save_result(
                mid, self.run_id, kind=o.kind, status=o.status, language=lang.get("label") or probe.get("label"),
                urdu_share=lang.get("urdu_share", probe.get("urdu_share")), probe_hits=lang.get("hits", probe.get("hits")),
                model=Path(self.cfg.model).name, quality=info.get("quality"), speech=info.get("speech"),
                restore=info.get("restore"), timings=info.get("timings"), outputs=info.get("outputs"),
                settings={**{k: v for k, v in as_dict(self.cfg).items() if k not in ("inputs",)},
                          # what the voice rules did (the transcript's lines are only some voices': say so)
                          **{k: info[k] for k in ("voice_rules", "known_voices") if info.get(k)}},
                transcript="\n".join(s[2] for s in segs) if segs else None, source=source,
                voice_model=info.get("voice_model"), error=(o.trace or o.status) if o.kind == "failed" else None,
                reused_parts=info.get("reused_parts") if o.kind == "ok" else None)
            if segs is not None:
                await self.store.save_segments(mid, segs, speakers or [None] * len(segs),
                                               [T.segment_language(s[2]) for s in segs])
            if vp:
                await self.save_voice(mid, vp, segs or [], speakers or [])
                self.voices_indexed += 1
            if o.kind in ("ok", "no speech"):
                await self.listening_copy(src, mid, meta)
            return mid
        except Exception as e:  # the catalogue must never cost a transcript
            self.say(f"db: couldn't record {src.name}: {type(e).__name__}: {e}")
            return None

    async def listening_copy(self, src: Path, mid: int, meta: Dict[str, Any]) -> None:
        """A light copy to play (listening.py), made while the file is at hand (a remote one is in the mirror):
        a video's sound, heavy audio made light, a format the browser can't play. Never costs the transcript."""
        from . import listening as LC
        info, fs = meta.get("info") or {}, meta.get("fs") or {}
        row = {"path": str(src), "ext": src.suffix.lower().lstrip("."), "has_video": info.get("has_video"),
               "bit_rate": info.get("bit_rate"), "size": fs.get("size"), "duration": info.get("duration")}
        if info.get("has_audio") is False or not LC.wanted(row) or LC.ready(mid, fs.get("mtime_ns")):
            return
        try:
            await LC.make(src, LC.path_for(mid, fs.get("mtime_ns")))
        except Exception as e:
            self.say(f"{src.name}: no listening copy ({e})")

    async def save_voice(self, mid: int, vp: Dict[str, Any], segs, speakers) -> None:
        from .voice import STORE_EVERY, centroids
        labels = vp["labels"]
        cents = centroids(vp["embs"], labels)
        per: Dict[str, Dict[str, Any]] = {}
        for a, b, lab in vp["turns_s"]:
            p = per.setdefault(lab, {"seconds": 0.0, "turns": 0})
            p["seconds"] += max(0.0, b - a)
            p["turns"] += 1
        speakers_rows = {lab: {"seconds": round(per.get(lab, {}).get("seconds", 0.0), 1),
                               "turns": per.get(lab, {}).get("turns", 0), "centroid": vec}
                         for lab, vec in cents.items()}
        windows, count = [], {}
        for (a, b), lab, emb in zip(vp["windows_s"], labels, vp["embs"]):
            count[lab] = count.get(lab, 0) + 1
            if (count[lab] - 1) % STORE_EVERY == 0:
                windows.append((a, b, lab, emb))
        await self.store.save_voice(mid, vp["model"], speakers_rows, windows, vp["turns_s"])
        await self.group(mid)

    async def group(self, media_id: Optional[int] = None) -> None:
        """Same person across files -> one voice (an existing one, or a new "Unknown N")."""
        if self.store is None or not self.cfg.group_voices:
            return
        try:
            got = await self.store.group_speakers(media_id, sim=self.cfg.group_sim)
        except Exception as e:
            self.say(f"db: couldn't group voices: {type(e).__name__}: {e}")
            return
        for k in ("linked", "new"):
            self.grouping[k] = self.grouping.get(k, 0) + got.get(k, 0)

    # -- one file ------------------------------------------------------------------ #
    async def background_work(self, src: Path, out: Outputs) -> bool:
        """A file done before still has something to do: catalogue it, index its voices, translate it."""
        c = self.cfg
        if c.translate and not self.features.get("translate") and self.needs_translation(out):
            return True
        if self.store is None:
            return False
        row = await self.store.media(str(src.resolve()))
        return not (row and row.get("kind")) or self.backfill_wanted(row) or await self.print_wanted(row)

    async def process(self, src: Path, deferred: bool, lane: int, background: bool = False) -> Optional[Outcome]:
        c, t0, out = self.cfg, time.time(), outputs(src)
        info: Dict[str, Any] = {}
        done: List[str] = []
        audio_s = 0.0
        try:
            if self.stopping.is_set():
                return Outcome(src, "not run", "not run")
            verdict, why = await self.decide(src, out)
            key = self.keys.pop(src, None)
            if verdict == "no speech":
                return Outcome(src, "skipped", f"skipped: {why}")
            if verdict == "in db":
                return Outcome(src, "skipped", f"skipped: {why}")
            if verdict == "reuse":
                return await self.reuse(src, out, self.same.pop(src), t0, info, lane)
            if verdict == "done":
                if not background and await self.background_work(src, out):
                    return Outcome(src, "background", "")  # the background lane does it
                note, audio_s = await self.backfill(src, out, lane)
                if c.translate and not self.features.get("translate") and self.needs_translation(out):
                    self.spawn(self.finish(src, out, ["already transcribed"] + ([note] if note else []), t0,
                                           audio_s, None))
                    return None
                return Outcome(src, "skipped", f"skipped: {why}" + (f"; {note}" if note else ""),
                               time.time() - t0, audio_s)
            if not deferred and self.load_resume(src) is not None:
                raise Deferred(f"{self.resume[src].reason} (probed in an earlier run)", final=c.only_urdu)
            if key and self.dedup():
                self.hold(src, key)  # a copy of it being transcribed in another lane: this one waits (Park)
                dup = await self.store.same_audio(key, str(src.resolve()))  # done meanwhile, as another copy
                if dup:
                    return await self.reuse(src, out, dup, t0, info, lane)
            if c.existing != "overwrite" and any(p.is_file() for p in out if p.suffix not in MARKERS):
                moved = self.backup(out)
                if moved:
                    info["backup"] = moved
            label, audio_s, segs, speakers, vp = await self.transcribe(src, out, deferred, lane, info)
            unlink(out.skipped)
            self.forget(src)
            nspk = len(set(s for s in speakers if s))
            parts = info.get("reused_parts") or []
            done.append(f"transcribed ({label}) {_fmt(audio_s)}" + (f", {nspk} speaker{'s' * (nspk != 1)}" if nspk else "")
                        + (f", resumed after {_fmt(info['resumed_s'])}" if info.get("resumed_s") else "")
                        + (f", {_fmt(info.get('reused_s', 0.0))} of it heard before: "
                           f"{sum(u['lines'] for u in parts)} lines reused from "
                           + ", ".join(dict.fromkeys(u["name"] for u in parts)) if parts else ""))
            reused_s = info.get("reused_s", 0.0) if parts else 0.0
            audio_s = max(0.0, audio_s - info.get("resumed_s", 0.0) - reused_s)  # speed: this run's whisper only
            mid = await self.record_db(src, Outcome(src, "ok", ", ".join(done)), info, segs, speakers, vp)
            await self.keep_print(mid, info)
            if parts:
                self.reused_parts += 1
            if c.translate and not self.features.get("translate") and self.needs_translation(out):
                self.spawn(self.finish(src, out, done, t0, audio_s, mid, segs, speakers, info,
                                       extra={"media_s": reused_s} if reused_s else None))
                return None
            return Outcome(src, "ok", ", ".join(done), time.time() - t0, audio_s, media_s=reused_s)
        except Skip as e:
            try:
                write_atomic(out.skipped, f"{e}\n")
            except OSError as w:
                self.say(f"can't write {out.skipped.name}: {w}")
            self.forget(src)
            o = Outcome(src, "no speech", f"no speech: {e}", time.time() - t0)
            await self.record_db(src, o, info)
            return o
        except VoicesOnly as e:
            self.forget(src)
            o = Outcome(src, "voices", f"voices indexed, not transcribed: {e}", time.time() - t0, e.audio_s)
            await self.record_db(src, o, info, None, None, e.vp)
            return o
        except Deferred as e:
            o = Outcome(src, "english" if e.final else "deferred",
                        f"{'english, left for later' if e.final else 'deferred'}: {e}", time.time() - t0)
            await self.record_db(src, o, info)
            return o
        except Abandoned as e:
            return Outcome(src, "not run", f"not run: {e}" if str(e) else "not run")
        except Reuse as e:  # its sound, decoded, is a recording done before
            return await self.reuse(src, out, e.dup, t0, info, lane, e.audio_key)
        except Park as e:
            self.park_key[src] = e.key
            other = self.holding.get(e.key)
            return Outcome(src, "parked", f"waits for {other.name if other else 'its copy'} (the same recording)")
        except asyncio.CancelledError:
            if self.stopping.is_set():
                return Outcome(src, "not run", "not run")
            raise
        except BrokenProcessPool:
            import traceback
            logger.error("%s: a worker process died (out of memory?)", src, exc_info=True)
            o = Outcome(src, "failed", "FAILED: worker process died (out of memory?)", time.time() - t0,
                        trace=traceback.format_exc()[-8000:])
            await self.record_db(src, o, info)
            return o
        except Exception as e:  # report and keep going with the other files
            import traceback
            msg = str(e) if isinstance(e, RuntimeError) else f"{type(e).__name__}: {e}"
            detail = getattr(e, "stderr", None) or getattr(e, "details", None)  # a tool's own words (ffmpeg, whisper)
            trace = traceback.format_exc() + (f"\n{detail}" if isinstance(detail, str) and detail.strip() else "")
            logger.error("%s failed: %s", src, msg, exc_info=True)
            o = Outcome(src, "failed", f"FAILED: {msg}", time.time() - t0, trace=trace[-8000:])
            await self.record_db(src, o, info)
            return o
        finally:
            self.let_go(src)
            self.state.clear(lane)
            for stage, secs in (info.get("timings") or {}).items():
                if isinstance(secs, (int, float)) and not stage.endswith("_pieces"):
                    key = "whisper" if stage.startswith("whisper") else stage
                    self.stage_s[key] = self.stage_s.get(key, 0.0) + secs

    async def reuse(self, src: Path, out: Outputs, dup: Dict[str, Any], t0: float, info: Dict[str, Any], lane: int,
                    audio_key: Optional[str] = None) -> Optional[Outcome]:
        """The same recording was done before as another file: this one gets its own entry in the catalogue with
        that one's transcript, speakers, translation and AI notes as its own (store.reuse_transcription), and its
        files next to it. Nothing is transcribed. Changing one afterwards leaves the other as it is."""
        from . import catalog as C
        c = self.cfg
        how = "the same sound" if audio_key else "the same file"
        status = f"reused the transcript of {dup.get('name') or Path(dup['path']).name} ({how}), nothing transcribed"
        self.state.lane(lane, src.name, "reuse")
        try:
            if any(p.is_file() for p in out if p.suffix not in MARKERS):  # an earlier go at it, too small to count
                moved = self.backup(out)
                if moved:
                    info["backup"] = moved
            meta = info.get("meta") or await self.metadata(src)
            info["meta"] = meta
            mid = await self.store.upsert_media(src.resolve(), meta["fs"], meta.get("info") or {},
                                                meta.get("content_key"), meta.get("probe"), meta.get("archive"),
                                                audio_key)
            await self.store.save_result(mid, self.run_id, kind=dup["kind"], status=status, source="reused",
                                         settings={k: v for k, v in as_dict(c).items() if k not in ("inputs",)},
                                         timings=None, outputs=None, error=None)
            n = await self.store.reuse_transcription(dup["id"], mid, audio_key)
            await self.listening_copy(src, mid, meta)
            self.forget(src)  # what an earlier go at it left for resuming
            unlink(out.partial)
            length = float((meta.get("info") or {}).get("duration") or 0.0)
            if dup["kind"] == "no speech":
                write_atomic(out.skipped, f"no speech in it (the same recording as {dup['path']})\n")
                return Outcome(src, "no speech", f"no speech: {status}", time.time() - t0, reused=True,
                               media_s=length)
            rows = [r for r in await self.store.segments(mid) if r["text"]]
            segs: List[T.Seg] = [(r["t0"], r["t1"], r["text"]) for r in rows]
            speakers = [r["speaker"] for r in rows]
            r = await self.store._one("SELECT language, urdu_share, probe_hits, quality, speech, restore FROM results "
                                      "WHERE media_id = ?", (mid,)) or {}
            info["language"] = {"label": r.get("language"), "urdu_share": r.get("urdu_share"), "hits": r.get("probe_hits")}
            for k in ("quality", "speech", "restore"):
                try:
                    info[k] = json.loads(r[k]) if r.get(k) else None
                except ValueError:
                    info[k] = None
            self.write_outputs(src, out, segs, speakers, info)
            lines = [r["translation"] for r in rows]
            if segs and all(lines):  # translated there: the same translation here
                write_atomic(out.translation, "\n".join(lines) + "\n")
                info["outputs"].append(str(out.translation))
                if "srt" in c.outputs and size(out.srt) > 1:
                    write_atomic(out.translation_srt, T.to_srt([(a, b, l) for (a, b, _), l in zip(segs, lines)]))
                    info["outputs"].append(str(out.translation_srt))
            unlink(out.skipped)
            await C.write_sidecars(self.store, mid)  # with the names its voices have
            await self.store.set_outputs(mid, info.get("outputs") or [])
            done = [f"{status}: {n} line{'s' * (n != 1)}"]
            if c.translate and not self.features.get("translate") and self.needs_translation(out):
                self.spawn(self.finish(src, out, done, t0, 0.0, mid, segs, speakers, info,
                                       extra={"reused": True, "media_s": length}))
                return None
            return Outcome(src, "ok", done[0], time.time() - t0, reused=True, media_s=length)
        except Exception as e:  # report it; the file stays as it was
            import traceback
            msg = f"{type(e).__name__}: {e}"
            logger.error("%s: reusing the transcript of %s failed: %s", src, dup.get("path"), msg, exc_info=True)
            o = Outcome(src, "failed", f"FAILED: reusing the transcript of {dup.get('path')}: {msg}",
                        time.time() - t0, trace=traceback.format_exc()[-8000:])
            await self.record_db(src, o, info)
            return o

    def needs_translation(self, out: Outputs) -> bool:
        if self.cfg.existing == "overwrite" or size(out.translation) < 2:
            return True
        return "srt" in self.cfg.outputs and size(out.srt) > 1 and size(out.translation_srt) < 2

    def backfill_wanted(self, row: Optional[Dict[str, Any]]) -> bool:
        """A transcribed file's voices still need indexing (never indexed, or by another voice model)."""
        from .voice import MODEL_ID
        return (self.store is not None and self.cfg.backfill_voices and self.voices_wanted()
                and not (row and row.get("voice_model") == MODEL_ID))

    async def backfill(self, src: Path, out: Outputs, lane: int) -> Tuple[str, float]:
        """A file transcribed before (by pytts, or by anything that left our outputs): put it in the
        catalogue if it isn't, and index its voices if they aren't (nothing is re-transcribed).
        Returns (note for the status line, media seconds processed)."""
        if self.store is None:
            return "", 0.0
        path = str(src.resolve())
        row = await self.store.media(path)
        known = bool(row and row.get("kind"))
        want_voices = self.backfill_wanted(row)
        want_print = known and await self.print_wanted(row)
        if known and not want_voices:
            if want_print:
                made = await self.print_only(src, lane)
                if made:
                    await self.keep_print(row["id"], {"_print": made, "meta": {"content_key": row.get("content_key")}})
            return "", 0.0
        if known:
            segs: List[T.Seg] = [(r["t0"], r["t1"], r["text"]) for r in await self.store.segments(row["id"])]
        else:
            segs = []
            if size(out.srt) > 1:
                for timing, text in T.parse_srt(out.srt.read_text(encoding="utf-8", errors="replace")):
                    a, b = T.srt_seconds(timing)
                    segs.append((a, b, text))
            elif size(out.transcript) > 1:
                segs = [(None, None, l) for l in out.transcript.read_text(encoding="utf-8", errors="replace").splitlines()
                        if l.strip()]
        info: Dict[str, Any] = {}
        speakers: List[Optional[str]] = [None] * len(segs)
        vp, audio_s, note = None, 0.0, ""
        if want_voices:
            with tempfile.TemporaryDirectory(prefix="pytts_") as t:
                self.tmpdirs.add(t)
                try:
                    job = Job(src, Path(t), lane=lane, info=info, prio=2, prints=want_print)
                    await self.prepare(job, restore=False)
                    audio_s = job.audio_s
                    job.use_vad = self.cfg.vad and not self.features.get("vad")
                    if job.use_vad:  # Silero only: voices don't need the music check
                        self.stage(job, "speech check")
                        _, _, job.spans, _ = await self.cpu_pool(analyse, str(job.prepared), False, True,
                                                                 prio=job.prio)
                    self.stage(job, "voiceprints")
                    vp = await self.voiceprints(job)
                except Skip as e:
                    info["voice_model"] = None
                    note = f"no voices ({e})"
                except Exception as e:
                    self.say(f"{src.name}: voices not indexed ({type(e).__name__}: {e})")
                finally:
                    self.tmpdirs.discard(t)
            if vp:
                from .voice import assign_speakers
                speakers = assign_speakers(segs, vp["turns_s"])
                if "dialog" in self.cfg.outputs and any(speakers):
                    write_atomic(out.dialog, T.to_dialog(segs, speakers))
                n = len(set(vp["labels"]))
                note = f"voices indexed ({n} speaker{'s' * (n != 1)})"
            elif "voice_model" in info and not note:
                note = "no voices found"
        if not known:
            lang = T.language_probe([s[2] for s in segs])
            info["language"] = {"label": lang[0], "urdu_share": round(lang[1], 3), "hits": lang[2]}
            info["outputs"] = [str(p) for p in out if p.is_file() and p.suffix not in MARKERS]
            await self.record_db(src, Outcome(src, "ok", "from existing outputs"), info, segs, speakers, vp,
                                 source="sidecar")
            mid = await self.store.media_id(path)
            if size(out.translation) > 1 and segs and mid is not None:
                lines = out.translation.read_text(encoding="utf-8", errors="replace").splitlines()
                if len(lines) == len(segs):
                    await self.store.save_translation(mid, lines)
            note = note or "catalogued"
        elif "voice_model" in info:
            try:
                if vp:
                    await self.save_voice(row["id"], vp, segs, speakers)
                    await self.store.set_speakers(row["id"], speakers)
                    self.voices_indexed += 1
                await self.store.set_voice_model(row["id"], info.get("voice_model"))
            except Exception as e:
                self.say(f"db: couldn't record the voices of {src.name}: {type(e).__name__}: {e}")
        if want_print and info.get("_print"):
            await self.keep_print(row["id"], {"_print": info.pop("_print"), "meta": {"content_key": row.get("content_key")}})
        return note, audio_s

    async def finish(self, src: Path, out: Outputs, done: List[str], t0: float, audio_s: float, mid: Optional[int],
                     segs=None, speakers=None, info=None, extra: Optional[Dict[str, Any]] = None) -> None:
        """Translate outside the lanes, so a long translation never holds up the GPU feed."""
        c = self.cfg
        self.state.translate_waiting += 1
        try:
            async with self.tsem:
                self.state.translate_waiting -= 1
                self.state.translate_running += 1
                try:
                    timed = "srt" in c.outputs and size(out.srt) > 1
                    lines = await self.tr_pool(translate_file, str(out.transcript), str(out.translation),
                                               str(out.srt) if timed else None,
                                               str(out.translation_srt) if "srt" in c.outputs else None)
                finally:
                    self.state.translate_running -= 1
            if self.store is not None:
                if mid is None:
                    mid = await self.store.media_id(str(src.resolve()))
                if mid is not None:
                    await self.store.save_translation(mid, lines)
            if segs is not None and "json" in c.outputs and len(lines) == len(segs):
                self.write_outputs(src, out, segs, speakers or [None] * len(segs), info or {}, translations=lines)
            done.append("translated")
            outcome = Outcome(src, "ok", ", ".join(done), time.time() - t0, audio_s, **(extra or {}))
        except BrokenProcessPool:
            outcome = Outcome(src, "failed", "FAILED: translation worker died (out of memory?)", time.time() - t0, audio_s)
        except Exception as e:
            msg = str(e) if isinstance(e, RuntimeError) else f"{type(e).__name__}: {e}"
            outcome = Outcome(src, "failed", f"FAILED: translate: {msg}", time.time() - t0, audio_s)
        self.record(outcome)

    def spawn(self, coro) -> None:
        task = asyncio.ensure_future(coro)
        self.finishers.add(task)
        task.add_done_callback(self.finishers.discard)

    def record(self, o: Outcome) -> None:
        st = self.state
        if o.kind == "not run":
            return
        if o.kind in ("deferred",):
            self.waiting.add(o.src)
        elif o.src in self.waiting:
            self.waiting.discard(o.src)
            st.counts["deferred"] -= 1
        st.counts[o.kind] += 1
        if o.reused:
            st.reused += 1
        if o.media_s:  # heard before: not work any more
            st.audio_total = max(0.0, st.audio_total - o.media_s)
        self.audio_s += o.audio_s
        st.audio_done += o.audio_s
        if o.kind == "failed":
            self.failures.append((o.src, o.status))
        if o.kind != "deferred":
            st.finished += 1
        rec = {"file": str(o.src), "kind": o.kind, "status": o.status, "seconds": round(o.secs, 2),
               "audio_seconds": round(o.audio_s, 2), "at": time.strftime("%Y-%m-%dT%H:%M:%S%z")}
        if o.reused:
            rec["reused"] = True
        self.ui.file(rec)
        if self.report is not None:
            try:
                self.report.write(json.dumps(rec) + "\n")
                self.report.flush()
            except (OSError, ValueError) as e:
                self.say(f"report write failed: {e}")

    async def lane(self, work: WorkQueue, lane: int, background: bool = False) -> None:
        """One in-flight slot: takes the next file (first-pass items before deferred ones, then
        background work); the background lane only takes background work."""
        while True:
            prio, seq, src = await work.get(background_only=background)
            try:
                if self.stopping.is_set():
                    continue
                if background:
                    outcome = await self.process(src, prio == 1, lane, background=prio == 2)
                else:
                    async with self.lanes_sem:  # (one at a time when the workers are limited to one)
                        outcome = await self.process(src, prio == 1, lane, background=prio == 2)
                if outcome is not None:
                    if outcome.kind == "background":
                        work.put((2, seq, src), background=True)
                        continue
                    if outcome.kind == "parked":  # back in line once the copy it waits for is done (let_go)
                        key = self.park_key.pop(src, None)
                        if key is not None and key in self.holding:
                            work.keep()
                            self.parked.setdefault(key, []).append((prio, seq, src))
                        else:
                            work.put((prio, seq, src))
                        continue
                    self.record(outcome)
                    if outcome.kind == "deferred" and not self.stopping.is_set():
                        work.put((1, seq, src))
            except asyncio.CancelledError:
                raise
            except Exception as e:  # a bug here must not take the lane (and the run) down
                self.say(f"internal error on {src}: {type(e).__name__}: {e}")
            finally:
                work.done()

    async def scan(self) -> None:
        """Durations of the files that need work, so progress and ETA are in hours of audio. Built for huge lists:
        the catalogue is asked about SCAN_BATCH files at a time (one query, not one a file), and only a sample of
        the files it doesn't know (PROBE_MAX, spread through the list) is probed with ffprobe - the others are
        estimated from their size, at the seconds a byte the probed ones of their kind came to."""
        st = self.state
        sem = asyncio.Semaphore(6)
        rate: Dict[str, List[float]] = {}  # suffix -> [seconds, bytes] of the files probed
        guess: List[Tuple[str, int]] = []  # (suffix, bytes) of the files left to estimate
        probed = 0
        every = max(1, len(self.files) // PROBE_MAX)

        async def one(i: int, src: Path, row: Optional[Dict[str, Any]]) -> None:
            nonlocal probed
            out = outputs(src)
            if self.cfg.existing == "skip" and (out.skipped.is_file() or (
                    size(out.transcript) >= max(2, self.cfg.skip_min_bytes) and not self.backfill_wanted(row))):
                st.audio_known += 1
                return
            n = size(src)
            secs = self.known_durations.get(src)
            if secs is None and row and row.get("duration") and row.get("size") == n:
                secs = row["duration"]
            suffix = src.suffix.lower()
            if secs is None:
                cmd = A.probe_cmd(str(src))
                if not cmd or suffix == ".whisper":
                    secs = 0.0
                elif probed >= PROBE_MAX or (i % every and probed >= PROBE_FIRST):
                    guess.append((suffix, n))  # estimated below
                    return
                else:
                    probed += 1
                    async with sem:
                        try:
                            out_, _ = await self.run_tool(cmd)
                            secs = A.media_info(json.loads(out_ or "{}")).get("duration")
                        except (ToolError, ValueError):
                            secs = None
                    if secs and n:
                        r = rate.setdefault(suffix, [0.0, 0])
                        r[0] += secs
                        r[1] += n
            st.audio_total += secs or 0.0
            st.audio_known += 1

        try:
            for i in range(0, len(self.files), SCAN_BATCH):
                batch = self.files[i:i + SCAN_BATCH]
                paths = [str(f.resolve()) for f in batch]
                rows = await self.store.media_many(paths) if self.store is not None else {}
                await asyncio.gather(*(one(i + k, f, rows.get(p)) for k, (f, p) in enumerate(zip(batch, paths))))
            every_s = sum(r[0] for r in rate.values()) / max(1, sum(r[1] for r in rate.values()))
            for suffix, n in guess:
                r = rate.get(suffix)
                st.audio_total += n * (r[0] / r[1] if r and r[1] else every_s)
                st.audio_known += 1
        except asyncio.CancelledError:
            pass

    def memory_limit(self) -> float:
        if self.cfg.worker_memory_gb > 0:
            return self.cfg.worker_memory_gb * 1e9
        try:
            import psutil
            total = psutil.virtual_memory().total
        except Exception:
            total = 16e9
        return max(8e9, 0.15 * total)

    def guard_memory(self) -> None:
        """Restart a pool whose worker has grown past the limit (it finishes its current call first)."""
        from .vitals import footprint
        limit = self.memory_limit()
        for pool in (self.cpu_pool, self.tr_pool):
            sizes = [footprint(p.pid, exact=True) or 0 for p in pool.processes(live_only=True) if p.is_alive()]
            if sizes and max(sizes) > limit:
                pool.rotate(f"a worker held {max(sizes) / 1e9:.1f} GB (limit {limit / 1e9:.0f} GB)")

    def _narrow_pools(self, eff: Dict[str, int]) -> None:
        for pool, key in ((self.cpu_pool, "cpu_workers"), (self.tr_pool, "translate_workers")):
            want = max(1, eff[key]) if pool.size else 0
            have = getattr(pool, "allowed", pool.size)
            if not pool.size or want == have:
                continue
            if pool.gate is None:
                pool.gate = Gate(pool.size)
                pool.gate.free = want
            else:
                pool.gate.resize(have, want)
            pool.allowed = want

    async def apply_limit(self) -> None:
        """The schedule and the limit set from the app (workers.json): narrow or widen what runs at once - up to
        what the run was sized for at its start (the most any schedule row allows, capped at the CPU count)."""
        from . import limit as LM
        lim = LM.limit(self.cfg)
        eff = LM.effective(self.cfg, lim)
        for k in ("workers", "cpu_workers", "translate_workers", "lanes"):
            eff[k] = min(eff[k], self.capacity[k]) if k != "translate_workers" or self.capacity[k] else 0
        keys = ("workers", "cpu_workers", "translate_workers", "lanes")
        if self.eff_now and all(eff[k] == self.eff_now.get(k) for k in keys):
            return
        first = not self.eff_now
        self.limit_now, self.eff_now = lim, eff
        await self.gpu.resize(eff["workers"])
        if isinstance(self.tsem, LM.Resizable):
            await self.tsem.resize(eff["translate_workers"])
        await self.lanes_sem.resize(eff["lanes"])
        self._narrow_pools(eff)
        if first and eff["why"] == "settings" and not eff.get("capped"):
            return
        self.say(f"workers: {eff['workers']} on the GPU, {eff['cpu_workers']} on the CPU ({eff['why']}"
                 + (f"; at most {eff['cpus']} here, one a CPU" if eff.get("capped") else "") + ")")

    async def ticker(self, vitals) -> None:
        last_db = last_guard = 0.0
        while True:
            try:
                await self.apply_limit()
            except Exception:
                pass
            try:
                sample = await vitals.sample()
                self.ui.vitals(sample)
                if self.store is not None and time.time() - last_db >= 30:
                    last_db = time.time()
                    await self.store.add_vitals(self.run_id, sample)
                if time.time() - last_guard >= 10:
                    last_guard = time.time()
                    self.guard_memory()
            except Exception:
                pass
            self.ui.tick()
            await asyncio.sleep(2)

    async def run(self) -> int:
        from .vitals import Vitals
        loop = asyncio.get_running_loop()
        c = self.cfg
        self.ffmpeg_bin = A.ffmpeg_exe() or "ffmpeg"
        from . import limit as LM
        self.gpu = LM.Resizable(1)
        self.tsem = LM.Resizable(1) if self.capacity["translate_workers"] else asyncio.Semaphore(0)
        self.lanes_sem = LM.Resizable(1)
        await self.apply_limit()  # sized as the settings, the schedule and the app's limit say now
        self.stopping = asyncio.Event()
        for sig in (signal.SIGINT, signal.SIGTERM, getattr(signal, "SIGHUP", None), getattr(signal, "SIGBREAK", None)):
            if sig is None or (sig != signal.SIGINT and signal.getsignal(sig) == signal.SIG_IGN):
                continue  # under nohup SIGHUP is ignored on purpose: keep it that way
            try:
                loop.add_signal_handler(sig, self.on_signal, sig.name)
            except NotImplementedError:  # Windows: no loop signal handlers; hop onto the loop from the handler
                signal.signal(sig, lambda s, f, name=sig.name: loop.call_soon_threadsafe(self.on_signal, name))
        if c.db:
            from .store import Store
            self.store = await Store(c.db).open()
            self.run_id = await self.store.begin_run(as_dict(c))
            await self.group()  # speakers indexed before grouping existed (or by older versions)
            if self.voices_wanted():
                from . import voicerules as VR
                try:
                    self.voice_rules = await VR.active(self.store)
                except Exception as e:  # rules that can't be read don't stop a run (said, though)
                    self.say(f"voice rules: couldn't read them ({type(e).__name__}: {e})")
                if self.voice_rules:
                    self.say("voice rules: " + "; ".join(f"{VR.describe(r)} ({len(r['voices'])} voice"
                                                         f"{'s' if len(r['voices']) != 1 else ''})"
                                                         for r in self.voice_rules))
            elif c.db:
                from . import voicerules as VR
                if await VR.active(self.store, refresh=False):
                    self.say("voice rules: can't tell who speaks (voices are off), so they don't apply in this run")
        if c.only_known_voices:
            if not self.gating():
                why = "no catalogue (db is off)" if self.store is None else (
                    "voices are off (diarize: off)" if c.diarize == "off" else f"voices are off ({self.features.get('voice')})")
                self.say(f"only_known_voices: can't tell who speaks ({why}), so every file is transcribed")
            elif not await self.store.named_voice_vectors():
                self.say("only_known_voices: no voice has a name yet, so files are only catalogued with their voices "
                         "indexed. Name voices (pytts voices, or People in the web app); their recordings get "
                         "transcribed by the next run")
        if self.dedup() and c.reuse_parts:
            self.prints = P.Prints(P.path_for(c.db))
            await self.tidy_prints()
        work = self.work = WorkQueue()
        for i, f in enumerate(self.files):
            work.put((0, i, f))
        self.ui.start()
        aux = [asyncio.ensure_future(self.scan()),
               asyncio.ensure_future(self.ticker(Vitals(tempfile.gettempdir())))]
        n = self.capacity["lanes"]  # (the lanes a schedule row may open later; the semaphore holds the rest back)
        lanes = [asyncio.ensure_future(self.lane(work, i + 1)) for i in range(n)]
        lanes.append(asyncio.ensure_future(self.lane(work, n + 1, background=True)))
        self.started_at = time.time()
        try:
            await work.join()
            while self.finishers:
                await asyncio.wait(set(self.finishers))
        except asyncio.CancelledError:
            pass
        finally:
            for task in lanes + aux:
                task.cancel()
            try:
                await asyncio.gather(*lanes, *aux, return_exceptions=True)
            except asyncio.CancelledError:
                pass
            self.ui.stop()
            for pool in (self.cpu_pool, self.tr_pool):
                pool.shutdown(wait=not self.aborting)
            if self.report is not None:
                self.report.close()
            if self.prints is not None:
                self.prints.stopping.set()  # a merge under way stops at its next slice (dropped, nothing lost)
                if self.compacting is not None:
                    try:
                        await asyncio.wait_for(asyncio.shield(self.compacting), 60)
                    except (asyncio.TimeoutError, asyncio.CancelledError, Exception):
                        pass
                self.prints.close()
            if self.store is not None:
                try:
                    await self.store.end_run(self.run_id, self.summary())
                    await self.store.close()
                except Exception:
                    pass
        if self.halted:
            return 1
        return EXIT_INTERRUPTED if self.stopping.is_set() else 0

    def summary(self) -> Dict[str, Any]:
        st = self.state
        c = st.counts
        left = len(self.files) - c["ok"] - c["skipped"] - c["no speech"] - c["failed"] - c["english"] - c["voices"]
        elapsed = time.time() - st.started
        return {"files": len(self.files), **c, "reused": st.reused, "reused_parts": self.reused_parts,
                "not_run": left, "seconds": round(elapsed),
                "audio_hours": round(self.audio_s / 3600, 3),
                "x_realtime": round(self.audio_s / elapsed, 2) if elapsed > 0 and self.audio_s else None,
                "failures": [{"file": str(p), "status": s} for p, s in self.failures], "halted": self.halted or None,
                "db": self.cfg.db or None, "voices_indexed": self.voices_indexed, "grouping": dict(self.grouping),
                "voices_off": (self.features.get("voice") or None) if self.cfg.diarize != "off" else "off",
                "left_out": dict(self.filtered), "stopped_part_way": self.partial_saved,
                "gpu_busy_pct": self.gpu_busy_pct(), "stage_seconds": {k: round(v, 1) for k, v in self.stage_s.items()}}

    def gpu_busy_pct(self) -> Optional[float]:
        """Share of the GPU slots' time whisper.cpp was running (low = the GPU waited on the CPU side)."""
        if not self.gpu_busy_s or not self.started_at:
            return None
        wall = max(1e-6, time.time() - self.started_at)
        return round(min(100.0, 100 * self.gpu_busy_s / (wall * max(1, (self.eff_now or {}).get("workers") or self.cfg.workers))), 1)


def _restore_worker(*args):
    from .restore import run_steps
    return run_steps(*args)


def _fmt(seconds: float) -> str:
    m, s = divmod(int(round(seconds)), 60)
    h, m = divmod(m, 60)
    return f"{h}h{m:02d}m" if h else f"{m}m{s:02d}s"
