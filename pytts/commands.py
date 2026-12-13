"""pytts subcommands (everything except the batch run). Each takes --json for machine-readable output."""

import argparse
import asyncio
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

from . import __version__
from . import audio as A
from . import settings as S
from .text import hms

LANGS = {"ur": "roman-urdu", "urdu": "roman-urdu", "roman-urdu": "roman-urdu", "en": "english",
         "english": "english", "mixed": "mixed"}


def _parser(cmd: str, help_: str) -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog=f"pytts {cmd}", description=help_)
    p.add_argument("--db", default=None, help="catalogue (default ~/.config/pytts/pytts.db)")
    p.add_argument("--config", default=None)
    p.add_argument("--json", action="store_true", help="JSON on stdout")
    return p


def _settings(args, **flags) -> S.Settings:
    cfg, _ = S.load({"db": getattr(args, "db", None), **flags}, getattr(args, "config", None))
    from . import logs
    logs.apply(cfg)
    return cfg


def _out(args, data: Any, text: str) -> None:
    if args.json:
        print(json.dumps(data, ensure_ascii=False, indent=1, default=str))
    elif text:
        print(text)


async def _store(cfg: S.Settings, must_exist: bool = True):
    from .store import Store
    if not cfg.db:
        raise SystemExit("no database configured (db: off)")
    if must_exist and not Path(cfg.db).is_file():
        raise SystemExit(f"no catalogue yet at {cfg.db}: run pytts on some recordings first")
    return await Store(cfg.db).open()


def _abs(path: str) -> str:
    return str(Path(path).expanduser().resolve())


def parse_time(v: Optional[str]) -> Optional[float]:
    """'83', '1:23', '00:01:23.5' -> seconds."""
    if v is None or v == "":
        return None
    parts = [float(x) for x in str(v).split(":")]
    t = 0.0
    for x in parts:
        t = t * 60 + x
    return t


# --------------------------------------------------------------------------- #
# search
# --------------------------------------------------------------------------- #
def search(argv: List[str]) -> int:
    p = _parser("search", "Full-text search over every transcript (and translation) in the catalogue.")
    p.add_argument("query", nargs="+", help="words (prefix-matched, \"a phrase\"); with AND / OR / NOT, ( ), -word or "
                   "field:value (speaker:Ali year:2024 duration>10m ...) it lists recordings instead of lines")
    p.add_argument("--files", action="store_true", help="list recordings (with their best lines), not lines")
    p.add_argument("--lang", choices=sorted(LANGS), help="only lines in this language")
    p.add_argument("--speaker", help="only this speaker (label like S1, or a named voice)")
    p.add_argument("--path", help="only files whose path contains this")
    p.add_argument("-n", "--limit", type=int, default=30)
    # "-word" is a word left out, not an option: options first, the rest is the search (after --)
    takes = {"--db", "--config", "--lang", "--speaker", "--path", "-n", "--limit"}
    flags = {"--json", "--files", "-h", "--help"}
    opts, words, it = [], [], iter(argv)
    for a in it:
        name = a.split("=", 1)[0]
        if name in takes:
            opts.append(a)
            if "=" not in a:
                opts.append(next(it, ""))
        elif a in flags:
            opts.append(a)
        elif a != "--":
            words.append(a)
    args = p.parse_args(opts + (["--"] + words if words else []))
    cfg = _settings(args)

    text = " ".join(args.query)
    from . import rules as R
    if args.files or R.has_operators(text):
        return _search_files(args, cfg, text)

    async def go():
        store = await _store(cfg)
        try:
            return await store.search(text, LANGS.get(args.lang or ""), args.speaker, args.path, args.limit)
        finally:
            await store.close()
    rows = asyncio.run(go())
    lines, last = [], None
    for r in rows:
        if r["path"] != last:
            lines.append(r["path"])
            last = r["path"]
        who = r["voice"] or r["speaker"] or ""
        lines.append(f"  {hms(r['t0'])}  {who:>10}  {r['snippet']}")
    _out(args, rows, "\n".join(lines) if lines else "no matches")
    return 0 if rows else 1


def _search_files(args, cfg, text: str) -> int:
    """The search language (as in the web app): recordings, best first, with their matching lines."""
    import re as _re
    from . import catalog as C

    async def go():
        store = await _store(cfg)
        try:
            q = text
            if args.lang:
                q += f" lang:{LANGS.get(args.lang, args.lang)}"
            if args.speaker:
                q += f' speaker:"{args.speaker}"'
            if args.path:
                q += f' path:"{args.path}"'
            return await C.search(store, C.Query(q, per_page=min(200, args.limit)), facets=False, snippets=3)
        finally:
            await store.close()
    res = asyncio.run(go())
    lines = [f"note: {res['warning']}"] if res.get("warning") else []
    for r in res["results"]:
        lines.append(f"{r['path']}  ({hms(r['duration'] or 0)}{', ' + r['language'] if r.get('language') else ''})")
        for sn in r.get("snippets", []):
            plain = _re.sub(r"</?mark>", lambda m: "[" if m.group(0) == "<mark>" else "]", sn["html"])
            import html as _html
            lines.append(f"  {hms(sn['t0'] or 0)}  {(sn['speaker'] or ''):>10}  {_html.unescape(plain)}")
    lines.append(f"{res['total']} recording{'s' if res['total'] != 1 else ''}")
    _out(args, res["results"], "\n".join(lines))
    return 0 if res["results"] else 1


# --------------------------------------------------------------------------- #
# voice search
# --------------------------------------------------------------------------- #
def _prepare_clip(path: str, t_from: Optional[float], t_to: Optional[float], tmp: Path) -> Path:
    """Decode a query clip through the same chain the catalogue's voiceprints saw (denoise + level)."""
    ff = A.need_ffmpeg()
    cut = (["-ss", str(t_from)] if t_from is not None else []) + (["-to", str(t_to)] if t_to is not None else [])
    raw, out = tmp / "q.wav", tmp / "qp.wav"
    A.run([ff, "-nostdin", "-hide_banner", "-y", "-v", "error", *cut, "-i", path, "-vn", "-ar", str(A.SR), "-ac", "1",
           "-c:a", "pcm_s16le", str(raw)])
    A.run([ff, "-nostdin", "-hide_banner", "-y", "-v", "error", "-i", str(raw), "-af", f"{A.DENOISE},{A.LEVEL}",
           "-c:a", "pcm_s16le", str(out)])
    return out


def clip_queries(cfg: S.Settings, path: str, t_from: Optional[float], t_to: Optional[float]) -> List[Dict[str, Any]]:
    """Voiceprint(s) of a clip: one query per speaker found in it, biggest first."""
    import numpy as np
    from .voice import centroids, ensure_model, voiceprint
    model = str(ensure_model(cfg.voice_model, S.CACHE_DIR))
    with tempfile.TemporaryDirectory(prefix="pytts_q_") as t:
        wav = _prepare_clip(path, t_from, t_to, Path(t))
        vp = voiceprint(str(wav), None, model, cfg.device, cfg.threads)
    if not vp["windows"]:
        raise SystemExit(f"no voice found in {path}" + (" in that range" if t_from or t_to else ""))
    cents = centroids(vp["embs"], vp["labels"])
    counts = {lab: vp["labels"].count(lab) for lab in cents}
    order = sorted(cents, key=lambda lab: -counts[lab])
    return [{"label": lab, "seconds": round(counts[lab] * 1.5 + 1.5, 1), "vector": np.asarray(cents[lab], np.float32)}
            for lab in order]


def _ranges(times: Sequence[Tuple[float, float]], sims, threshold: float, gap: float = 3.2) -> List[List[float]]:
    """Matching stretches: stored windows (3 s apart) at or above threshold, bridging one miss."""
    out: List[List[float]] = []
    for (a, b), s in zip(times, sims):
        if s < threshold:
            continue
        if out and a - out[-1][1] <= gap:
            out[-1][1] = max(out[-1][1], b)
            out[-1][2] = max(out[-1][2], float(s))
        else:
            out.append([a, b, float(s)])
    return [[round(a, 2), round(b, 2), round(s, 3)] for a, b, s in out]


async def voice_search(cfg: S.Settings, q, top: int, min_sim: float, exclude: Optional[int] = None,
                       ranges: bool = True) -> List[Dict[str, Any]]:
    import numpy as np
    from .voice import MATCH_SIM
    store = await _store(cfg)
    try:
        rows, mat = await store.centroids()
        if not rows:
            raise SystemExit("the catalogue has no voiceprints yet (run pytts with diarize on; for folders done "
                             "before: pytts --backfill-voices FOLDER)")
        qv = np.asarray(q, np.float32)
        qv = qv / max(float(np.linalg.norm(qv)), 1e-9)
        if mat.shape[1] != qv.shape[0]:
            raise SystemExit("voiceprint size mismatch: the catalogue was built with a different voice model")
        sims = mat @ qv
        hits = []
        for i in np.argsort(-sims):
            r = rows[int(i)]
            if exclude is not None and r["id"] == exclude:
                continue
            if sims[i] < min_sim or len(hits) >= top:
                break
            hit = {"speaker_id": r["id"], "path": r["path"], "label": r["label"], "voice": r["voice"],
                   "similarity": round(float(sims[i]), 3), "seconds": r["seconds"], "turns": r["turns"]}
            if ranges:
                times, W = await store.windows(r["id"])
                hit["ranges"] = _ranges(times, W @ qv, min(MATCH_SIM, float(sims[i]) - 0.05)) if len(times) else []
            hits.append(hit)
        return hits
    finally:
        await store.close()


