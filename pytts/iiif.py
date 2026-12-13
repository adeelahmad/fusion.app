"""IIIF Presentation API 3.0 for the archive.

A recording is a Manifest: one Canvas with the recording's duration, painted by the audio (a Sound, or a Video
when it has pictures); the transcript lines as supplementing annotations (TextualBody, language-tagged, each
targeting its time fragment #t=start,end), the translation likewise in English, captions as WebVTT, your notes
as commenting annotations; the speakers as Ranges (navigable "who speaks when"); its metadata - recorded date,
length, language, speakers, collections, your title, description and every field you added - as label/value
pairs; downloads (text, subtitles, PDF, JSON) as renderings. A collection is a IIIF Collection of manifests.

Every id is an http(s) URI under `base` (the address the app is opened at, or iiif_base in config). The media
itself sits behind the access token, like everything else in pytts."""

import datetime as _dt
import json
from typing import Any, Dict, List, Optional

CONTEXT = "http://iiif.io/api/presentation/3/context.json"
MIME = {"mp3": "audio/mpeg", "m4a": "audio/mp4", "m4b": "audio/mp4", "aac": "audio/aac", "wav": "audio/wav",
        "flac": "audio/flac", "ogg": "audio/ogg", "oga": "audio/ogg", "opus": "audio/ogg", "webm": "video/webm",
        "mp4": "video/mp4", "m4v": "video/mp4", "mov": "video/quicktime", "amr": "audio/amr", "wma": "audio/x-ms-wma"}
LANG = {"roman-urdu": "ur-Latn", "urdu": "ur", "english": "en", "en": "en", "mixed": "und"}


def _lm(value: Any, lang: str = "none") -> Dict[str, List[str]]:
    """A IIIF language map."""
    if isinstance(value, list):
        return {lang: [str(v) for v in value]}
    return {lang: [str(value)]}


def _pair(label: str, value: Any, lang: str = "none") -> Optional[Dict[str, Any]]:
    if value is None or value == "" or value == []:
        return None
    return {"label": _lm(label, "en"), "value": _lm(value, lang)}


def _hms(t: Optional[float]) -> str:
    if t is None:
        return ""
    s = int(round(t))
    return f"{s // 3600:02d}:{s % 3600 // 60:02d}:{s % 60:02d}"


