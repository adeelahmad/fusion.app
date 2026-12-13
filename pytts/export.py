"""Exports: one recording's transcript as text, subtitles, dialog, Markdown, JSON or PDF, its audio as the
original file or WAV, its AI notes; and bundles of many recordings as one zip (a folder each, plus an
index.md and index.csv). Speaker names come from the catalogue as they are now."""

import asyncio
import csv
import io
import json
import re
import shutil
import subprocess
import time
import zipfile
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

from . import text as T

TEXT_FORMATS = ("txt", "srt", "vtt", "dialog", "md", "json", "pdf", "notes", "iiif")
AUDIO_FORMATS = ("wav", "audio")
FORMATS = TEXT_FORMATS + AUDIO_FORMATS
TYPES = {"txt": "text/plain", "srt": "application/x-subrip", "vtt": "text/vtt", "dialog": "text/plain",
         "md": "text/markdown", "json": "application/json", "pdf": "application/pdf", "notes": "text/markdown",
         "wav": "audio/wav", "zip": "application/zip", "iiif": "application/ld+json"}
EXT = {"txt": ".txt", "srt": ".srt", "vtt": ".vtt", "dialog": ".dialog.txt", "md": ".md", "json": ".json",
       "pdf": ".pdf", "notes": ".notes.md", "wav": ".wav", "iiif": ".iiif.json"}
FONT_CANDIDATES = (
    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf", "/Library/Fonts/Arial Unicode.ttf",
    "/System/Library/Fonts/Supplemental/Arial.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf", "/usr/share/fonts/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf", "C:\\Windows\\Fonts\\arial.ttf",
    "C:\\Windows\\Fonts\\segoeui.ttf")


def safe_name(name: str, limit: int = 120) -> str:
    n = re.sub(r'[\\/:*?"<>|\x00-\x1f]+', " ", str(name or "")).strip(" .") or "recording"
    return n[:limit]


async def record(store, media_id: int) -> Dict[str, Any]:
    """Everything an export needs about one recording, names as the catalogue has them now."""
    m = await store._one("SELECT m.*, r.kind, r.language, r.model, r.edited, r.updated AS processed FROM media m "
                         "LEFT JOIN results r ON r.media_id = m.id WHERE m.id = ?", (media_id,))
    if not m:
        raise LookupError(f"no recording #{media_id}")
    segs = await store._all(
        "SELECT s.idx, s.t0, s.t1, s.speaker, COALESCE(v.name, s.speaker) AS who, s.language, s.text, s.translation "
        "FROM segments s LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker "
        "LEFT JOIN voices v ON v.id = sp.voice_id WHERE s.media_id = ? AND s.text != '' ORDER BY s.idx", (media_id,))
    speakers = await store._all(
        "SELECT sp.label, COALESCE(v.name, sp.label) AS name, sp.seconds, sp.turns FROM speakers sp "
        "LEFT JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ? ORDER BY sp.seconds DESC", (media_id,))
    notes = await store._all("SELECT title, content, created, model FROM ai_docs WHERE media_id = ? "
                             "ORDER BY created DESC", (media_id,))
    cols = await store._all("SELECT c.name FROM collection_members cm JOIN collections c ON c.id = cm.collection_id "
                            "WHERE cm.media_id = ? ORDER BY c.name", (media_id,))
    from .metadata import notes as line_notes, shown, values
    fields = [{"name": f["name"], "label": f["label"] or f["name"], "value": f["value"],
               "text": shown(f["type"], json.dumps(f["value"], ensure_ascii=False))}
              for f in await values(store, media_id) if f["value"] is not None]
    return {"media": m, "segments": segs, "speakers": speakers, "notes": notes,
            "collections": [c["name"] for c in cols], "fields": fields, "line_notes": await line_notes(store, media_id)}


def _date(ts: Optional[float]) -> str:
    return time.strftime("%Y-%m-%d %H:%M", time.localtime(ts)) if ts else ""


def _vtt_time(t: Optional[float]) -> str:
    return T.hms(t or 0, ms=True).replace(",", ".")