def voice(argv: List[str]) -> int:
    from .voice import MATCH_SIM
    p = _parser("voice", "Find recordings (and the moments in them) where a voice speaks.")
    p.add_argument("clip", nargs="?", help="audio/video with the voice to look for")
    p.add_argument("--from", dest="t_from", help="start of the voice in the clip (83, 1:23, 00:01:23.5)")
    p.add_argument("--to", dest="t_to", help="end of the voice in the clip")
    p.add_argument("--like", help="an indexed speaker instead of a clip: id or path:S1 (see pytts speakers)")
    p.add_argument("--name", help="a named voice (see pytts name)")
    p.add_argument("--all-speakers", action="store_true", help="search for every voice in the clip, not just the main one")
    p.add_argument("--top", type=int, default=20)
    p.add_argument("--min", dest="min_sim", type=float, default=MATCH_SIM,
                   help=f"cosine similarity that counts as a match (default {MATCH_SIM})")
    p.add_argument("--assign", metavar="NAME", help="name every matching speaker NAME")
    p.add_argument("--device", default=None, choices=("auto", "cuda", "mps", "cpu"))
    args = p.parse_args(argv)
    if sum(x is not None for x in (args.clip, args.like, args.name)) != 1:
        p.error("give one of: CLIP, --like SPEAKER, --name VOICE")
    cfg = _settings(args, device=args.device)
    queries: List[Dict[str, Any]] = []
    exclude = None

    async def lookup():
        from .store import _vec
        store = await _store(cfg)
        try:
            if args.like:
                sp = await store.speaker(args.like)
                if not sp:
                    raise SystemExit(f"no speaker {args.like!r} (pytts speakers lists them)")
                return [{"label": f"{sp['path']}:{sp['label']}", "vector": _vec(sp["centroid"])}], sp["id"]
            v = await store.voice(args.name)
            if not v or v.get("centroid") is None:
                raise SystemExit(f"no named voice {args.name!r} (pytts name --list)")
            return [{"label": args.name, "vector": _vec(v["centroid"])}], None
        finally:
            await store.close()

    if args.clip:
        from . import bootstrap
        why = bootstrap.ensure(["voice"], cfg.device, cfg.auto_install)["voice"]
        if why:
            raise SystemExit(f"voice search needs onnxruntime: {why}")
        queries = clip_queries(cfg, args.clip, parse_time(args.t_from), parse_time(args.t_to))
        if not args.all_speakers:
            queries = queries[:1]
    else:
        queries, exclude = asyncio.run(lookup())
    results = []
    lines = []
    for q in queries:
        hits = asyncio.run(voice_search(cfg, q["vector"], args.top, args.min_sim, exclude))
        results.append({"query": q["label"], "matches": hits})
        if args.clip:
            nth = f"voice {queries.index(q) + 1} of {len(queries)}" if len(queries) > 1 else "main voice"
            lines.append(f"{nth} in {Path(args.clip).name} (~{q['seconds']:.0f}s):")
        else:
            lines.append(f"like {q['label']}:")
        for h in hits:
            name = f" ({h['voice']})" if h["voice"] else ""
            lines.append(f"  {h['similarity']:.2f}  #{h['speaker_id']:<5} {h['label']}{name}  "
                         f"{(h['seconds'] or 0) / 60:5.1f} min  {h['path']}")
            rs = h.get("ranges") or []
            if rs:
                shown = "  ".join(f"{hms(a)}-{hms(b)}" for a, b, _ in rs[:6])
                lines.append(f"         {shown}" + (f"  (+{len(rs) - 6} more)" if len(rs) > 6 else ""))
        if not hits:
            lines.append("  no match")
    if args.assign:
        ids = sorted({h["speaker_id"] for r in results for h in r["matches"]})
        if ids:
            async def name_them():
                store = await _store(cfg)
                try:
                    await store.name_speakers(args.assign, ids)
                finally:
                    await store.close()
            asyncio.run(name_them())
            lines.append(f"named {len(ids)} speaker{'s' * (len(ids) != 1)} {args.assign!r}")
    _out(args, results, "\n".join(lines))
    return 0 if any(r["matches"] for r in results) else 1


# --------------------------------------------------------------------------- #
# speakers / name
# --------------------------------------------------------------------------- #
def speakers(argv: List[str]) -> int:
    p = _parser("speakers", "Speakers found in the catalogue (id, file, label, minutes, name).")
    p.add_argument("path", nargs="?", help="only this file")
    p.add_argument("--unnamed", action="store_true")
    args = p.parse_args(argv)
    cfg = _settings(args)

    async def go():
        store = await _store(cfg)
        try:
            return await store.speakers(_abs(args.path) if args.path else None, args.unnamed)
        finally:
            await store.close()
    rows = asyncio.run(go())
    text = "\n".join(f"#{r['id']:<6} {r['label']:4s} {(r['seconds'] or 0) / 60:6.1f} min  {r['turns'] or 0:4d} turns  "
                     f"{(r['voice'] or '-'):12s} {r['path']}" for r in rows)
    _out(args, rows, text or "no speakers indexed")
    return 0


def name(argv: List[str]) -> int:
    p = _parser("name", "Give speakers a name; the name's voiceprint then finds them everywhere.")
    p.add_argument("voice", nargs="?", help="the name")
    p.add_argument("speakers", nargs="*", help="speaker ids or path:S1 (see pytts speakers)")
    p.add_argument("--auto", action="store_true",
                   help="also name every unnamed speaker whose voice matches the name's voiceprint")
    p.add_argument("--min", dest="min_sim", type=float, default=0.65, help="similarity for --auto (default 0.65)")
    p.add_argument("--dry-run", action="store_true", help="with --auto: list, don't name")
    p.add_argument("--list", action="store_true", help="list named voices")
    p.add_argument("--rename", metavar="NEW", help="rename the voice (an existing name merges the two)")
    p.add_argument("--remove", action="store_true", help="forget the name (its speakers stay, unnamed)")
    p.add_argument("--unassign", action="store_true", help="unname the given speakers (no voice name needed)")
    args = p.parse_args(argv)
    cfg = _settings(args)
    if args.unassign and args.voice:  # `pytts name --unassign 12 path:S2`: the first ref parsed as the voice
        args.speakers, args.voice = [args.voice, *args.speakers], None

    async def go() -> Tuple[Any, str]:
        import numpy as np
        from .store import _vec
        store = await _store(cfg)
        try:
            if args.unassign:
                ids = []
                for ref in args.speakers:
                    sp = await store.speaker(ref)
                    if not sp:
                        raise SystemExit(f"no speaker {ref!r} (pytts speakers lists them)")
                    ids.append(sp["id"])
                await store.unname_speakers(ids)
                return {"unassigned": ids}, f"unnamed {len(ids)} speaker{'s' * (len(ids) != 1)}"
            if args.rename and args.voice:
                try:
                    how = await store.rename_voice(args.voice, args.rename)
                except KeyError:
                    raise SystemExit(f"no named voice {args.voice!r}") from None
                return {"voice": args.voice, "to": args.rename, "result": how}, f"{how} {args.voice!r} -> {args.rename!r}"
            if args.remove and args.voice:
                try:
                    n = await store.delete_voice(args.voice)
                except KeyError:
                    raise SystemExit(f"no named voice {args.voice!r}") from None
                return {"voice": args.voice, "removed": True, "speakers": n}, (
                    f"forgot {args.voice!r} ({n} speaker{'s' * (n != 1)} now unnamed)")
            if args.list or not args.voice:
                rows = await store._all("SELECT v.name, COUNT(sp.id) AS speakers, ROUND(SUM(sp.seconds) / 60, 1) AS "
                                        "minutes FROM voices v LEFT JOIN speakers sp ON sp.voice_id = v.id "
                                        "GROUP BY v.id ORDER BY v.name")
                return rows, "\n".join(f"{r['name']:20s} {r['speakers']:4d} speakers  {r['minutes'] or 0:7.1f} min"
                                       for r in rows) or "no named voices"
            ids = []
            for ref in args.speakers:
                sp = await store.speaker(ref)
                if not sp:
                    raise SystemExit(f"no speaker {ref!r} (pytts speakers lists them)")
                ids.append(sp["id"])
            if ids:
                await store.name_speakers(args.voice, ids)
            added: List[Dict[str, Any]] = []
            if args.auto:
                v = await store.voice(args.voice)
                if not v or v.get("centroid") is None:
                    raise SystemExit(f"{args.voice!r} has no speakers yet: name one first (pytts name "
                                     f"{args.voice!r} SPEAKER)")
                rows, mat = await store.centroids()
                q = _vec(v["centroid"])
                sims = mat @ (q / max(float(np.linalg.norm(q)), 1e-9))
                for r, s in zip(rows, sims):
                    if r["voice"] is None and s >= args.min_sim:
                        added.append({**r, "similarity": round(float(s), 3)})
                if added and not args.dry_run:
                    await store.name_speakers(args.voice, [r["id"] for r in added])
            verb = "would name" if args.dry_run else "named"
            lines = [f"named {len(ids)} speaker{'s' * (len(ids) != 1)} {args.voice!r}"] if ids else []
            lines += [f"{verb} #{r['id']} {r['label']} ({r['similarity']:.2f}) {r['path']}" for r in added]
            return {"voice": args.voice, "named": ids, "auto": added}, "\n".join(lines) or "nothing to do"
        finally:
            await store.close()
    data, text = asyncio.run(go())
    _out(args, data, text)
    return 0


# --------------------------------------------------------------------------- #
# show / extract
# --------------------------------------------------------------------------- #
async def _media_doc(cfg: S.Settings, path: str) -> Dict[str, Any]:
    store = await _store(cfg)
    try:
        m = await store.media(_abs(path))
        if not m:
            raise SystemExit(f"{path} isn't in the catalogue")
        for k in ("tags", "probe", "archive", "quality", "speech", "restore", "timings", "outputs"):
            if isinstance(m.get(k), str):
                try:
                    m[k] = json.loads(m[k])
                except ValueError:
                    pass
        segs = await store.segments(m["id"])
        spk = await store.speakers(m["path"])
        turns = await store.turns(m["id"])
        return {"media": m, "segments": segs, "speakers": spk, "turns": turns}
    finally:
        await store.close()


def show(argv: List[str]) -> int:
    p = _parser("show", "A file's catalogue entry: media facts, quality, and the timed transcript with speakers.")
    p.add_argument("path")
    p.add_argument("--translation", action="store_true", help="show the English under each line")
    p.add_argument("--probe", action="store_true", help="include the full ffprobe document (with --json)")
    args = p.parse_args(argv)
    cfg = _settings(args)
    doc = asyncio.run(_media_doc(cfg, args.path))
    m = doc["media"]
    if not args.probe:
        m.pop("probe", None)
    names = {s["label"]: s["voice"] for s in doc["speakers"] if s["voice"]}
    q = m.get("quality") or {}
    head = [m["path"],
            f"  {m.get('codec') or '?'} {m.get('sample_rate') or '?'} Hz · {hms(m.get('duration'))} · "
            f"{(m.get('size') or 0) / 1e6:.1f} MB" + (f" · recorded {m['created']}" if m.get("created") else ""),
            f"  result: {m.get('kind') or 'not processed'} — {m.get('status') or ''}"]
    if q:
        head.append(f"  quality: SNR {q.get('snr_db', '?')} dB · bandwidth {q.get('bandwidth_hz', '?')} Hz · "
                    f"clipped {q.get('clipped_ratio', 0):.1e} · clicks/min {q.get('clicks_per_min', '?')} · "
                    f"hum {q.get('hum_db', '?')} dB")
    if doc["speakers"]:
        head.append("  speakers: " + ", ".join(f"{s['label']}{' (' + s['voice'] + ')' if s['voice'] else ''} "
                                               f"{(s['seconds'] or 0) / 60:.1f} min" for s in doc["speakers"]))
    body = []
    for s in doc["segments"]:
        who = s["speaker"] or ""
        who = f"{who} ({names[who]})" if who in names else who
        body.append(f"[{hms(s['t0'])}] {who + ': ' if who else ''}{s['text']}")
        if args.translation and s.get("translation"):
            body.append(f"           {s['translation']}")
    _out(args, doc, "\n".join(head + [""] + body))
    return 0


