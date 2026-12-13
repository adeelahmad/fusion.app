"""Garbled lines: find them, and (once you say so) clean their audio and hear them again.

A line is garbled when most of its words are neither common Roman Urdu / English nor heard elsewhere in the
catalogue, its spelling is odd (consonant runs, stretched letters), it breaks into fragments, repeats itself,
or is a known hallucination. Repairing one cuts its clip (with a little either side), runs the steps you
chose - denoise, de-hum, de-clip, de-click, de-reverb, isolate the voice, restore, upscale, level, slow down -
each with the best tool here, transcribes the clip again with the same whisper model, and keeps the new
words only when they read clearly better. Every change is a History batch (undo, revert).

Tools, best first for each step: cathar (pure Rust; cargo install cathar-cli), AudiomAIster (a VoiceFixer
fork: pip install git+https://github.com/peterwilli/audio-maister.git), the restoration models pytts
already knows (LavaSR, voice isolation), ffmpeg's filters as the fallback that's always there; and any tool
you add as a command template (repair_tools), e.g. QuarkAudio's speech restoration (alibaba/unified-audio)
or upscalemp3_v2. CleanTake (pavangupta352/cleantake) repairs from another microphone that recorded the same
moment, when you pick one."""

import json
import math
import os
import re
import shlex
import shutil
import subprocess
import tempfile
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

from . import text as T

STEPS = ("denoise", "dehum", "declip", "declick", "dereverb", "isolate", "restore", "upscale", "level", "slow")
DEFAULT_STEPS = ("denoise", "dehum", "declip", "isolate", "level", "slow")
STEP_LABELS = {"denoise": "Reduce noise", "dehum": "Remove mains hum", "declip": "Rebuild clipped peaks",
               "declick": "Remove clicks", "dereverb": "Reduce room echo", "isolate": "Isolate the voice",
               "restore": "Restore the voice (model)", "upscale": "Upscale (restore the highs)",
               "level": "Level the loudness", "slow": "Slow down for listening"}
_VOWELS = set("aeiouy")
_CLUSTER = re.compile(r"[bcdfghjklmnpqrstvwxz]{4,}")
_STRETCH = re.compile(r"(.)\1{2,}")
_WORD = re.compile(r"[^\W\d_]+")


# --------------------------------------------------------------------------- #
# Finding garbled lines
# --------------------------------------------------------------------------- #
def score(text: str, vocab: Optional[Dict[str, int]] = None) -> Tuple[float, List[str]]:
    """0 (clear) .. 1 (garbled), with the reasons."""
    raw = (text or "").strip()
    if not raw:
        return 0.0, []
    if T.is_hallucination(raw):
        return 0.9, ["a phrase whisper makes up"]
    words = [w.lower() for w in _WORD.findall(raw)]
    if not words:
        return 0.3, ["no words"]
    known = T.ROMAN_URDU_WORDS | T.ENGLISH_WORDS
    vocab = vocab or {}
    unknown = [w for w in words if w not in known and vocab.get(w, 0) < 3 and not (len(w) <= 2 and w in vocab)]
    odd = [w for w in words if _CLUSTER.search(w) or _STRETCH.search(w) or (len(w) > 3 and not set(w) & _VOWELS)
           or len(w) > 18]
    tiny = [w for w in words if len(w) <= 2 and w not in known]
    repeats = max((sum(1 for _ in g) for _, g in __import__("itertools").groupby(words)), default=1)
    reasons = []
    s = 0.0
    share = len(unknown) / len(words)
    if len(words) >= 2 or share == 1.0:
        s += 0.6 * share
        if share >= 0.5:
            reasons.append(f"{len(unknown)} of {len(words)} words unknown")
    if odd:
        s += min(0.35, 0.15 * len(odd))
        reasons.append("odd spelling: " + ", ".join(sorted(set(odd))[:4]))
    if len(tiny) / len(words) > 0.4 and len(words) >= 3:
        s += 0.15
        reasons.append("broken into fragments")
    if repeats >= 4:
        s += 0.3
        reasons.append("repeats itself")
    return round(min(1.0, s), 3), reasons


async def vocabulary(store) -> Dict[str, int]:
    """How many lines in the catalogue use each word (the full-text index's own count)."""
    if not store.fts:
        return {}
    await store.db.execute("CREATE VIRTUAL TABLE IF NOT EXISTS temp.vocab_row USING fts5vocab(main, segments_fts, 'row')")
    rows = await store.db.execute_fetchall("SELECT term, doc FROM temp.vocab_row WHERE doc >= 2")
    return {r[0]: r[1] for r in rows}