def render(rec: Dict[str, Any], fmt: str) -> str:
    """A text format for one recording."""
    m, segs = rec["media"], rec["segments"]
    plain = [(s["t0"], s["t1"], s["text"]) for s in segs]
    if fmt == "txt":
        return "\n".join(s["text"] for s in segs) + ("\n" if segs else "")
    if fmt == "srt":
        return T.to_srt(plain)
    if fmt == "vtt":
        out = ["WEBVTT", ""]
        for s in segs:
            who = f"<v {s['who']}>" if s["who"] else ""
            out += [f"{_vtt_time(s['t0'])} --> {_vtt_time(s['t1'] if s['t1'] is not None else (s['t0'] or 0) + 2)}",
                    who + s["text"], ""]
        return "\n".join(out)
    if fmt == "dialog":
        return "".join(f"[{T.hms(s['t0'])}] {s['who'] or '?'}: {s['text']}\n" for s in segs)
    if fmt == "json":
        return json.dumps({"file": m["path"], "name": m["name"], "title": m.get("title"), "date": _date(m.get("dated")),
                           "duration": m.get("duration"), "language": m.get("language"),
                           "description": m.get("description"), "notes": m.get("notes"),
                           "fields": {f["name"]: f["value"] for f in rec.get("fields") or []},
                           "line_notes": [{"line": n["idx"], "at": n["t"], "text": n["text"]} for n in rec.get("line_notes") or []],
                           "speakers": rec["speakers"], "collections": rec["collections"],
                           "segments": [{"i": s["idx"], "start": s["t0"], "end": s["t1"], "speaker": s["who"],
                                         "label": s["speaker"], "text": s["text"], "translation": s["translation"]}
                                        for s in segs]}, ensure_ascii=False, indent=1) + "\n"
    if fmt == "notes":
        return "\n\n---\n\n".join(f"# {n['title']}\n\n_{_date(n['created'])}{', ' + n['model'] if n['model'] else ''}_"
                                  f"\n\n{n['content']}" for n in rec["notes"]) + "\n"
    if fmt == "md":
        facts = [x for x in (_date(m.get("dated")), T.hms(m.get("duration")) if m.get("duration") else "",
                             m.get("language") or "", ", ".join(s["name"] for s in rec["speakers"][:8])) if x]
        out = [f"# {m.get('title') or m['name']}", "", " | ".join(facts), ""]
        if rec["collections"]:
            out += [f"Collections: {', '.join(rec['collections'])}", ""]
        if m.get("description"):
            out += [m["description"], ""]
        if rec.get("fields"):
            out += [f"- **{f['label']}**: {f['text']}" for f in rec["fields"]] + [""]
        if m.get("notes"):
            out += ["## Notes", "", m["notes"], ""]
        if rec.get("line_notes"):
            out += ["## Notes on lines", ""] + [f"- [{T.hms(n['t'])}] {n['text']}" if n.get("t") is not None
                                                  else f"- {n['text']}" for n in rec["line_notes"]] + [""]
        last = None
        for s in segs:
            who = s["who"] or ""
            if who != last:
                out += ["", f"**{who or 'Unknown'}** [{T.hms(s['t0'])}]"]
                last = who
            out.append(s["text"] + (f"  \n_{s['translation']}_" if s["translation"] else "") + "  ")
        if rec["notes"]:
            out += ["", "---", "", "## AI notes", ""]
            for n in rec["notes"]:
                out += [f"### {n['title']}", "", n["content"], ""]
        return "\n".join(out).strip() + "\n"
    raise ValueError(f"unknown format {fmt!r}: {', '.join(FORMATS)}")


def find_font(setting: str = "") -> Optional[str]:
    for p in ([setting] if setting else []) + list(FONT_CANDIDATES):
        if p and Path(p).expanduser().is_file():
            return str(Path(p).expanduser())
    return None