def extract(argv: List[str]) -> int:
    p = _parser("extract", "Write each speaker's turns from a recording as its own audio file.")
    p.add_argument("path")
    p.add_argument("--speaker", action="append", help="label (S1) or named voice; repeat (default: all)")
    p.add_argument("--out", help="folder (default: <file>.speakers/ next to the file)")
    p.add_argument("--pad", type=float, default=0.15, help="seconds kept around each turn")
    args = p.parse_args(argv)
    cfg = _settings(args)
    doc = asyncio.run(_media_doc(cfg, args.path))
    if not doc["turns"]:
        raise SystemExit(f"no speaker turns for {args.path} (run pytts with diarize on, or --backfill-voices)")
    names = {s["label"]: s["voice"] for s in doc["speakers"]}
    wanted = set(args.speaker or [])
    labels = [l for l in dict.fromkeys(t["label"] for t in doc["turns"])
              if not wanted or l in wanted or (names.get(l) and names[l] in wanted)]
    if not labels:
        raise SystemExit(f"no speaker matching {sorted(wanted)}; this file has {sorted(set(names) | set(names.values()) - {None})}")
    import numpy as np
    import soundfile as sf
    src = Path(args.path).expanduser()
    out_dir = Path(args.out).expanduser() if args.out else src.with_name(src.name + ".speakers")
    out_dir.mkdir(parents=True, exist_ok=True)
    sr = 48000
    with tempfile.TemporaryDirectory(prefix="pytts_x_") as t:
        media = src
        if src.suffix.lower() == ".whisper":
            media = A.extract_whisper_audio(src, Path(t))
        wav = Path(t) / "full.wav"
        A.run([A.need_ffmpeg(), "-nostdin", "-hide_banner", "-y", "-v", "error", "-i", str(media), "-vn",
               "-ar", str(sr), "-ac", "1", "-c:a", "pcm_s16le", str(wav)])
        x, _ = sf.read(str(wav), dtype="float32")
    fade = int(0.01 * sr)
    written = []
    for lab in labels:
        pieces = []
        for tr in doc["turns"]:
            if tr["label"] != lab:
                continue
            a, b = int(max(0.0, tr["t0"] - args.pad) * sr), int(min(len(x) / sr, tr["t1"] + args.pad) * sr)
            seg = x[a:b].copy()
            if len(seg) > 2 * fade:
                seg[:fade] *= np.linspace(0, 1, fade, dtype=np.float32)
                seg[-fade:] *= np.linspace(1, 0, fade, dtype=np.float32)
            pieces.append(seg)
        if not pieces:
            continue
        tag = f"{lab}.{re.sub(r'[^A-Za-z0-9_-]+', '_', names[lab])}" if names.get(lab) else lab
        dest = out_dir / f"{src.stem}.{tag}.flac"
        sf.write(str(dest), np.concatenate(pieces), sr, format="FLAC")
        written.append({"speaker": lab, "voice": names.get(lab), "file": str(dest),
                        "seconds": round(sum(len(p) for p in pieces) / sr, 1)})
    _out(args, written, "\n".join(f"{w['seconds']:7.1f}s  {w['file']}" for w in written))
    return 0


# --------------------------------------------------------------------------- #
# restore (standalone)
# --------------------------------------------------------------------------- #
def restore(argv: List[str]) -> int:
    p = _parser("restore", "Repair recordings for listening: writes <file>.restored.flac (48 kHz where the "
                           "steps allow, loudness-normalised).")
    p.add_argument("files", nargs="+")
    p.add_argument("--steps", default="auto",
                   help="auto (measure, then fix what's wrong) or a list: declick,declip,dehum,gtcrn,isolate,lavasr,"
                        "vocals,audiosep:<what to keep>")
    p.add_argument("--denoiser", default=None, choices=S.DENOISERS,
                   help="what auto uses on noisy audio: gtcrn (fast) or isolate (Inworld voice isolator, GPU)")
    p.add_argument("--out", help="folder for the results (default: next to each file)")
    p.add_argument("--force", action="store_true", help="write a copy even when auto finds nothing to fix")
    p.add_argument("--device", default=None, choices=("auto", "cuda", "mps", "cpu"))
    args = p.parse_args(argv)
    cfg = _settings(args, device=args.device, enhance=args.steps, denoiser=args.denoiser)
    from . import preflight
    cfg, features, _ = preflight.check(cfg, lambda m: print(f"pytts: {m}", file=sys.stderr), need_whisper=False)
    from .restore import run_steps
    available = [s for s, why in features["restore"].items() if not why]
    ff = A.need_ffmpeg()
    results = []
    for f in args.files:
        src = Path(f).expanduser()
        row: Dict[str, Any] = {"file": str(src)}
        try:
            with tempfile.TemporaryDirectory(prefix="pytts_r_") as t:
                tmp = Path(t)
                media = A.extract_whisper_audio(src, tmp) if src.suffix.lower() == ".whisper" else src
                raw16 = tmp / "raw16.wav"
                A.run([ff, "-nostdin", "-y", "-v", "error", "-i", str(media), "-vn", "-ar", str(A.SR), "-ac", "1",
                       "-c:a", "pcm_s16le", str(raw16)])
                q = A.quality(str(raw16))
                steps = A.plan_steps(cfg.enhance, q, available, cfg.denoiser)
                row.update(quality=q, steps=steps)
                if not steps and not args.force:
                    row["result"] = "nothing to fix"
                    results.append(row)
                    continue
                cur = tmp / "r48.wav"
                A.run([ff, "-nostdin", "-y", "-v", "error", "-i", str(media), "-vn", "-ar", "48000", "-ac", "1",
                       "-c:a", "pcm_s16le", str(cur)])
                flt = A.dsp_filter(steps, q)
                if flt:
                    nxt = tmp / "rdsp.wav"
                    A.run([ff, "-nostdin", "-y", "-v", "error", "-i", str(cur), "-af", flt, "-c:a", "pcm_s16le",
                           str(nxt)])
                    cur = nxt
                model_steps = [s for s in steps if s.split(":")[0] in A.MODEL_STEPS]
                rate = 48000
                if model_steps:
                    nxt = tmp / "rmodel.wav"
                    rep = run_steps(str(cur), str(nxt), model_steps, cfg.device, str(S.CACHE_DIR), cfg.audiosep_dir,
                                    q.get("bandwidth_hz"), cfg.threads)
                    rate, cur = rep["sample_rate"], nxt
                out_dir = Path(args.out).expanduser() if args.out else src.parent
                out_dir.mkdir(parents=True, exist_ok=True)
                dest = out_dir / (src.name + ".restored.flac")
                A.run([ff, "-nostdin", "-y", "-v", "error", "-i", str(cur), "-af", "loudnorm=I=-18:TP=-1.5:LRA=11",
                       "-ar", str(max(rate, 16000)), "-c:a", "flac", str(dest)])
                row.update(result="restored", output=str(dest))
        except Exception as e:
            row["result"] = f"failed: {type(e).__name__}: {e}"
        results.append(row)
    lines = []
    for r in results:
        q = r.get("quality") or {}
        meas = (f"SNR {q.get('snr_db', '?')} dB, bandwidth {q.get('bandwidth_hz', '?')} Hz, clipped "
                f"{q.get('clipped_ratio', 0):.1e}, clicks/min {q.get('clicks_per_min', '?')}, hum {q.get('hum_db', '?')} dB")
        lines.append(f"{r['file']}\n  {meas}\n  {', '.join(r.get('steps') or []) or 'no steps'} -> {r['result']}"
                     + (f"\n  {r['output']}" if r.get("output") else ""))
    _out(args, results, "\n".join(lines))
    return 1 if any(r["result"].startswith("failed") for r in results) else 0


# --------------------------------------------------------------------------- #
# stats / config / doctor
# --------------------------------------------------------------------------- #
STAGE_NAMES = {"decode": "decode", "quality": "measure", "restore": "restore", "prepare": "denoise + silence + level",
               "speech_check": "speech check (VAD + music)", "whisper": "whisper (GPU)", "voiceprints": "voiceprints"}


def stats(argv: List[str]) -> int:
    p = _parser("stats", "What the catalogue holds.")
    p.add_argument("--timings", action="store_true",
                   help="where the time goes: minutes per hour of audio for each stage, and recent runs' speed")
    args = p.parse_args(argv)
    cfg = _settings(args)

    async def go():
        store = await _store(cfg)
        try:
            return await (store.timings() if args.timings else store.stats())
        finally:
            await store.close()
    st = asyncio.run(go())
    if args.timings:
        h = st["audio_hours"]
        lines = [f"{st['files']} transcribed files, {h:.2f} h of audio"]
        if h:
            lines.append("minutes per hour of audio (stages overlap across files; whisper is GPU, the rest CPU):")
            for k, v in sorted(st["stage_seconds"].items(), key=lambda kv: -kv[1]):
                lines.append(f"  {STAGE_NAMES.get(k, k):28s} {v / h / 60:7.1f}")
        for r in st["runs"]:
            when = time.strftime("%Y-%m-%d %H:%M", time.localtime(r["started"])) if r.get("started") else "?"
            busy = f", GPU busy {r['gpu_busy_pct']:.0f}%" if r.get("gpu_busy_pct") is not None else ""
            speed = f"{r['x_realtime']}x realtime" if r.get("x_realtime") else "no audio"
            lines.append(f"run {when}: {r.get('files') or 0} files, {r.get('audio_hours') or 0:.2f} h, {speed}{busy}")
        _out(args, st, "\n".join(lines))
        return 0
    lines = [f"{st['db']} ({st['size_mb']} MB)"]
    for kind, v in sorted((st.get("files") or {}).items()):
        lines.append(f"  {kind:12s} {v['count']:6d} files  {v['hours']:8.2f} h")
    for k in ("segments", "speakers", "voiceprints", "named voices", "runs"):
        lines.append(f"  {k:12s} {st[k]:6d}")
    if st.get("languages"):
        lines.append("  languages    " + ", ".join(f"{k} {v}" for k, v in st["languages"].items()))
    _out(args, st, "\n".join(lines))
    return 0