async def garbled(store, media_id: int, threshold: float = 0.45) -> List[Dict[str, Any]]:
    vocab = await vocabulary(store)
    out = []
    for s in await store._all("SELECT idx, t0, t1, text FROM segments WHERE media_id = ? ORDER BY idx", (media_id,)):
        sc, why = score(s["text"], vocab)
        if sc >= threshold and s["t0"] is not None and s["t1"] is not None:
            out.append({"idx": s["idx"], "t0": s["t0"], "t1": s["t1"], "text": s["text"], "score": sc, "reasons": why})
    return out


# --------------------------------------------------------------------------- #
# Tools
# --------------------------------------------------------------------------- #
def which(cfg: Any, name: str) -> str:
    setting = {"cathar": "cathar_path", "audiomaister": "", "cleantake": ""}.get(name, "")
    cand = [getattr(cfg, setting, "") if setting else "", shutil.which(name) or ""]
    venv_bin = Path(os.sys.executable).parent / name  # installed into pytts' own environment
    cand.append(str(venv_bin))
    cand.append(str(Path.home() / ".cargo" / "bin" / name))
    for c in cand:
        if c and Path(c).is_file() and os.access(c, os.X_OK):
            return c
    return ""


def tools(cfg: Any) -> Dict[str, Any]:
    from . import audio as A
    try:
        from .restore import available
        models = available()
    except Exception:
        models = {}
    custom = custom_tools(cfg)
    return {
        "cathar": {"path": which(cfg, "cathar"), "install": "cargo install cathar-cli (Rust: https://rustup.rs)",
                   "about": "restore, enhance and level, in pure Rust (denoise, de-hum, de-clip, de-click, de-reverb, "
                            "voice isolation, bandwidth extension, loudness)"},
        "audiomaister": {"path": which(cfg, "audiomaister"),
                         "install": "pip install git+https://github.com/peterwilli/audio-maister.git (AGPL-3.0)",
                         "about": "VoiceFixer-based restoration of noisy, distorted, low-volume speech"},
        "cleantake": {"path": which(cfg, "cleantake"), "install": "the CleanTake app or CLI (github.com/pavangupta352/cleantake)",
                      "about": "repairs a bad interval from another microphone that recorded the same moment"},
        "lavasr": {"path": "" if models.get("lavasr") else "built in", "install": models.get("lavasr", ""),
                   "about": "restores speech bandwidth (pytts' restoration model)"},
        "isolate": {"path": "" if models.get("isolate") else "built in", "install": models.get("isolate", ""),
                    "about": "separates the voice from music and noise (pytts' isolation model)"},
        "ffmpeg": {"path": A.ffmpeg_exe() or "", "install": "ffmpeg", "about": "filters every step falls back to"},
        "custom": custom,
    }


def custom_tools(cfg: Any) -> List[Dict[str, str]]:
    """repair_tools: a list of {name, step, command} ({in}, {out}, {rate} in the command), e.g.
    {name: quark, step: restore, command: "python /opt/unified-audio/infer.py --task se --input {in} --output {out}"}"""
    raw = getattr(cfg, "repair_tools", None) or []
    if isinstance(raw, str):
        try:
            raw = json.loads(raw)
        except ValueError:
            raw = []
    out = []
    for t in raw if isinstance(raw, list) else []:
        if isinstance(t, dict) and t.get("name") and t.get("command") and "{in}" in t["command"] and "{out}" in t["command"]:
            out.append({"name": str(t["name"]), "step": str(t.get("step") or "restore"), "command": str(t["command"])})
    return out


def _run(cmd: List[str], timeout: float = 900) -> None:
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, stdin=subprocess.DEVNULL)
    if p.returncode != 0:
        err = (p.stderr or p.stdout or "").strip().splitlines()
        raise RuntimeError(f"{Path(cmd[0]).name}: {err[-1] if err else f'exit {p.returncode}'}")


def _ffmpeg(cfg: Any, src: Path, dst: Path, af: str, rate: Optional[int] = None) -> None:
    from . import audio as A
    ff = A.need_ffmpeg()
    _run([ff, "-nostdin", "-hide_banner", "-y", "-v", "error", "-i", str(src), "-af", af, "-ac", "1",
          *(["-ar", str(rate)] if rate else []), "-c:a", "pcm_s16le", str(dst)])