def render_pdf(rec: Dict[str, Any], font_path: Optional[str] = None) -> bytes:
    """The transcript as a PDF: title, facts, then each line with its time, speaker and translation."""
    from fpdf import FPDF
    m, segs = rec["media"], rec["segments"]
    pdf = FPDF(format="A4")
    pdf.set_margins(18, 16, 18)
    pdf.set_auto_page_break(True, 16)
    family = "Helvetica"
    if font_path:
        try:
            pdf.add_font("Body", "", font_path)
            pdf.add_font("Body", "B", font_path)
            pdf.add_font("Body", "I", font_path)
            family = "Body"
        except Exception:
            family = "Helvetica"

    def txt(s: str) -> str:
        if family != "Helvetica":
            return s
        return (s.replace("\u2019", "'").replace("\u2018", "'").replace("\u201c", '"').replace("\u201d", '"')
                .replace("\u2014", "-").replace("\u2013", "-").replace("\u2026", "...")
                .encode("latin-1", "replace").decode("latin-1"))
    pdf.set_title(txt(m["name"]))
    pdf.set_creator("pytts")
    pdf.add_page()
    pdf.set_font(family, "B", 16)
    pdf.multi_cell(0, 8, txt(m["name"]), new_x="LMARGIN", new_y="NEXT")
    pdf.set_font(family, "", 9.5)
    pdf.set_text_color(90, 101, 106)
    facts = [x for x in (_date(m.get("dated")), T.hms(m.get("duration")) if m.get("duration") else "",
                         m.get("language") or "", ", ".join(s["name"] for s in rec["speakers"][:8])) if x]
    pdf.multi_cell(0, 5, txt("   ".join(facts)), new_x="LMARGIN", new_y="NEXT")
    pdf.ln(3)
    for s in segs:
        if pdf.will_page_break(6.2):  # a line's time, name and first words go onto the next page together
            pdf.add_page()
        y = pdf.get_y()
        pdf.set_font(family, "", 8.5)
        pdf.set_text_color(138, 149, 153)
        pdf.set_xy(18, y + 0.6)
        pdf.cell(17, 5, T.hms(s["t0"]))
        pdf.set_font(family, "B", 8.5)
        pdf.set_text_color(26, 33, 36)
        pdf.set_xy(35, y + 0.6)
        pdf.cell(30, 5, txt((s["who"] or "")[:22]))
        pdf.set_xy(66, y)
        pdf.set_font(family, "", 10.5)
        pdf.multi_cell(0, 5.6, txt(s["text"]), new_x="LMARGIN", new_y="NEXT")
        if s["translation"]:
            pdf.set_x(66)
            pdf.set_font(family, "I", 9.5)
            pdf.set_text_color(90, 101, 106)
            pdf.multi_cell(0, 5, txt(s["translation"]), new_x="LMARGIN", new_y="NEXT")
            pdf.set_text_color(26, 33, 36)
        pdf.ln(1.2)
    if rec["notes"]:
        pdf.add_page()
        for n in rec["notes"]:
            pdf.set_font(family, "B", 13)
            pdf.multi_cell(0, 7, txt(n["title"]), new_x="LMARGIN", new_y="NEXT")
            pdf.set_font(family, "", 10.5)
            plain = re.sub(r"\[#(\d+)(?:\s*@\s*([\d:]+))?\]", lambda x: f"[{x.group(2) or '#' + x.group(1)}]",
                           re.sub(r"^#+\s*", "", n["content"] or "", flags=re.M))
            pdf.multi_cell(0, 5.6, txt(plain.replace("**", "")), new_x="LMARGIN", new_y="NEXT")
            pdf.ln(4)
    return bytes(pdf.output())


def ffmpeg() -> str:
    from . import audio as A
    return A.need_ffmpeg()


def to_wav(src: str, dest: Path) -> Path:
    """The recording as 16-bit WAV at its own sample rate (video dropped)."""
    r = subprocess.run([ffmpeg(), "-nostdin", "-hide_banner", "-y", "-v", "error", "-i", src, "-vn", "-c:a", "pcm_s16le",
                        str(dest)], capture_output=True, text=True)
    if r.returncode != 0 or not dest.is_file():
        raise RuntimeError(f"couldn't convert {Path(src).name} to WAV: {(r.stderr or '').strip()[-300:]}")
    return dest


async def one(store, media_id: int, fmt: str, tmp: Path, font: str = "") -> Tuple[str, Path]:
    """One recording in one format -> (download name, file)."""
    rec = await record(store, media_id)
    stem = safe_name(Path(rec["media"]["name"]).stem)
    if fmt == "audio":
        src = Path(rec["media"]["path"])
        if not src.is_file():
            raise LookupError(f"{rec['media']['name']} isn't there any more")
        return src.name, src
    if fmt == "wav":
        dest = tmp / f"{stem}.wav"
        await asyncio.to_thread(to_wav, rec["media"]["path"], dest)
        return dest.name, dest
    if fmt == "pdf":
        from .bootstrap import ensure
        problem = ensure(["pdf"]).get("pdf")
        if problem:
            raise RuntimeError(f"PDF needs fpdf2: {problem}")
        data = await asyncio.to_thread(render_pdf, rec, find_font(font))
        dest = tmp / f"{stem}.pdf"
        dest.write_bytes(data)
        return dest.name, dest
    dest = tmp / f"{stem}{EXT[fmt]}"
    dest.write_text(render(rec, fmt), encoding="utf-8")
    return dest.name, dest