def config(argv: List[str]) -> int:
    p = _parser("config", f"Show the effective settings, or create {S.CONFIG_FILE}.")
    p.add_argument("--init", action="store_true", help="write a commented config.yml (if there isn't one)")
    p.add_argument("--path", action="store_true", help="print the config file's path")
    args = p.parse_args(argv)
    if args.path:
        print(S.CONFIG_FILE)
        return 0
    if args.init:
        if S.CONFIG_FILE.exists():
            print(f"{S.CONFIG_FILE} exists; edit it directly")
            return 0
        S.CONFIG_FILE.parent.mkdir(parents=True, exist_ok=True)
        # (filled in by name: the template's examples have braces of their own - {name}, {in}, {out})
        text = S.CONFIG_TEMPLATE
        for k, v in (("path", S.CONFIG_FILE), ("root", S.ROOT), ("db", S.DEFAULT_DB)):
            text = text.replace("{" + k + "}", str(v))
        S.CONFIG_FILE.write_text(text)
        print(f"wrote {S.CONFIG_FILE}")
        return 0
    cfg = _settings(args)
    d = S.as_dict(cfg)
    text = "\n".join(f"{k}: {json.dumps(v, ensure_ascii=False)}" for k, v in d.items())
    _out(args, d, f"# effective settings (defaults < {S.CONFIG_FILE} < env PYTTS_* < flags)\n{text}")
    return 0


def _version_of(cmd: List[str]) -> str:
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=20)
        return (r.stdout or r.stderr).strip().splitlines()[0][:100] if (r.stdout or r.stderr) else ""
    except (OSError, subprocess.SubprocessError, IndexError):
        return ""


def doctor(argv: List[str]) -> int:
    p = _parser("doctor", "Check this machine: Python, GPU, tools, models, optional features, catalogue.")
    args = p.parse_args(argv)
    from . import bootstrap, provision
    cfg = _settings(args)
    rep: Dict[str, Any] = {"pytts": __version__, "python": sys.version.split()[0], "executable": sys.executable,
                           "environment": "virtualenv" if bootstrap.in_env() else "system", "home": str(S.HOME),
                           "root": cfg.root, "device": cfg.device}
    try:
        import torch
        rep["torch"] = {"version": torch.__version__, "cuda": torch.cuda.is_available(),
                        "mps": bool(getattr(torch.backends, "mps", None) and torch.backends.mps.is_available())}
    except Exception as e:
        rep["torch"] = f"not available ({type(e).__name__})"
    try:
        import onnxruntime as ort
        rep["onnxruntime"] = {"version": ort.__version__, "providers": ort.get_available_providers()}
    except Exception:
        rep["onnxruntime"] = "not installed"
    tr_ = A.tool_report()
    ff = tr_["ffmpeg"]["path"]
    rep["ffmpeg"] = {"path": ff, "found": tr_["ffmpeg"]["how"], "version": _version_of([ff, "-version"]) if ff else "",
                     "ffprobe": tr_["ffprobe"]["path"]}
    rep["whisper_cli"] = {"path": cfg.whisper_bin, "ok": Path(cfg.whisper_bin).is_file()}
    model = cfg.model
    rep["model"] = {"path": model, "ok": model.startswith("hf:") or Path(model).is_file(),
                    "mb": round(Path(model).stat().st_size / 1e6) if Path(model).is_file() else None}
    tr = Path(cfg.translator_dir)
    rep["translator"] = {"dir": str(tr), "ok": (tr / "serve.py").is_file() and (tr / "export").is_dir()}
    feats = {}
    names = ["vad", "classify", "voice", "gtcrn", "isolate", "lavasr", "vocals", "pyannote", "audiosep"]
    if bootstrap.apple_silicon():
        names.append("soc")
    for f in names:
        lacking = [req for mod, req in bootstrap.FEATURES[f] if not bootstrap.have(mod)]
        feats[f] = "ok" if not lacking else f"missing {', '.join(lacking)} -> pytts setup {f}"
    if feats["isolate"] == "ok":
        try:
            from .restore import isolate_device
            where, why = isolate_device(cfg.device)
            feats["isolate"] = f"ok ({where})" if where != "cpu" else f"ok, but on the CPU: slow ({why})"
        except Exception as e:
            feats["isolate"] = f"installed, but {type(e).__name__}: {e}"
    if feats["audiosep"] == "ok" and not provision.audiosep_ready(cfg.audiosep_dir):
        feats["audiosep"] = "no checkpoints -> pytts setup audiosep"
    from .voice import MODEL_FILE
    vm = Path(cfg.voice_model) if cfg.voice_model else S.CACHE_DIR / "models" / MODEL_FILE
    if feats["voice"] == "ok" and not vm.is_file():
        feats["voice"] = f"model not downloaded yet ({vm}) -> pytts setup models"
    if cfg.diarize == "off":
        feats["voice"] += "  (diarize: off in your settings)"
    rep["features"] = feats
    rep["db"] = {"path": cfg.db, "mb": round(Path(cfg.db).stat().st_size / 1e6, 1) if cfg.db and Path(cfg.db).is_file()
                 else None}
    rep["config"] = str(S.CONFIG_FILE) if S.CONFIG_FILE.is_file() else f"{S.CONFIG_FILE} (none; pytts config --init)"
    rep["on_path"] = shutil.which("pytts")
    lines = [f"pytts {__version__} · Python {rep['python']} ({rep['environment']}) {rep['executable']}",
             f"device: {cfg.device} · torch: {rep['torch']} · onnxruntime: "
             f"{rep['onnxruntime'] if isinstance(rep['onnxruntime'], str) else ', '.join(rep['onnxruntime']['providers'])}",
             f"ffmpeg: {ff + ' (' + tr_['ffmpeg']['how'] + ')' if ff else 'MISSING - ' + A.FFMPEG_MISSING}",
             f"whisper.cpp: {cfg.whisper_bin} {'ok' if rep['whisper_cli']['ok'] else 'MISSING -> pytts setup whisper'}",
             f"model: {model} {'ok' if rep['model']['ok'] else 'MISSING -> set model: in ' + str(S.CONFIG_FILE)}",
             f"translator: {tr} {'ok' if rep['translator']['ok'] else 'not found (translation off)'}"]
    lines += [f"  {f:9s} {v}" for f, v in feats.items()]
    lines += [f"catalogue: {cfg.db or 'off'}" + (f" ({rep['db']['mb']} MB)" if rep["db"]["mb"] is not None else ""),
              f"config: {rep['config']}", f"on PATH: {rep['on_path'] or 'no (pytts install)'}"]
    _out(args, rep, "\n".join(lines))
    return 0 if rep["whisper_cli"]["ok"] and rep["model"]["ok"] and ff else 1


# --------------------------------------------------------------------------- #
# setup / install
# --------------------------------------------------------------------------- #
SETUP_TARGETS = ("base", "whisper", "models", "gtcrn", "isolate", "lavasr", "vocals", "pyannote", "audiosep", "soc",
                 "all", "sonic")


def setup(argv: List[str]) -> int:
    p = argparse.ArgumentParser(prog="pytts setup", description="Install or build what pytts can fetch itself.")
    p.add_argument("targets", nargs="*", default=["base"], choices=SETUP_TARGETS,
                   help="base: packages for a default run · whisper: build whisper.cpp · models: CAM++ + GTCRN · "
                        "gtcrn/isolate/lavasr/vocals/pyannote/audiosep: restoration and diarization extras · "
                        "soc: Apple Silicon clocks/throttle/bandwidth (actop) · sonic: the search engine that finds "
                        "words spelled differently (Homebrew's, the official build, or built with cargo) · all")
    p.add_argument("--device", default=None, choices=("auto", "cuda", "mps", "cpu"))
    p.add_argument("--rebuild", action="store_true", help="whisper: rebuild even if it's there")
    args = p.parse_args(argv)
    from . import bootstrap, provision
    dev = S.detect_device() if args.device in (None, "auto") else args.device
    targets = list(dict.fromkeys(args.targets))
    if "all" in targets:
        targets = ["base", "whisper", "models", "gtcrn", "isolate", "lavasr", "vocals", "pyannote", "audiosep"]
    failed = []
    for t in targets:
        try:
            if t == "base":
                if bootstrap.base(dev):
                    failed.append(t)
            elif t == "whisper":
                dest = S.HOME / "whisper.cpp"
                if args.rebuild and (dest / "build").is_dir():
                    shutil.rmtree(dest / "build")
                print(f"whisper.cpp: {provision.build_whisper(dev, dest)}")
            elif t == "models":
                from .restore import gtcrn_path
                from .voice import ensure_model
                print(f"voice model: {ensure_model('', S.CACHE_DIR)}")
                print(f"gtcrn model: {gtcrn_path(S.CACHE_DIR)}")
            elif t == "audiosep":
                print(f"audiosep: {provision.setup_audiosep(device=dev)}")
            elif t == "sonic":
                from . import sonic as SN
                cfg, _ = S.load({}, None)
                try:
                    path = SN.install(cfg, lambda m: print(f"sonic: {m}", flush=True))
                except SN.SonicError as e:
                    print(f"sonic: {e}", file=sys.stderr)
                    failed.append(t)
                    continue
                print(f"sonic: {path} ({SN.version_of(path) or '?'}): pytts serve starts it (search_engine: auto)")
            else:
                why = bootstrap.ensure([t], dev)[t]
                if why:
                    print(f"{t}: {why}", file=sys.stderr)
                    failed.append(t)
                elif t == "gtcrn":
                    from .restore import gtcrn_path
                    gtcrn_path(S.CACHE_DIR)
                elif t == "isolate":
                    print(f"isolate: {provision.isolator_model()}")
                if t == "pyannote" and not why and not (os.environ.get("HF_TOKEN") or os.environ.get("HUGGINGFACE_TOKEN")):
                    print("pyannote: accept the model terms at https://huggingface.co/pyannote/speaker-diarization-3.1 "
                          "and export HF_TOKEN=<your token>", file=sys.stderr)
        except (provision.SetupError, OSError) as e:
            print(f"{t}: {e}", file=sys.stderr)
            failed.append(t)
    if failed:
        print(f"not set up: {', '.join(failed)}", file=sys.stderr)
    return 1 if failed else 0