def _iso(epoch: Optional[float]) -> Optional[str]:
    if not epoch:
        return None
    return _dt.datetime.fromtimestamp(epoch, _dt.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")


def _frag(t0: Optional[float], t1: Optional[float], duration: float) -> str:
    a = max(0.0, float(t0 or 0.0))
    b = min(float(duration or a + 0.01), float(t1 if t1 is not None else a + 0.01))
    return f"t={a:.2f},{max(b, a + 0.01):.2f}"


HIGHLIGHT_CSS = {"yellow": "#ffe066", "green": "#a8e6a1", "blue": "#a5d8ff", "pink": "#ffc9de", "purple": "#d0bfff"}


def _highlights(doc: Dict[str, Any], me: str, canvas: str, duration: float) -> List[Dict[str, Any]]:
    """Highlights as W3C annotations: motivation highlighting (and commenting when they have comments, each comment a
    TextualBody with purpose commenting), aimed at the canvas over the highlight's time (a media fragment) and at the
    exact text in the transcript lines (TextQuoteSelector + TextPositionSelector on each line's text body), coloured by
    a CSS class from the annotation's stylesheet."""
    from .metadata import AROUND
    lines = {s["idx"]: s for s in doc.get("segments") or []}
    out = []
    for h in doc.get("highlights") or []:
        t0 = float(h.get("t0") or 0.0)
        t1 = float(h.get("t1") if h.get("t1") is not None else t0)
        if t1 <= t0:
            t1 = t0 + 1.0
        color = h.get("color") or "yellow"
        targets: List[Dict[str, Any]] = [{
            "type": "SpecificResource", "source": {"id": canvas, "type": "Canvas", "partOf": [{"id": me, "type": "Manifest"}]},
            "selector": {"type": "FragmentSelector", "conformsTo": "http://www.w3.org/TR/media-frags/",
                         "value": _frag(t0, t1, duration)},
            "styleClass": f"pytts-{color}"}]
        if not h.get("stale"):
            for idx in range(h["idx0"], h["idx1"] + 1):
                text = (lines.get(idx) or {}).get("text") or ""
                a = h["off0"] if idx == h["idx0"] else 0
                b = h["off1"] if idx == h["idx1"] else len(text)
                if not text.strip() or b <= a:
                    continue
                targets.append({"type": "SpecificResource", "source": f"{me}/annotation/line/{idx}/text",
                                "selector": [{"type": "TextQuoteSelector", "exact": text[a:b],
                                              "prefix": text[max(0, a - AROUND):a], "suffix": text[b:b + AROUND]},
                                             {"type": "TextPositionSelector", "start": a, "end": b}],
                                "styleClass": f"pytts-{color}"})
        ann: Dict[str, Any] = {
            "id": f"{me}/annotation/highlight/{h['id']}", "type": "Annotation",
            "motivation": ["highlighting", "commenting"] if h.get("notes") else "highlighting",
            "label": _lm(h["quote"] if len(h["quote"]) <= 120 else h["quote"][:119] + "\u2026"),
            "stylesheet": {"type": "CssStylesheet",
                           "value": f".pytts-{color} {{ background-color: {HIGHLIGHT_CSS.get(color, '#ffe066')}; }}"},
            "target": targets if len(targets) > 1 else targets[0],
        }
        if h.get("created"):
            ann["created"] = _iso(h["created"])
        if h.get("updated"):
            ann["modified"] = _iso(h["updated"])
        if h.get("notes"):
            ann["body"] = [{"type": "TextualBody", "purpose": "commenting", "value": n["text"], "format": "text/plain",
                            **({"created": _iso(n["created"])} if n.get("created") else {})} for n in h["notes"]]
        out.append(ann)
    return out


async def manifest(store, media_id: int, base: str, public: bool = False) -> Dict[str, Any]:
    """The recording as a IIIF Presentation 3 manifest. public: the published form (its own addresses, no sign-in;
    only the parts the access settings open: media, text, index)."""
    from . import catalog as C
    from . import detail as D
    from .metadata import shown
    doc = await C.file_doc(store, media_id)
    if not doc:
        raise LookupError("no such recording")
    base = base.rstrip("/")
    m = doc["media"]
    desc_all = await D.description(store, media_id)
    desc = desc_all["description"]
    opened = desc.get("open") or {}
    if public and desc_all["access"] != "public":
        raise LookupError("no such recording")  # not published: as if it weren't there
    show_text = not public or opened.get("text", True)
    show_index = not public or opened.get("index", True)
    show_media = not public or opened.get("media", True)
    me = f"{base}/iiif/{media_id}/manifest" if public else f"{base}/api/files/{media_id}/iiif"
    if public and not show_text:
        doc["segments"] = []
        doc["notes"] = []
        doc["highlights"] = []
    canvas = f"{me}/canvas/1"
    duration = float(m.get("duration") or 0.0) or max([s["t1"] or 0 for s in doc["segments"]] + [1.0])
    stem = m["name"].rsplit(".", 1)[0]
    title = m.get("title") or stem
    lang = LANG.get((m.get("language") or "").lower(), "und")
    names = {s["label"]: (s.get("voice") or s["label"]) for s in doc["speakers"]}
    meta: List[Optional[Dict[str, Any]]] = [
        _pair("Title", m.get("title")),
        _pair("Recorded", _iso(m.get("dated"))),
        _pair("Length", _hms(m.get("duration"))),
        _pair("Language", m.get("language")),
        _pair("Speakers", sorted({n for n in names.values() if n})),
        _pair("Collections", [c["name"] for c in doc.get("collections") or []]),
        _pair("File", m["name"]),
        _pair("Format", (m.get("format_name") or m.get("ext") or "")),
        _pair("Description", m.get("description")),
        _pair("Notes", m.get("notes")),
    ]
    for f in doc.get("fields") or []:
        if f.get("value") is not None:
            meta.append(_pair(f.get("label") or f["name"], shown(f["type"], json.dumps(f["value"], ensure_ascii=False))))
    # the archival description: people, subjects, identifiers, your label/value pairs, Dublin Core terms
    for role in ("creator", "contributor"):
        names_ = [p["name"] for p in desc.get("people") or [] if p.get("role") == role]
        meta.append(_pair(role.capitalize(), names_) if names_ else None)
    meta.append(_pair("Subject", desc.get("subjects")) if desc.get("subjects") else None)
    meta.append(_pair("Identifier", desc.get("identifiers")) if desc.get("identifiers") else None)
    meta.append(_pair("Languages", desc.get("languages")) if desc.get("languages") else None)
    for x in desc.get("pairs") or []:
        meta.append(_pair(x["label"], x["value"]))
    for x in desc.get("dcterms") or []:
        meta.append({"label": _lm(f"dcterms:{x['term']}", "en"), "value": _lm(x["value"])})
    ext = (m.get("ext") or "").lower()
    body_type = "Video" if m.get("has_video") else "Sound"
    painting = {"id": f"{me}/annotation/painting", "type": "Annotation", "motivation": "painting",
                "body": {"id": f"{base}/{'public/media' if public else 'media'}/{media_id}", "type": body_type,
                         "format": MIME.get(ext, "video/mp4" if body_type == "Video" else "audio/mpeg"),
                         "duration": round(duration, 3)},
                "target": canvas}
    lines, translations, notes = [], [], []
    for s in doc["segments"]:
        if not (s.get("text") or "").strip():
            continue
        who = names.get(s.get("speaker") or "", s.get("speaker") or "")
        target = f"{canvas}#{_frag(s['t0'], s['t1'], duration)}"
        ann = {"id": f"{me}/annotation/line/{s['idx']}", "type": "Annotation", "motivation": "supplementing",
               "body": {"id": f"{me}/annotation/line/{s['idx']}/text", "type": "TextualBody", "value": s["text"],
                        "format": "text/plain", "language": LANG.get((s.get("language") or "").lower(), lang)},
               "target": target}
        if who:
            ann["label"] = _lm(who)
        lines.append(ann)
        if s.get("translation"):
            translations.append({"id": f"{me}/annotation/translation/{s['idx']}", "type": "Annotation",
                                 "motivation": "supplementing",
                                 "body": {"type": "TextualBody", "value": s["translation"], "format": "text/plain",
                                          "language": "en"},
                                 "target": target, **({"label": _lm(who)} if who else {})})
    for n in doc.get("notes") or []:
        if n.get("highlight_id"):
            continue  # a comment on a highlight: with its highlight
        target = f"{canvas}#{_frag(n['t'], (n['t'] or 0) + 1, duration)}" if n.get("t") is not None else canvas
        notes.append({"id": f"{me}/annotation/note/{n['id']}", "type": "Annotation", "motivation": "commenting",
                      "body": {"type": "TextualBody", "value": n["text"], "format": "text/plain"}, "target": target})
    pages = []
    if lines:
        pages.append({"id": f"{me}/page/transcript", "type": "AnnotationPage", "label": _lm("Transcript", "en"),
                      "items": lines})
    if translations:
        pages.append({"id": f"{me}/page/translation", "type": "AnnotationPage", "label": _lm("Translation", "en"),
                      "items": translations})
    if lines:
        pages.append({"id": f"{me}/page/captions", "type": "AnnotationPage", "label": _lm("Captions", "en"), "items": [
            {"id": f"{me}/annotation/captions", "type": "Annotation", "motivation": "supplementing",
             "body": {"id": f"{base}/api/files/{media_id}/export?format=vtt", "type": "Text", "format": "text/vtt",
                      "language": lang, "label": _lm("Captions", "en")},
             "target": canvas}]})
    marks = _highlights(doc, me, canvas, duration)
    if marks:
        pages.append({"id": f"{me}/page/highlights", "type": "AnnotationPage", "label": _lm("Highlights", "en"),
                      "items": marks})
    if notes:
        pages.append({"id": f"{me}/page/notes", "type": "AnnotationPage", "label": _lm("Notes", "en"), "items": notes})
    ranges = []
    by_speaker: Dict[str, List[Dict[str, Any]]] = {}
    for t in doc.get("turns") or []:
        by_speaker.setdefault(t["label"], []).append({"id": f"{canvas}#{_frag(t['t0'], t['t1'], duration)}",
                                                       "type": "Canvas"})
    for label, parts in by_speaker.items():
        ranges.append({"id": f"{me}/range/speaker/{label}", "type": "Range", "label": _lm(names.get(label) or label),
                       "items": parts})
    if show_index:
        chap = await D.chapters(store, media_id)
        if chap["items"]:
            items = chap["items"]
            ranges.insert(0, {"id": f"{me}/range/chapters", "type": "Range", "label": _lm("Chapters", "en"),
                              "items": [{"id": f"{me}/range/chapter/{i + 1}", "type": "Range", "label": _lm(c["title"]),
                                         **({"summary": _lm(c["text"])} if c.get("text") else {}),
                                         "items": [{"id": f"{canvas}#{_frag(c['t'], items[i + 1]['t'] if i + 1 < len(items) else duration, duration)}",
                                                    "type": "Canvas"}]}
                                        for i, c in enumerate(items)]})
    summary = m.get("description") or next((d.get("title") for d in doc.get("ai_docs") or [] if d.get("workflow") == "summary"), None)
    out: Dict[str, Any] = {
        "@context": CONTEXT,
        "id": me,
        "type": "Manifest",
        "label": _lm(title),
        "metadata": [p for p in meta if p],
        "items": [{"id": canvas, "type": "Canvas", "label": _lm(title), "duration": round(duration, 3),
                   "items": [{"id": f"{me}/page/painting", "type": "AnnotationPage", "items": [painting]}],
                   **({"annotations": pages} if pages else {})}],
        "homepage": [{"id": f"{base}/file/{media_id}", "type": "Text", "label": _lm("Open in pytts", "en"),
                      "format": "text/html"}],
        "rendering": [{"id": f"{base}/api/files/{media_id}/export?format={fmt}", "type": kind,
                       "label": _lm(label, "en"), "format": mime}
                      for fmt, kind, label, mime in (("txt", "Text", "Transcript (text)", "text/plain"),
                                                     ("dialog", "Text", "Transcript with speakers", "text/plain"),
                                                     ("srt", "Text", "Subtitles (SRT)", "application/x-subrip"),
                                                     ("vtt", "Text", "Subtitles (WebVTT)", "text/vtt"),
                                                     ("pdf", "Text", "Transcript (PDF)", "application/pdf"))],
        "seeAlso": [{"id": f"{base}/api/files/{media_id}/export?format=json", "type": "Dataset",
                     "label": _lm("Transcript, speakers and timings (pytts JSON)", "en"), "format": "application/json"}],
        "provider": [{"id": f"{base}/", "type": "Agent", "label": _lm("pytts", "none"),
                      "homepage": [{"id": f"{base}/", "type": "Text", "label": _lm("pytts archive", "en"),
                                    "format": "text/html"}]}],
    }
    if summary:
        out["summary"] = _lm(summary)
    # your titles and summaries per language win; the rest of the description fills in the manifest
    if desc.get("label"):
        out["label"] = {**({} if "none" in desc["label"] else out["label"]),
                        **{k: [v] for k, v in desc["label"].items()}}
    if desc.get("summary"):
        out["summary"] = {k: [v] for k, v in desc["summary"].items()}
    nav = desc.get("navDate") or _iso(m.get("dated"))
    if desc.get("navDate"):
        from .select import parse_when
        nav = _iso(parse_when(desc["navDate"]))
    if nav:
        out["navDate"] = nav
    if desc.get("rights"):
        out["rights"] = desc["rights"]
    rs = desc.get("requiredStatement") or {}
    if rs.get("value"):
        out["requiredStatement"] = {"label": _lm(rs.get("label") or "Attribution", "en"), "value": _lm(rs["value"])}
    pv = desc.get("provider") or {}
    if pv.get("label"):
        agent: Dict[str, Any] = {"id": pv.get("homepage") or f"{base}/", "type": "Agent", "label": _lm(pv["label"])}
        if pv.get("homepage"):
            agent["homepage"] = [{"id": pv["homepage"], "type": "Text", "label": _lm(pv["label"]), "format": "text/html"}]
        if pv.get("logo"):
            agent["logo"] = [{"id": pv["logo"], "type": "Image"}]
        out["provider"] = [agent]
    if desc.get("homepage"):
        out["homepage"].insert(0, {"id": desc["homepage"], "type": "Text", "label": _lm("Homepage", "en"),
                                   "format": "text/html"})
    for x in desc.get("related") or []:
        out["seeAlso"].append({"id": x["url"], "type": "Text", "label": _lm(x.get("label") or x["url"]),
                               "format": "text/html"})
    if public:
        # published: no links into the signed-in app or its exports
        out["homepage"] = [h for h in out["homepage"] if not h["id"].startswith(base)]
        out.pop("rendering", None)
        out["seeAlso"] = [x for x in out["seeAlso"] if not x["id"].startswith(base)]
        for key in ("homepage", "seeAlso"):
            if not out[key]:
                out.pop(key)
        if not show_media:
            out["items"][0]["items"] = []
    if ranges:
        speakers_ = [r for r in ranges if "/range/speaker/" in r["id"]]
        out["structures"] = [r for r in ranges if r["id"].endswith("/range/chapters")]
        if speakers_:
            out["structures"].append({"id": f"{me}/range/speakers", "type": "Range", "label": _lm("Speakers", "en"),
                                      "items": speakers_})
    return out


async def collection(store, collection_id: Any, base: str) -> Dict[str, Any]:
    from . import collect as K
    cid = await K.resolve(store, collection_id)
    c = await K.get(store, cid)
    base = base.rstrip("/")
    ids = await K.member_ids(store, cid)
    rows = await store._all(f"SELECT id, name, title, dated, duration FROM media WHERE id IN "
                            f"({', '.join('?' * len(ids))}) ORDER BY dated", ids) if ids else []
    meta = [_pair("Recordings", len(rows)), _pair("Rules", c.get("text")),
            _pair("Updated", _iso(c.get("updated")))]
    out: Dict[str, Any] = {
        "@context": CONTEXT,
        "id": f"{base}/api/collections/{cid}/iiif",
        "type": "Collection",
        "label": _lm(c["name"]),
        "metadata": [p for p in meta if p],
        "items": [{"id": f"{base}/api/files/{r['id']}/iiif", "type": "Manifest",
                   "label": _lm(r.get("title") or r["name"].rsplit(".", 1)[0]),
                   **({"navDate": _iso(r["dated"])} if r.get("dated") else {})} for r in rows],
        "homepage": [{"id": f"{base}/collections/{cid}", "type": "Text", "label": _lm("Open in pytts", "en"),
                      "format": "text/html"}],
    }
    if c.get("description"):
        out["summary"] = _lm(c["description"])
    return out


def validate(doc: Dict[str, Any]) -> List[str]:
    """The checks a IIIF 3 validator makes first: context, ids, types, language maps, canvases with duration."""
    problems: List[str] = []
    if doc.get("@context") != CONTEXT:
        problems.append("@context isn't the Presentation 3 context")

    def walk(node: Any, where: str) -> None:
        if isinstance(node, dict):
            if "id" in node and not str(node["id"]).startswith(("http://", "https://")):
                problems.append(f"{where}: id isn't an http(s) URI")
            if node.get("type") in ("Manifest", "Collection", "Canvas", "Range", "AnnotationPage", "Annotation") \
                    and node.get("type") != "Annotation" and "id" not in node:
                problems.append(f"{where}: {node.get('type')} without an id")
            for key in ("label", "summary"):
                if key in node and not (isinstance(node[key], dict) and all(isinstance(v, list) for v in node[key].values())):
                    problems.append(f"{where}.{key}: not a language map")
            if node.get("type") == "Canvas" and "items" in node and not node.get("duration") and not node.get("width"):
                problems.append(f"{where}: a canvas without a duration")
            for k, v in node.items():
                walk(v, f"{where}.{k}")
        elif isinstance(node, list):
            for i, v in enumerate(node):
                walk(v, f"{where}[{i}]")
    walk(doc, doc.get("type", "doc"))
    return problems