async def bundle(store, ids: Sequence[int], formats: Sequence[str], dest: Path, audio: str = "none",
                 font: str = "", progress: Optional[Callable[[Dict[str, Any]], None]] = None,
                 title: str = "pytts export", base: str = "http://127.0.0.1:8765",
                 collection: Any = None) -> Dict[str, Any]:
    """Many recordings in one zip: a folder each with the chosen formats (+ audio), an index.md and index.csv."""
    formats = [f for f in dict.fromkeys(formats) if f in TEXT_FORMATS]
    if audio not in ("none", "original", "wav"):
        raise ValueError("audio: none, original or wav")
    if not ids:
        raise ValueError("nothing selected")
    if "pdf" in formats:
        from .bootstrap import ensure
        problem = ensure(["pdf"]).get("pdf")
        if problem:
            raise RuntimeError(f"PDF needs fpdf2: {problem}")
    font_path = find_font(font)
    root = safe_name(f"{title} {time.strftime('%Y-%m-%d %H%M')}")
    rows: List[Dict[str, Any]] = []
    problems: List[str] = []
    dest.parent.mkdir(parents=True, exist_ok=True)
    import tempfile
    with tempfile.TemporaryDirectory(prefix="pytts_export_") as t, zipfile.ZipFile(dest, "w", zipfile.ZIP_DEFLATED) as z:
        tmp = Path(t)
        for n, mid in enumerate(ids, 1):
            try:
                rec = await record(store, mid)
            except LookupError as e:
                problems.append(str(e))
                continue
            m = rec["media"]
            stem = safe_name(Path(m["name"]).stem, 90)
            folder = f"{root}/{n:04d} {stem}"
            files = []
            for fmt in formats:
                try:
                    if fmt == "pdf":
                        data: Any = await asyncio.to_thread(render_pdf, rec, font_path)
                    elif fmt == "iiif":
                        from .iiif import manifest
                        data = json.dumps(await manifest(store, mid, base), ensure_ascii=False, indent=1).encode("utf-8")
                    else:
                        if fmt == "notes" and not rec["notes"]:
                            continue
                        data = render(rec, fmt).encode("utf-8")
                    name = f"{stem}{EXT[fmt]}"
                    z.writestr(f"{folder}/{name}", data)
                    files.append(name)
                except Exception as e:  # one bad file mustn't sink the bundle
                    problems.append(f"{m['name']} ({fmt}): {e}")
            src = Path(m["path"])
            if audio != "none":
                if not src.is_file():
                    problems.append(f"{m['name']}: the audio isn't there any more")
                elif audio == "original":
                    await asyncio.to_thread(z.write, src, f"{folder}/{src.name}")
                    files.append(src.name)
                else:
                    try:
                        wav = await asyncio.to_thread(to_wav, str(src), tmp / f"{n}.wav")
                        await asyncio.to_thread(z.write, wav, f"{folder}/{stem}.wav")
                        files.append(f"{stem}.wav")
                        wav.unlink()
                    except RuntimeError as e:
                        problems.append(str(e))
            rows.append({"n": n, "id": mid, "name": m["name"], "date": _date(m.get("dated")),
                         "duration": T.hms(m.get("duration")) if m.get("duration") else "",
                         "language": m.get("language") or "", "speakers": ", ".join(s["name"] for s in rec["speakers"]),
                         "collections": ", ".join(rec["collections"]), "folder": folder.split("/", 1)[1],
                         "files": files, "path": m["path"]})
            if progress:
                progress({"type": "progress", "done": n, "total": len(ids), "name": m["name"]})
        md = [f"# {title}", "", f"{len(rows)} recordings, exported {time.strftime('%Y-%m-%d %H:%M')} by pytts.", "",
              "| # | Recording | Date | Length | Speakers | Files |", "|---|---|---|---|---|---|"]
        for r in rows:
            links = ", ".join(f"[{f}](<{r['folder']}/{f}>)" for f in r["files"])
            md.append(f"| {r['n']} | {r['name']} | {r['date']} | {r['duration']} | {r['speakers']} | {links} |")
        if problems:
            md += ["", "## Not exported", ""] + [f"- {p}" for p in problems]
        z.writestr(f"{root}/index.md", "\n".join(md) + "\n")
        buf = io.StringIO()
        w = csv.writer(buf)
        w.writerow(["n", "id", "name", "date", "duration", "language", "speakers", "collections", "folder", "path"])
        for r in rows:
            w.writerow([r[k] for k in ("n", "id", "name", "date", "duration", "language", "speakers", "collections",
                                       "folder", "path")])
        z.writestr(f"{root}/index.csv", buf.getvalue())
        if "iiif" in formats and collection is not None:
            try:
                from .iiif import collection as iiif_collection
                z.writestr(f"{root}/collection.iiif.json",
                           json.dumps(await iiif_collection(store, collection, base), ensure_ascii=False, indent=1))
            except LookupError as e:
                problems.append(str(e))
    return {"file": str(dest), "recordings": len(rows), "problems": problems, "bytes": dest.stat().st_size}


def cleanup(folder: Path, older_than: float = 6 * 3600) -> None:
    """Old export zips go after a while."""
    if not folder.is_dir():
        return
    now = time.time()
    for p in folder.glob("*.zip"):
        try:
            if now - p.stat().st_mtime > older_than:
                p.unlink()
        except OSError:
            pass


def _unused() -> None:  # keep linters quiet about shutil when ffmpeg is the only converter
    shutil.which("ffmpeg")