def install(argv: List[str]) -> int:
    p = argparse.ArgumentParser(prog="pytts install", description="Put the pytts command on your PATH.")
    p.add_argument("--dir", help="where to put it (default: /usr/local/bin if writable, else ~/.local/bin)")
    p.add_argument("--force", action="store_true", help="replace an existing pytts there")
    args = p.parse_args(argv)
    launcher = S.PACKAGE_DIR.parent / "bin" / "pytts"
    candidates = [Path(args.dir).expanduser()] if args.dir else [
        Path("/usr/local/bin"), Path("/opt/homebrew/bin"), Path.home() / ".local" / "bin"]
    path_dirs = [Path(d) for d in os.environ.get("PATH", "").split(os.pathsep) if d]
    dest_dir = None
    for d in candidates:
        if args.dir or (d.is_dir() and os.access(d, os.W_OK)) or d == Path.home() / ".local" / "bin":
            dest_dir = d
            break
    assert dest_dir is not None
    dest_dir.mkdir(parents=True, exist_ok=True)
    dest = dest_dir / "pytts"
    if dest.exists() or dest.is_symlink():
        same = dest.is_symlink() and Path(os.path.realpath(dest)) == launcher.resolve()
        if not same and not args.force:
            raise SystemExit(f"{dest} exists and isn't this pytts; --force replaces it")
        dest.unlink()
    if launcher.is_file():
        dest.symlink_to(launcher)
    else:  # installed as a package without the launcher: a shim pinned to this interpreter
        dest.write_text(f'#!/bin/sh\nexec "{sys.executable}" -m pytts "$@"\n')
        dest.chmod(0o755)
    print(f"installed {dest} -> {launcher if launcher.is_file() else sys.executable}")
    if dest_dir not in path_dirs:
        rc = "~/.zshrc" if "zsh" in os.environ.get("SHELL", "") else "~/.bashrc"
        print(f"{dest_dir} isn't on your PATH; add it with:\n  echo 'export PATH=\"{dest_dir}:$PATH\"' >> {rc} "
              f"&& exec $SHELL\nor link it system-wide instead:\n  sudo ln -sf {launcher} /usr/local/bin/pytts")
    other = shutil.which("pytts")
    if other and Path(os.path.realpath(other)) != Path(os.path.realpath(dest)):
        print(f"note: another pytts comes first on PATH: {other}")
    return 0


def voices(argv: List[str]) -> int:
    p = _parser("voices", "Browse the voices in the catalogue: listen, name, rename, merge, forget (terminal UI). "
                          "Keys: p play · s stop · n name · e rename · x unname/forget · f similar · a auto-name · "
                          "space mark · / filter · q quit")
    p.add_argument("--list", action="store_true", help="print the named voices instead of opening the UI")
    p.add_argument("--regroup", action="store_true",
                   help="dissolve the Unknown voices you haven't renamed and group every speaker again "
                        "(e.g. after changing group_sim)")
    p.add_argument("--seconds", type=float, default=12.0, help="length of the samples you hear (default 12)")
    args = p.parse_args(argv)
    cfg = _settings(args)
    if not cfg.db or not Path(cfg.db).is_file():
        raise SystemExit(f"no catalogue yet at {cfg.db}: run pytts on some recordings first")

    async def grouping(regroup: bool):
        store = await _store(cfg)
        try:
            return await store.group_speakers(sim=cfg.group_sim, regroup=regroup)
        finally:
            await store.close()
    if args.regroup or cfg.group_voices:
        got = asyncio.run(grouping(args.regroup))
        if (got["linked"] or got["new"]) and not args.json:
            print(f"grouped {got['linked'] + got['new']} speakers: {got['linked']} into known voices, "
                  f"{got['new']} new Unknown", file=sys.stderr)
    if args.list or args.json or args.regroup or not (sys.stdin.isatty() and sys.stdout.isatty()):
        async def go():
            store = await _store(cfg)
            try:
                return await store.voices(), len(await store.speakers(unnamed=True))
            finally:
                await store.close()
        rows, unnamed = asyncio.run(go())
        text = "\n".join(f"{r['name']:24s} {r['speakers']:4d} speakers  {r['files']:4d} files  {r['minutes']:7.1f} min"
                         + ("  (auto: rename to name it)" if r.get("auto") else "") for r in rows) or "no voices yet"
        _out(args, {"voices": rows, "unnamed_speakers": unnamed}, text + f"\n({unnamed} unnamed speakers)")
        return 0
    from . import bootstrap
    why = bootstrap.ensure(["tui"], cfg.device, cfg.auto_install)["tui"]
    if why:
        raise SystemExit(f"the voices UI needs textual: {why}")
    from .voices_tui import VoicesApp
    VoicesApp(cfg.db, args.seconds).run()
    return 0


def listen(argv: List[str]) -> int:
    p = _parser("listen", "Hear a speaker or a named voice: a short sample cut from the original recording.")
    p.add_argument("ref", help="speaker id, path:S1, or a voice name")
    p.add_argument("--seconds", type=float, default=12.0, help="length of each sample (default 12)")
    p.add_argument("-n", "--sample", type=int, default=1,
                   help="which sample: 1 = the clearest; 2, 3, ... = the next ones (a voice moves through its "
                        "recordings)")
    p.add_argument("--each", action="store_true", help="play every sample in turn (Ctrl-C to stop)")
    p.add_argument("--save", metavar="FILE.wav", help="write the sample instead of playing it")
    args = p.parse_args(argv)
    cfg = _settings(args)
    from .listen import Player, make_sample, plan, sources, title

    async def go():
        store = await _store(cfg)
        try:
            return await sources(store, args.ref)
        except LookupError as e:
            raise SystemExit(str(e)) from None
        finally:
            await store.close()
    samples = plan(asyncio.run(go()), args.seconds)
    if not 1 <= args.sample <= len(samples):
        raise SystemExit(f"{args.ref!r} has {len(samples)} sample{'s' * (len(samples) != 1)} of ~{args.seconds:.0f}s")
    todo = range(args.sample - 1, len(samples) if args.each else args.sample)
    player = Player()
    with tempfile.TemporaryDirectory(prefix="pytts_l_") as t:
        for i in todo:
            smp = samples[i]
            wav = args.save or str(Path(t) / f"sample{i}.wav")
            secs = make_sample(smp["speaker"]["path"], smp["turns"], wav, args.seconds, exact=True)
            label = f"{title(smp['speaker'])} · sample {i + 1}/{len(samples)}"
            if args.save:
                _out(args, {"file": wav, "seconds": round(secs, 1), "speaker": label, "sample": i + 1,
                            "samples": len(samples)}, f"{wav} ({secs:.0f}s) {label}")
                return 0
            print(f"▶ {label} ({secs:.0f}s)" + (f"  · next: pytts listen {shlex.quote(args.ref)} -n {i + 2}"
                                                 if i + 1 < len(samples) and not args.each else ""), file=sys.stderr)
            try:
                player.play(wav)
                player.wait()
            except RuntimeError as e:
                raise SystemExit(str(e)) from None
            except KeyboardInterrupt:
                player.stop()
                return 130
    return 0


def rag(argv: List[str]) -> int:
    """pytts rag status|build|search|ask COLLECTION [TEXT]: a collection's semantic index (LanceDB)."""
    p = _parser("rag", "A collection's semantic index: build it, search it by meaning, answer from it.")
    p.add_argument("action", choices=["status", "build", "search", "ask"])
    p.add_argument("collection", help="its name or number")
    p.add_argument("text", nargs="*", help="what to look for / the question")
    p.add_argument("--force", action="store_true", help="build: index every recording again")
    p.add_argument("-n", "--limit", type=int, default=8)
    args = p.parse_args(argv)
    cfg = _settings(args)
    from . import rag as G

    async def go():
        store = await _store(cfg)
        try:
            if args.action == "status":
                return await G.status(store, args.collection, cfg)
            if args.action == "build":
                from .bootstrap import ensure
                missing = ensure(["rag"]).get("rag")
                if missing:
                    raise SystemExit(f"the index needs LanceDB: {missing}")
                return await G.build(store, args.collection, cfg, lambda ev: print(
                    f"\r  {ev.get('done')}/{ev.get('total')}", end="", file=sys.stderr, flush=True), args.force)
            text = " ".join(args.text).strip()
            if not text:
                raise SystemExit(f"pytts rag {args.action}: say what to look for")
            hits = await G.search(store, args.collection, cfg, text, args.limit)
            if args.action == "search":
                return hits
            from . import collect as K
            from .ai import Runner, SYSTEM
            from .llm import Client
            client = Client.from_settings(cfg)
            if client.problem():
                raise SystemExit(f"answering needs an AI provider: {client.problem()}")
            cid = await K.resolve(store, args.collection)
            name = (await K.get(store, cid))["name"]
            answer = await asyncio.to_thread(Runner(client, cfg, lambda ev: print(ev.get("text", ""), end="", flush=True)
                                                    if ev.get("type") == "text" else None).call,
                                             G.answer_messages(name, hits, [], text, SYSTEM), "answer", True)
            print()
            return {"answer": answer, "passages": hits}
        finally:
            await store.close()
    res = asyncio.run(go())
    if args.action == "status":
        text = (f"{res['indexed']} of {res['recordings']} recordings indexed ({res['passages']} passages, "
                f"{res['stale']} changed since); embeddings: {res['model'] or res['problem']}")
    elif args.action == "build":
        print(file=sys.stderr)
        text = f"indexed {res['indexed']}, unchanged {res['unchanged']}, {res['passages']} passages ({res['model']})"
    elif args.action == "search":
        text = "\n".join(f"{h['score']:.2f}  {h.get('title') or h['name']}  {hms(h['t0'])}\n      {h['text'][:200]}"
                         for h in res) or "nothing close"
    else:
        text = ""
    _out(args, res, text)
    return 0