def apply_step(cfg: Any, step: str, src: Path, dst: Path, slow: float = 0.85) -> str:
    """One step with the best tool here; returns which tool did it ('' when skipped)."""
    cathar = which(cfg, "cathar")
    hz = int(getattr(cfg, "mains_hz", 50) or 50)
    for t in custom_tools(cfg):
        if t["step"] == step:
            cmd = [x.replace("{in}", str(src)).replace("{out}", str(dst)).replace("{rate}", "48000")
                   for x in shlex.split(t["command"])]
            _run(cmd, 3600)
            return t["name"]
    if cathar:
        args = {"denoise": ["denoise", "--wiener"], "dehum": ["dehum", "--freq", str(hz), "--adaptive"],
                "declip": ["declip"], "declick": ["declick"], "dereverb": ["dereverb", "--strength", "2"],
                "isolate": ["voiceisolate"], "upscale": ["enhance", "--rate", "48000"],
                "level": ["normalize", "--target", "-16"], "slow": ["tempo", "--factor", f"{slow:g}", "--mode", "wsola"]}
        if step in args:
            _run([cathar, args[step][0], str(src), *args[step][1:], "--out", str(dst)])
            return "cathar"
    if step == "restore":
        am = which(cfg, "audiomaister")
        if am:
            dev = getattr(cfg, "device", "auto")
            _run([am, "--input_file", str(src), "--output_file", str(dst)]
                 + (["--accelerator=cuda"] if str(dev).startswith("cuda") else []), 3600)
            return "audiomaister"
        try:
            from .restore import available, run_steps
            if not available().get("lavasr"):
                run_steps(str(src), str(dst), ["lavasr"], getattr(cfg, "device", "auto"), str(Path(cfg.db).parent / "cache"))
                return "lavasr"
        except Exception:
            pass
        return ""
    if step == "isolate":
        try:
            from .restore import available, run_steps
            if not available().get("isolate"):
                run_steps(str(src), str(dst), ["isolate"], getattr(cfg, "device", "auto"), str(Path(cfg.db).parent / "cache"))
                return "isolate"
        except Exception:
            pass
        _ffmpeg(cfg, src, dst, "highpass=f=100,lowpass=f=7000,agate=threshold=0.02:ratio=2")
        return "ffmpeg"
    filters = {"denoise": "afftdn=nr=18:nf=-40:tn=1", "dehum": ",".join(f"bandreject=f={hz * k}:width_type=h:w=4"
                                                                         for k in range(1, 5)),
               "declip": "adeclip", "declick": "adeclick", "upscale": "aresample=48000:resampler=soxr",
               "level": "loudnorm=I=-16:TP=-1.5:LRA=11", "slow": f"atempo={slow:g}"}
    if step in filters:
        _ffmpeg(cfg, src, dst, filters[step], 48000 if step == "upscale" else None)
        return "ffmpeg"
    return ""  # dereverb has no ffmpeg fallback


# --------------------------------------------------------------------------- #
# Hearing a clip again
# --------------------------------------------------------------------------- #
def transcribe_clip(cfg: Any, wav: Path, language: str) -> List[Tuple[Optional[float], Optional[float], str]]:
    """The same whisper.cpp model on one clip: [(t0, t1, text)] in the clip's time."""
    out = wav.with_suffix("")
    cmd = [cfg.whisper_bin, "-m", cfg.model, "-l", language or cfg.language, "-t", str(cfg.threads),
           "-bs", str(cfg.beam_size), "-np", "-otxt", "-oj", "-of", str(out), "-mc", "0",
           *shlex.split(cfg.whisper_args or ""), "-f", str(wav)]
    _run(cmd, 1800)
    return T.read_whisper_output(out)


def _cut(src: str, dst: Path, t0: float, t1: float) -> None:
    from . import audio as A
    ff = A.need_ffmpeg()
    _run([ff, "-nostdin", "-hide_banner", "-y", "-v", "error", "-ss", f"{max(0.0, t0):.3f}", "-to", f"{t1:.3f}",
          "-i", src, "-vn", "-ac", "1", "-ar", "48000", "-c:a", "pcm_s16le", str(dst)])


def repair_clip(cfg: Any, source: str, seg: Dict[str, Any], steps: Sequence[str], language: str, work: Path,
                pad: float = 0.4, slow: float = 0.85) -> Dict[str, Any]:
    t0, t1 = float(seg["t0"]), float(seg["t1"])
    start = max(0.0, t0 - pad)
    clip = work / f"l{seg['idx']}.wav"
    _cut(source, clip, start, t1 + pad)
    used, cur = [], clip
    for i, step in enumerate(steps):
        nxt = work / f"l{seg['idx']}.{i}.{step}.wav"
        tool = apply_step(cfg, step, cur, nxt, slow)
        if tool and nxt.is_file():
            used.append(f"{step}:{tool}")
            cur = nxt
    final = work / f"l{seg['idx']}.final.wav"
    _ffmpeg(cfg, cur, final, "anull", 16000)
    factor = slow if any(u.startswith("slow:") for u in used) else 1.0
    lo, hi = (t0 - start) * (1 / factor if factor != 1.0 else 1.0), (t1 - start) * (1 / factor if factor != 1.0 else 1.0)
    pieces = transcribe_clip(cfg, final, language)
    keep = [txt for a, b, txt in pieces
            if a is None or b is None or (min(b, hi) - max(a, lo)) > 0.25 * max(0.01, min(b - a, hi - lo))]
    return {"text": " ".join(" ".join(keep).split()), "steps": used, "clip": str(cur)}