def repair(argv: List[str]) -> int:
    """pytts repair RECORDING: find its garbled lines; with --fix, clean their audio and hear them again."""
    p = _parser("repair", "Garbled lines of a recording (a path or catalogue number): list them, or repair them.")
    p.add_argument("recording")
    p.add_argument("--fix", action="store_true", help="repair them (each changes only if it reads clearly better)")
    p.add_argument("--lines", help="these lines only (numbers from the list, e.g. 3,7)")
    p.add_argument("--steps", help="denoise,dehum,declip,declick,dereverb,isolate,restore,upscale,level,slow "
                                   "(default: repair_steps)")
    p.add_argument("--tools", action="store_true", help="which tools are here for each step")
    p.add_argument("--backup", action="append", default=[], metavar="FILE",
                   help="another recording of the same moment (another microphone): CleanTake mends from it first")
    args = p.parse_args(argv)
    cfg = _settings(args)
    from . import repair as RP
    if args.tools:
        t = RP.tools(cfg)
        _out(args, t, "\n".join(f"{k:13} {'here: ' + v['path'] if v['path'] else 'not here: ' + v['install']}"
                                 for k, v in t.items() if k != "custom")
             + "".join(f"\n{c['name']:13} custom ({c['step']}): {c['command']}" for c in t["custom"]))
        return 0

    async def go():
        store = await _store(cfg)
        try:
            ref = args.recording
            row = await store._one("SELECT id FROM media WHERE id = ?", (int(ref),)) if ref.isdigit() else \
                await store._one("SELECT id FROM media WHERE path = ?", (str(Path(ref).expanduser().resolve()),))
            if not row:
                raise SystemExit(f"not in the catalogue: {ref}")
            if not args.fix:
                return {"garbled": await RP.garbled(store, row["id"])}
            idxs = [int(x) for x in args.lines.split(",")] if args.lines else None
            steps = (args.steps or cfg.repair_steps or "").split(",")
            return await RP.repair(store, cfg, row["id"], idxs, steps, lambda ev: print(
                f"\r  {ev.get('done')}/{ev.get('total')}", end="", file=sys.stderr, flush=True),
                backups=[str(Path(b).expanduser().resolve()) for b in args.backup])
        finally:
            await store.close()
    res = asyncio.run(go())
    if "garbled" in res:
        text = "\n".join(f"{g['idx']:5}  {hms(g['t0'])}  {g['score']:.2f}  {g['text'][:80]}   ({'; '.join(g['reasons'])})"
                         for g in res["garbled"]) or "no garbled lines"
    else:
        print(file=sys.stderr)
        text = "\n".join(f"{x['idx']:5}  {'kept' if x.get('kept') else 'left':4}  {x.get('before', '')[:50]!r} -> "
                         f"{x.get('after', x.get('error', ''))[:50]!r}" for x in res["lines"]) + \
            f"\n{res['changed']} of {len(res['lines'])} lines repaired ({', '.join(res['steps'])})"
    _out(args, res, text)
    return 0


def node(argv: List[str]) -> int:
    """pytts node id|init|peers|trust|sync: this machine as a node, and the nodes it syncs with."""
    p = _parser("node", "This machine as a node: its id, the nodes it trusts, syncing now. Add nodes in the app (Nodes).")
    p.add_argument("action", choices=["id", "init", "peers", "trust", "forget", "sync"])
    p.add_argument("--name", default="")
    p.add_argument("--port", type=int, default=0)
    p.add_argument("--device", choices=["", "auto", "cuda", "mps", "cpu"], default="")
    p.add_argument("--env", action="append", default=[], metavar="KEY=VALUE", help="environment override (repeat)")
    p.add_argument("--trust-pubkey", default="", help="trust: the other node's key (pytts node id shows it)")
    p.add_argument("--trust-name", default="")
    p.add_argument("--trust-address", default="", help="host:port where it answers")
    p.add_argument("--paths", default="[]", help='JSON [{"there": "/its/path", "here": "/my/path"}]')
    p.add_argument("--peer", default="", help="forget: the node's id")
    args = p.parse_args(argv)
    cfg = _settings(args)
    from . import nodes as N
    from .peer import noise_ready
    if args.action in ("sync", "init", "trust") and noise_ready():
        from .bootstrap import ensure
        ensure(["nodes"])

    async def go():
        store = await _store(cfg, must_exist=False)
        try:
            if args.action == "id":
                i = N.identity()
                return {"id": i.id, "pubkey": i.pubkey, **N.hello_info(cfg)}
            if args.action == "init":
                env = dict(e.split("=", 1) for e in args.env if "=" in e)
                return await N.init_here(cfg, store, args.name or socket_name(), args.port or N.DEFAULT_PORT, args.device,
                                         env, args.trust_pubkey, args.trust_name, args.trust_address, json.loads(args.paths))
            if args.action == "trust":
                pid = await N.add_peer(store, args.trust_pubkey, args.trust_name,
                                       [args.trust_address] if args.trust_address else [],
                                       {"paths": json.loads(args.paths)})
                return {"trusted": pid}
            if args.action == "forget":
                await N.remove_peer(store, args.peer)
                return {"forgot": args.peer}
            if args.action == "sync":
                svc = N.NodeService(cfg, store, log=lambda m: print(m, file=sys.stderr))
                return await svc.sync_all()
            return await N.peers(store)
        finally:
            await store.close()
    res = asyncio.run(go())
    if args.action == "peers":
        text = "\n".join(f"{x['id'][:15]}  {x['name']:20} {x.get('status') or '':8} {', '.join(x['addresses'])}"
                         for x in res) or "no nodes yet: add one in the app (Nodes), or pytts node trust"
    elif args.action in ("id", "init"):
        text = f"{res['id']}\nkey {res['pubkey']}" + (f"\n{res.get('gpu')}" if res.get("gpu") else "")
    else:
        text = json.dumps(res, indent=1)
    _out(args, res, text)
    return 0


def store_cmd(argv: List[str]) -> int:
    """pytts store status|copy|snapshot|snapshots|restore: the default store (archive_store) - recordings copied
    there - and snapshots of the catalogue and its indexes kept there."""
    p = _parser("store", "The default store (archive_store in the settings, or Storage in the app): how many "
                         "recordings are copied there, and copy what's missing now; snapshots of the catalogue and its "
                         "indexes there (taken by the web app every snapshot_minutes when something changed): take "
                         "one now, list them, restore one (on a new machine, or after a disk died).")
    p.add_argument("action", choices=["status", "copy", "snapshot", "snapshots", "restore"])
    p.add_argument("name", nargs="?", default="", help="restore: the snapshot (default: the newest)")
    p.add_argument("--limit", type=int, default=0, help="copy: at most this many recordings (0: all)")
    p.add_argument("--from", dest="source", default="", help="restore / snapshots: another machine's snapshots "
                                                              "(as pytts store snapshots --all names it)")
    p.add_argument("--all", action="store_true", help="snapshots: every machine's")
    p.add_argument("--force", action="store_true", help="restore: over a catalogue that's here (moved aside first)")
    args = p.parse_args(argv)
    cfg = _settings(args)
    if args.action in ("snapshot", "snapshots", "restore"):
        return _snapshots(args, cfg)
    from . import copies as CP

    async def go():
        store = await _store(cfg)
        try:
            if args.action == "copy":
                total = {"copied": 0, "updated": 0, "failed": 0, "errors": []}
                left = args.limit or 10 ** 9
                while left > 0:
                    res = await CP.run(store, cfg, lambda m: print(f"pytts: {m}", file=sys.stderr),
                                       limit=min(100, left))
                    for k in ("copied", "updated", "failed"):
                        total[k] += res.get(k, 0)
                    total["errors"] += res.get("errors", [])
                    done = res.get("copied", 0) + res.get("updated", 0)
                    if not done:
                        break
                    left -= done
                return {**total, **await CP.status(store, cfg)}
            return await CP.status(store, cfg)
        finally:
            await store.close()
    res = asyncio.run(go())
    if not res["store"]:
        text = "no default store: set archive_store (Settings, or Storage in the app), e.g. vault:pytts"
    else:
        text = f"{res['store']}: {res['copied']} of {res['transcribed']} transcribed recordings copied" + (
            f", {res['failing']} failing (last: {res['errors'][0]['name']}: {res['errors'][0]['error']})"
            if res.get("failing") else "")
    _out(args, res, text)
    return 0 if not res.get("failed") else 1


def backup_cmd(argv: List[str]) -> int:
    """pytts backup status|passphrase|add|now|list|check|restore: encrypted backups (the catalogue, settings,
    transcript files, recordings) to an rclone remote or a folder or drive here, and putting one back."""
    import getpass
    from . import backup as BK
    p = _parser("backup", "Encrypted backups: the catalogue and its indexes, your settings, the transcript files and "
                          "the recordings, to an rclone remote or a folder here, each place on its own schedule "
                          "(the web app makes them; Backups in the app). The passphrase locks the key; the recovery "
                          "key, shown once, opens the backups if it's forgotten.")
    p.add_argument("action", nargs="?", default="status",
                   choices=["status", "passphrase", "add", "now", "list", "check", "restore"])
    p.add_argument("place", nargs="?", default="", help="add: where (a folder, or remote:path); now / list / check / "
                                                         "restore: a place's name or id (default: every place / "
                                                         "the first)")
    p.add_argument("--name", default="", help="add: what to call the place")
    p.add_argument("--contents", default=",".join(BK.CONTENTS),
                   help="add: what goes in, of " + ", ".join(BK.CONTENTS) + " (default: all)")
    p.add_argument("--every-hours", type=int, default=0, help="add: a backup every N hours")
    p.add_argument("--daily", default="", metavar="HH:MM", help="add: a backup each day at this time (default 02:30)")
    p.add_argument("--weekly", default="", metavar="DAY@HH:MM", help="add: once a week, e.g. sun@03:00")
    p.add_argument("--manual", action="store_true", help="add: only when you say (pytts backup now)")
    p.add_argument("--keep", default="", metavar="last=7,daily=7,weekly=4,monthly=12",
                   help="add: how many backups are kept")
    p.add_argument("--target", default="", help="list / restore: a place that isn't set up here (another "
                                                 "computer's backups, or this one's after its disk died)")
    p.add_argument("--machine", default="", help="list / restore: whose backups at the place (default: this "
                                                  "computer's; list --target shows them)")
    p.add_argument("--backup", default="", help="restore: which one (default: the newest)")
    p.add_argument("--what", default="", help="restore: of " + ", ".join(BK.CONTENTS) + " (default: all it holds)")
    p.add_argument("--to", default="", help="restore: recordings and transcript files into this folder (their "
                                            "folders as they were) instead of where they were")
    p.add_argument("--overwrite", action="store_true", help="restore: over files that are there")
    p.add_argument("--recovery-key", action="store_true", help="list / restore / passphrase: ask for the recovery "
                                                               "key instead of the passphrase")
    p.add_argument("--full", action="store_true", help="check: fetch and open every piece (else 50 of them)")
    args = p.parse_args(argv)
    cfg = _settings(args)
    say = lambda m: print(f"pytts: {m}", file=sys.stderr)  # noqa: E731
    if BK.ready() and args.action != "status":
        print(f"pytts backup: {BK.ready()}", file=sys.stderr)
        return 1

    def pick() -> List[Dict[str, Any]]:
        ds = BK.destinations()
        if not args.place:
            return ds
        chosen = [d for d in ds if args.place in (d["id"], d["name"])]
        if not chosen:
            raise BK.BackupError(f"no backup place {args.place!r} (pytts backup lists them)")
        return chosen

    def secret(what: str) -> Tuple[str, str]:
        if args.recovery_key:
            return "", getpass.getpass("Recovery key: ")
        return getpass.getpass(f"{what}: "), ""

    try:
        if args.action == "status":
            st = BK.status(cfg)
            lines = [("passphrase set" if st["key"]["set"] else "no passphrase yet: pytts backup passphrase")
                     + (f"; {st['ready']}" if st["ready"] else "")]
            for d in st["destinations"]:
                last = d.get("last") or {}
                when = time.strftime("%Y-%m-%d %H:%M", time.localtime(last["at"])) if last.get("at") else "never"
                nxt = time.strftime("%Y-%m-%d %H:%M", time.localtime(d["next"])) if d.get("next") else "when you say"
                lines.append(f"{d['name']} ({d['id']}): {d['target']}; {', '.join(d['contents'])}; last {when}"
                             + (f" ({last.get('bytes', 0) / 1e6:.1f} MB, {last.get('sent', 0) / 1e6:.1f} MB sent)"
                                if last else "") + f"; next {nxt}"
                             + (f"; failed: {d['error']['error']}" if d.get("error") else ""))
            if st.get("pending"):
                lines.append(f"a restored catalogue is waiting: it goes in place when pytts api starts next")
            _out(args, st, "\n".join(lines))
            return 0
        if args.action == "passphrase":
            have = BK.local()
            old, rec = ("", "") if have is None else secret("Current passphrase")
            new = getpass.getpass("New passphrase: ")
            if new != getpass.getpass("Again: "):
                raise BK.BackupError("the two passphrases differ")
            r = BK.set_passphrase(new, old, rec)
            if r.get("recovery_key"):
                print("Your recovery key (shown this once; keep it somewhere safe, away from this computer):")
                print(f"\n    {r['recovery_key']}\n")
                print("With it, or the passphrase, these backups open on any computer. Without both, nobody can.")
            else:
                print("passphrase changed (each place gets it with its next backup)")
            return 0
        if args.action == "add":
            if not args.place:
                raise BK.BackupError("where: pytts backup add /Volumes/Backup/pytts (or remote:path)")
            sch: Dict[str, Any] = {"kind": "daily"}
            if args.manual:
                sch = {"kind": "manual"}
            elif args.every_hours:
                sch = {"kind": "hours", "hours": args.every_hours}
            elif args.weekly:
                day, _, at = args.weekly.partition("@")
                days = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]
                if day[:3].lower() not in days:
                    raise BK.BackupError("--weekly: a day and a time, like sun@03:00")
                sch = {"kind": "weekly", "day": days.index(day[:3].lower()), "at": at or "03:00"}
            elif args.daily:
                sch = {"kind": "daily", "at": args.daily}
            keep: Dict[str, int] = {}
            for part in filter(None, args.keep.split(",")):
                k, _, v = part.partition("=")
                keep[k.strip()] = int(v)
            dest = BK.clean_destination({"name": args.name, "target": args.place, "schedule": sch, "keep": keep,
                                         "contents": [c.strip() for c in args.contents.split(",")]}, keep_id=False)
            have = BK.local()
            if have is None:
                raise BK.BackupError("set a passphrase first: pytts backup passphrase")
            BK._ensure_place(BK.Target(cfg, dest["target"]), have["doc"], have["key_id"], BK.machine())
            BK.save_destinations(BK.destinations() + [dest])
            _out(args, dest, f"backups go to {dest['target']} ({dest['name']}, {dest['id']}); "
                             f"pytts backup now {dest['id']} makes the first")
            return 0
        if args.action == "now":
            results = []
            for d in pick():
                r = BK.take(cfg, d, say)
                results.append(r)
                print(f"{d['name']}: backup {r['name']}: {r['files']} files, {r['bytes'] / 1e6:.1f} MB, "
                      f"{r['sent'] / 1e6:.1f} MB sent ({r['seconds']} s)"
                      + (f"; {r['pruned']} old ones removed" if r.get("pruned") else ""))
            if not results:
                raise BK.BackupError("no backup places yet: pytts backup add")
            return 0
        if args.action == "check":
            for d in pick():
                r = BK.verify(cfg, d, None if args.full else 50, say)
                print(f"{d['name']}: backup {r['backup']}: {r['pieces']} pieces there, {r['checked']} opened: fine")
            return 0
        if args.action in ("list", "restore"):
            target = args.target or (pick()[0]["target"] if BK.destinations() else "")
            if not target:
                raise BK.BackupError("where: a backup place's name, or --target")
            if args.action == "list" and args.target and not args.machine:
                for m in BK.machines(cfg, target):
                    print(f"{m['machine']} ({m['host']}): {m['count']} backups, newest {m['newest']}")
                return 0
            folder = args.machine or BK.machine()
            try:
                keys = BK.open_place(cfg, target, folder)
            except BK.BackupError:
                pw, rec = secret("Passphrase")
                keys = BK.open_place(cfg, target, folder, pw, rec)
            if args.action == "list":
                for name in BK.snapshots(cfg, target, folder):
                    m = BK.manifest(cfg, target, name, keys, folder)
                    print(f"{name}: {m.get('bytes', 0) / 1e6:.1f} MB, " +
                          ", ".join(f"{n} {k}" for k, n in (m.get("counts") or {}).items() if n))
                return 0
            what = [w.strip() for w in args.what.split(",") if w.strip()] or list(BK.CONTENTS)
            r = BK.restore(cfg, target, keys, args.backup, folder, what, args.to, args.overwrite, say)
            print(f"backup {r['restored']} of {r['machine']}: {r['files']} files put back, {r['skipped']} there already")
            if r["pending"]:
                from . import offsite as O
                db = Path(cfg.db).expanduser() if cfg.db else None
                users = O.in_use(db) if db is not None else []
                if users:
                    print(f"the catalogue and settings go in place when pytts api starts next ({users[0]} has the "
                          "catalogue open: restart it)")
                else:
                    put = BK.apply_pending(cfg, say)
                    print("the catalogue and settings are in place" +
                          (f"; moved aside: {', '.join(put['moved_aside'])}" if put and put.get("moved_aside") else ""))
            return 0
    except BK.BackupError as e:
        print(f"pytts backup: {e}", file=sys.stderr)
        return 1
    return 0


def _snapshots(args, cfg) -> int:
    from . import offsite as O
    from . import storage as ST
    say = lambda m: print(f"pytts: {m}", file=sys.stderr)  # noqa: E731
    try:
        if args.action == "snapshot":
            res = O.take(cfg, say, force=True)
            text = (f"snapshot {res['name']} in {res['place']}: {res['bytes'] / 1e6:.1f} MB, "
                    f"{res['sent'] / 1e6:.1f} MB sent ({res['seconds']} s)"
                    + (f"; {res['pruned']} old one{'s' * (res['pruned'] != 1)} removed" if res.get("pruned") else ""))
        elif args.action == "snapshots":
            where = O.place(cfg)
            rows = (O.everywhere(cfg) if args.all else
                    [{"machine": args.source or O.machine(), **r} for r in
                     O.listing(cfg, f"{where.rstrip('/')}/{args.source}" if args.source else None)])
            res = {"place": where, "machine": O.machine(), "snapshots": rows, "status": O.status(cfg)}
            text = "\n".join(f"{r['machine']}  {r['name'][:-5]}  {(r.get('size') or 0) / 1e3:.0f} kB manifest"
                              for r in rows) or f"no snapshots in {where or '(no place: set archive_store)'}"
        else:
            res = O.restore(cfg, args.name, args.source, args.force, say)
            text = (f"restored {res['machine']}/{res['restored']} ({(res.get('bytes') or 0) / 1e6:.1f} MB) from "
                    f"{res['place']}" + (f"; what was here is in {', '.join(res['moved_aside'])}"
                                         if res["moved_aside"] else ""))
    except (O.OffsiteError, ST.RcloneError) as e:
        print(f"pytts: {e}", file=sys.stderr)
        return 1
    _out(args, res, text)
    return 0