async def repair(store, cfg: Any, media_id: int, idxs: Optional[Sequence[int]] = None, steps: Sequence[str] = (),
                 progress: Optional[Callable[[Dict[str, Any]], None]] = None, apply: bool = True,
                 transcribe: Optional[Callable] = None, backups: Sequence[str] = ()) -> Dict[str, Any]:
    """Repair garbled lines (all found, or idxs): a line changes only when its new words read clearly better.
    backups: other recordings of the same moment (other microphones): CleanTake mends the main one from them
    first, and the lines are heard again from its mix."""
    import asyncio
    from . import versions as V
    m = await store._one("SELECT m.path, m.remote, r.language FROM media m LEFT JOIN results r ON r.media_id = m.id "
                         "WHERE m.id = ?", (media_id,))
    if not m:
        raise LookupError("no such recording")
    src = m["path"]
    if not Path(src).is_file():
        if m.get("remote"):
            from . import storage as ST
            src = str(await asyncio.to_thread(ST.fetch, cfg, m["remote"]))
        else:
            raise ValueError("the recording's file isn't here, so its audio can't be repaired")
    steps = [s for s in (steps or DEFAULT_STEPS) if s in STEPS]
    mended_dir = None
    if backups:
        ct = which(cfg, "cleantake")
        if not ct:
            raise ValueError("repairing from other microphones needs CleanTake (github.com/pavangupta352/cleantake)")
        mended_dir = tempfile.mkdtemp(prefix="pytts_cleantake_")
        out_dir = Path(mended_dir) / "export"
        await asyncio.to_thread(_run, [ct, "repair", src, *[str(b) for b in backups], "--output", str(out_dir),
                                       "--accept-confident", "--min-confidence", "0.9"], 7200)
        wavs = sorted(out_dir.rglob("*.wav"), key=lambda p: (("mix" not in p.name and "repair" not in p.name), -p.stat().st_size))
        if wavs:
            src = str(wavs[0])
    vocab = await vocabulary(store)
    found = await garbled(store, media_id) if not idxs else [
        {**s, "score": score(s["text"], vocab)[0]} for s in await store._all(
            f"SELECT idx, t0, t1, text FROM segments WHERE media_id = ? AND idx IN ({', '.join('?' * len(idxs))})",
            [media_id, *idxs]) if s["t0"] is not None]
    lang = {"roman-urdu": "ur", "urdu": "ur", "english": "en", "mixed": "auto"}.get((m.get("language") or "").lower(),
                                                                                  cfg.language)
    results, changes = [], []
    with tempfile.TemporaryDirectory(prefix="pytts_repair_") as tmp:
        for n, seg in enumerate(found, 1):
            if progress:
                progress({"type": "progress", "step": "repairing", "done": n - 1, "total": len(found)})
            try:
                if transcribe:
                    got = await asyncio.to_thread(transcribe, cfg, src, seg, steps, lang, Path(tmp))
                else:
                    got = await asyncio.to_thread(repair_clip, cfg, src, seg, steps, lang, Path(tmp))
            except Exception as e:
                results.append({"idx": seg["idx"], "before": seg["text"], "error": str(e)})
                continue
            after, _ = score(got["text"], vocab)
            better = bool(got["text"]) and got["text"] != seg["text"] and after <= seg["score"] - 0.15
            results.append({"idx": seg["idx"], "before": seg["text"], "after": got["text"], "before_score": seg["score"],
                            "after_score": after, "kept": better and apply, "steps": got["steps"]})
            if better:
                changes.append({"idx": seg["idx"], "text": got["text"]})
    if mended_dir:
        shutil.rmtree(mended_dir, ignore_errors=True)
    if apply and changes:
        await V.apply_changes(store, media_id, changes, "repair", "repair of garbled lines")
    if progress:
        progress({"type": "progress", "step": "repairing", "done": len(found), "total": len(found)})
    return {"lines": results, "changed": len(changes) if apply else 0, "steps": steps}