def logs_cmd(argv: List[str]) -> int:
    """pytts logs [NAME] [-n N] [-f] [--level L] [--grep TEXT] [--zip FILE] [--where]"""
    p = _parser("logs", "What pytts wrote to its logs (~/.config/pytts/logs): api, ui, serve, watch, run (each "
                        "transcription run), cli, crash; runs/<name> for one watched run. --zip makes the file to "
                        "send when asking for help (logs + versions + settings, keys and tokens left out). "
                        "Debug logging: --debug on any command, or log_level: debug.")
    p.add_argument("name", nargs="?", default="", help="which log (default: list them; 'all' = every one, newest lines)")
    p.add_argument("-n", "--lines", type=int, default=100, help="the last N entries (default 100)")
    p.add_argument("-f", "--follow", action="store_true", help="keep printing what's added (Ctrl-C stops)")
    p.add_argument("--level", default="", choices=["", "debug", "info", "warning", "error"], help="this level and up")
    p.add_argument("--grep", default="", help="only entries containing this (case ignored)")
    p.add_argument("--zip", default=None, metavar="FILE", help="write everything to send as a zip")
    p.add_argument("--where", action="store_true", help="just print the folder")
    args = p.parse_args(argv)
    cfg = _settings(args)
    from . import logs as L
    where = L.folder(cfg)
    if args.where:
        print(where)
        return 0
    if args.zip:
        data = L.bundle(cfg, S.as_dict(cfg))
        Path(args.zip).expanduser().write_bytes(data)
        print(f"pytts: wrote {args.zip} ({len(data) // 1024} KB): logs, versions, settings (keys and tokens left out)",
              file=sys.stderr)
        return 0
    if not args.name:
        found = L.files(cfg) + [{**f, "name": "runs/" + f["name"]} for f in L.files(cfg, "runs")]
        if args.json:
            print(json.dumps({"folder": str(where), "files": found}))
        else:
            print(f"{where}  (level {L.level_name(L.wanted_level(cfg))}; pytts logs NAME to read one)")
            for f in found:
                print(f"  {f['name']:34s} {f['size'] // 1024:7d} KB  {time.strftime('%Y-%m-%d %H:%M', time.localtime(f['modified']))}")
        return 0
    names = [f["name"] for f in L.files(cfg) if f["name"].endswith(".log")] if args.name == "all" else [args.name]

    def show(seen: Dict[str, int]) -> None:
        for n in names:
            sub, _, base = n.rpartition("/")
            got = L.read(base, args.lines, args.level, args.grep, cfg, sub)
            fresh = got["entries"][seen.get(n, 0):] if seen else got["entries"]
            seen[n] = len(got["entries"])
            for e in fresh:
                print((f"[{n}] " if len(names) > 1 else "") + e["text"])
    seen: Dict[str, int] = {}
    show(seen)
    if args.follow:
        sizes = {n: -1 for n in names}
        try:
            while True:
                time.sleep(1.0)
                for n in names:
                    sub, _, base = n.rpartition("/")
                    pth = L.folder(cfg) / sub / (base if base.endswith(".log") else base + ".log")
                    size = pth.stat().st_size if pth.is_file() else 0
                    if size != sizes[n]:
                        sizes[n] = size
                        got = L.read(base, 5000, args.level, args.grep, cfg, sub)
                        last = seen.get(n, 0)
                        if len(got["entries"]) < last:  # rotated
                            last = 0
                        for e in got["entries"][last:]:
                            print((f"[{n}] " if len(names) > 1 else "") + e["text"], flush=True)
                        seen[n] = len(got["entries"])
        except KeyboardInterrupt:
            return 0
    return 0


def graph(argv: List[str]) -> int:
    """pytts graph status|build|refine|link|groups|pairs|ask|show|export|dbpedia-import: the knowledge graph."""
    p = _parser("graph", "The knowledge graph: who talks with whom, what they mention, linked to DBpedia; "
                         "refined with AI for the recordings you choose; asked questions.")
    p.add_argument("action", choices=["status", "build", "refine", "link", "groups", "pairs", "ask", "show", "export",
                                      "dbpedia-import"])
    p.add_argument("args", nargs="*", help="recording numbers (build, refine), a question (ask), a name (show), "
                                           "files (dbpedia-import: labels [types])")
    p.add_argument("--all", action="store_true", help="build: every recording")
    p.add_argument("--force", action="store_true", help="build: again even when nothing changed")
    p.add_argument("--collection", help="refine / ask / export: a collection (name or number)")
    p.add_argument("--mode", default="auto", help="ask: auto | passages | local | global | drift")
    p.add_argument("--format", default="json", help="export: json | graphml")
    p.add_argument("-o", "--output", help="export: write here")
    p.add_argument("--find", action="store_true", help="pairs: look for more first")
    args = p.parse_args(argv)
    cfg = _settings(args)
    from . import graph as G
    from . import stopwords as SW
    from .dbpedia import DBpedia
    SW.configure(cfg)

    def client():
        from .llm import Client
        c = Client.from_settings(cfg)
        if c.problem():
            raise SystemExit(f"this needs an AI provider: {c.problem()}")
        return c

    def note(ev):
        if ev.get("type") in ("progress", "file"):
            print(f"\r  {ev.get('done', '')}/{ev.get('total', '')}", end="", file=sys.stderr, flush=True)

    async def go():
        store = await _store(cfg)
        dbp = DBpedia(cfg) if args.action in ("build", "refine", "link", "status", "dbpedia-import") else None
        try:
            ids = [int(x) for x in args.args if x.isdigit()]
            if args.action == "status":
                return await G.status(store, dbp)
            if args.action == "build":
                if args.all:
                    await store.db.execute("UPDATE kg_files SET dirty = 1")
                    await store.db.commit()
                    total: Dict[str, int] = {}
                    while True:
                        r = await G.catch_up(store, cfg, dbp, limit=200, force=args.force)
                        for k, v in r.items():
                            if isinstance(v, int) and not isinstance(v, bool):
                                total[k] = total.get(k, 0) + v
                        if r["built"] + r["unchanged"] + r["failed"] < 200:
                            return total
                return await G.catch_up(store, cfg, dbp, ids=ids or None, force=args.force, progress=note)
            if args.action == "refine":
                if args.collection:
                    ids = await G.scope_media(store, "collection", args.collection) or []
                if not ids:
                    raise SystemExit("pytts graph refine: which recordings? (numbers, or --collection)")
                from . import graph_llm as GL
                return await GL.refine(store, cfg, client(), ids, note, dbp)
            if args.action == "link":
                return {"linked": await G.link_pending(store, dbp, None, await G.context(store, dbp), limit=1000)}
            if args.action == "groups":
                from . import graph_groups as GG
                await GG.build(store)
                return await GG.listing(store, 0)
            if args.action == "pairs":
                if args.find:
                    await G.find_pairs(store)
                return await G.pairs(store)
            if args.action == "ask":
                q = " ".join(a for a in args.args).strip()
                if not q:
                    raise SystemExit("pytts graph ask: the question")
                from . import graph_ask as GA
                return await GA.ask(store, cfg, client(), q, args.mode, "collection" if args.collection else "all",
                                    args.collection)
            if args.action == "show":
                hits = await G.search(store, " ".join(args.args), 1)
                if not hits:
                    raise SystemExit("nothing in the graph is called that")
                return await G.entity(store, hits[0]["id"], 50)
            if args.action == "export":
                g = await G.view(store, "collection" if args.collection else "all", args.collection, min_links=1,
                                 limit=10 ** 9)
                text = G.graphml(g) if args.format == "graphml" else json.dumps(g, ensure_ascii=False, indent=1)
                if args.output:
                    Path(args.output).write_text(text, encoding="utf-8")
                    return {"written": args.output, "nodes": len(g["nodes"]), "edges": len(g["edges"])}
                print(text)
                return None
            if args.action == "dbpedia-import":
                if not args.args:
                    raise SystemExit("pytts graph dbpedia-import LABELS.ttl[.bz2] [TYPES.ttl[.bz2]]")
                n = await asyncio.to_thread(dbp.import_labels, args.args[0], args.args[1] if len(args.args) > 1 else None,
                                            lambda k: print(f"\r  {k:,} labels", end="", file=sys.stderr, flush=True))
                return {"labels": n, "cache": dbp.path}
        finally:
            if dbp is not None:
                dbp.close()
            await store.close()
    res = asyncio.run(go())
    if res is None:
        return 0
    _out(args, res, json.dumps(res, ensure_ascii=False, indent=1, default=str))
    return 0


def db_cmd(argv: List[str]) -> int:
    """pytts db check [--thorough] | pytts db repair [--salvage] [--force]"""
    p = _parser("db", "The catalogue's health. check: the file read through and each search index checked against "
                      "what it indexes. repair: the search indexes built again from the transcripts (nothing is lost; "
                      "pytts may be running). repair --salvage: when the file itself is damaged, everything readable "
                      "copied into a new catalogue that takes its place, the damaged one kept aside (stop pytts first).")
    p.add_argument("action", choices=["check", "repair"])
    p.add_argument("--thorough", action="store_true", help="check: integrity_check, slower than quick_check")
    p.add_argument("--salvage", action="store_true", help="repair: copy what can be read into a new catalogue")
    p.add_argument("--force", action="store_true", help="salvage though a pytts process has the catalogue open")
    args = p.parse_args(argv)
    cfg = _settings(args)
    from . import dbcare as DC
    if not cfg.db:
        raise SystemExit("pytts: no catalogue (db) is set")
    db = Path(cfg.db).expanduser()
    if args.action == "check":
        res = DC.check(db, args.thorough)
        res["side"] = DC.check_side(db)
        lines = [f"{db} ({res['bytes'] / 1e6:.1f} MB)",
                 "the file: " + ("sound" if res["file"] == "ok" else "DAMAGED: " + "; ".join(map(str, res["file"]))[:600])]
        lines += [f"{n}: " + ("sound" if v == "ok" else f"DAMAGED: {v}") for n, v in res["indexes"].items()]
        for side in res["side"]:
            lines.append(f"{side['what']}: " + ("sound" if side["ok"] else
                         f"DAMAGED ({side['problem']}): stop pytts and delete {side['path']}; pytts makes it again"))
        if res.get("place"):
            lines.append("warning: " + res["place"])
        if not res["ok"]:
            lines.append("to mend it: pytts db repair" if res.get("only_indexes") else
                         "to mend it: stop pytts, then pytts db repair --salvage")
        _out(args, res, "\n".join(lines))
        return 0 if res["ok"] and all(x["ok"] for x in res["side"]) else 1
    try:
        if args.salvage:
            res = DC.salvage(db, args.force, log=lambda m: print(m, file=sys.stderr))
            text = (f"mended ({res['how']}): the damaged catalogue is kept as {res['damaged_kept_as']}"
                    + (f"; {res['lost']} unreadable rows left behind" if res.get("lost") else ""))
        else:
            done = DC.rebuild_indexes(db, log=lambda m: print(m, file=sys.stderr))
            after = DC.check(db)
            res = {"rebuilt": done, "after": after}
            text = "the search indexes are rebuilt" + ("" if after["ok"] else (
                "; the file itself is still damaged: stop pytts, then pytts db repair --salvage" if after["file"] != "ok"
                else f"; still: {after['indexes']}"))
    except RuntimeError as e:
        raise SystemExit(f"pytts: {e}") from None
    _out(args, res, text)
    return 0


def socket_name() -> str:
    import socket
    return socket.gethostname()


HANDLERS = {"backup": backup_cmd, "db": db_cmd, "graph": graph, "node": node, "store": store_cmd, "logs": logs_cmd, "rag": rag, "repair": repair, "search": search, "voice": voice, "voices": voices, "listen": listen, "speakers": speakers, "name": name,
            "show": show, "extract": extract, "restore": restore, "stats": stats, "config": config, "doctor": doctor,
            "setup": setup, "install": install}


def dispatch(cmd: str, argv: List[str]) -> int:
    if cmd in HANDLERS:
        return HANDLERS[cmd](argv)
    from . import manage
    return manage.HANDLERS[cmd](argv)
