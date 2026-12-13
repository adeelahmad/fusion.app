"""What each line carries beyond its words, with an emoji for each:

  sentiment  VADER on English (or the translation), a Roman Urdu word list otherwise (people.score), cached
  emotion    happy / sad / angry / ... and sounds (laughter, applause, music, crying, coughing) from SenseVoice
             (sherpa-onnx, on demand: it listens to each line's audio; its text is ignored, Urdu isn't one of
             its languages, but emotion and sounds are in the voice)
  mentions   people, family, places, money, dates and times, events, numbers, phone numbers, emails, links:
             rules and word lists for Roman Urdu and English (fast, no model); an AI workflow does it in depth
"""

import asyncio
import hashlib
import json
import re
import subprocess
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence, Tuple

EMOTION = {"happy": "😊", "sad": "😢", "angry": "😠", "neutral": "😐", "fearful": "😨", "disgusted": "🤢",
           "surprised": "😮"}
EVENT = {"laughter": "😂", "applause": "👏", "bgm": "🎵", "music": "🎵", "cry": "😭", "sneeze": "🤧", "cough": "😷",
         "breath": "😮‍💨"}
KIND = {"person": "👤", "family": "👪", "place": "📍", "money": "💰", "date": "📅", "time": "🕒", "event": "🎉",
        "number": "🔢", "phone": "📞", "email": "✉️", "link": "🔗"}
KIND_LABELS = {"person": "People", "family": "Family", "place": "Places", "money": "Money", "date": "Dates",
               "time": "Times", "event": "Occasions", "number": "Numbers", "phone": "Phone numbers", "email": "Emails",
               "link": "Links"}


def sentiment_emoji(s: Optional[float]) -> str:
    if s is None:
        return ""
    return "😀" if s >= 0.5 else "🙂" if s >= 0.15 else "😞" if s <= -0.5 else "🙁" if s <= -0.15 else "😐"


# --------------------------------------------------------------------------- mentions
NUM_WORDS = ("ek|do|teen|char|chaar|panch|paanch|chay|chhe|saat|aath|nau|das|gyarah|barah|baara|terah|chaudah|pandrah|"
             "solah|satrah|atharah|unees|bees|pachees|tees|chalees|pachas|pachaas|saath|sattar|assi|nabbe|sau|"
             "one|two|three|four|five|six|seven|eight|nine|ten|eleven|twelve|thirteen|fourteen|fifteen|sixteen|"
             "seventeen|eighteen|nineteen|twenty|thirty|forty|fifty|sixty|seventy|eighty|ninety|hundred|half|aadha|"
             "dhai|dedh|sawa|paune")
NUM = rf"(?:\d[\d,.]*|(?:{NUM_WORDS})(?:[\s-](?:{NUM_WORDS}))*)"
MONEY = re.compile(rf"(?:(?:rs\.?|pkr|inr|usd|aud|\$|£|€)\s?\d[\d,.]*(?:\s?(?:k|lakh|lac|crore|million|m|bn))?|"
                   rf"\b{NUM}\s?(?:lakh|lac|lakhs|crore|karor|hazaar|hazar|thousand|million|billion|arab|rupay|rupaye|"
                   rf"rupees?|rs|dollars?|bucks|pounds?|riyal|dirhams?)\b)", re.I)
MONTHS = ("january|february|march|april|may|june|july|august|september|october|november|december|jan|feb|mar|apr|"
          "jun|jul|aug|sep|sept|oct|nov|dec")
DAYS = ("monday|tuesday|wednesday|thursday|friday|saturday|sunday|peer|pir|somvar|mangal|budh|jumeraat|jumerat|"
        "jumma|juma|hafta|itwar|itwaar|ithwar")
DATE = re.compile(rf"(?:\b\d{{4}}-\d{{2}}-\d{{2}}\b|\b\d{{1,2}}[/.-]\d{{1,2}}[/.-]\d{{2,4}}\b|"
                  rf"\b\d{{1,2}}(?:st|nd|rd|th)?\s+(?:of\s+)?(?:{MONTHS})\b|\b(?:{MONTHS})\s+\d{{1,2}}(?:st|nd|rd|th)?\b|"
                  rf"\b{NUM}\s+tareekh\b|\b(?:{DAYS})\b|\b(?:aaj|kal|parson|tomorrow|yesterday|today|tonight)\b|"
                  rf"\b(?:agle|pichle|is|next|last|this)\s+(?:hafte|haftay|mahine|saal|week|month|year)\b|"
                  rf"\b(?:{MONTHS})\b)", re.I)
TIME = re.compile(rf"(?:\b\d{{1,2}}(?::\d{{2}})?\s?(?:am|pm|a\.m\.|p\.m\.)|\b{NUM}\s+(?:baje|bajay|bje)\b|"
                  rf"\b(?:subah|shaam|sham|raat|dopahar|dopehar|morning|evening|afternoon|midnight|noon)\b)", re.I)
PHONE = re.compile(r"(?<![\w.])\+?\d(?:[\s-]?\d){8,13}(?![\w.])")
EMAIL = re.compile(r"\b[\w.+-]+@[\w-]+\.[\w.-]+\b")
LINK = re.compile(r"\b(?:https?://|www\.)\S+", re.I)
NUMBER = re.compile(r"(?<![\w:/.-])\d+(?:[.,]\d+)?(?![\w:/-])")
PLACES = ("lahore|karachi|islamabad|rawalpindi|pindi|peshawar|quetta|multan|faisalabad|sialkot|gujranwala|hyderabad|"
          "sargodha|bahawalpur|abbottabad|murree|swat|gilgit|skardu|hunza|mirpur|muzaffarabad|sukkur|larkana|"
          "gujrat|jhelum|sahiwal|okara|kasur|sheikhupura|mardan|nowshera|dera ismail khan|"
          "delhi|mumbai|bombay|amritsar|lucknow|hyderabad deccan|kolkata|calcutta|dhaka|kabul|"
          "dubai|abu dhabi|sharjah|doha|riyadh|jeddah|makkah|mecca|makka|madina|medina|muscat|kuwait|bahrain|"
          "london|manchester|birmingham|bradford|glasgow|new york|chicago|houston|toronto|vancouver|"
          "melbourne|sydney|perth|brisbane|adelaide|canberra|auckland|"
          "pakistan|india|bangladesh|afghanistan|iran|saudi arabia|saudia|emirates|uae|qatar|oman|turkey|"
          "england|uk|britain|america|usa|canada|australia|new zealand|germany|france|china|japan|malaysia")
PLACE = re.compile(rf"\b(?:{PLACES})\b", re.I)
FAMILY = re.compile(r"\b(?:ammi(?: jaan| ji)?|ammijan|amma|abbu(?: jaan| ji)?|abba|abbu ji|walida|walid|bhai(?:jaan)?|"
                    r"behen|bahen|baji|apa|aapi|beta|beti|bete|phupho|phuppo|phupha|khala|khalu|chacha|chachi|mamu|"
                    r"mamani|nana|nani|dada|dadi|bhabhi|jija|saas|sasur|devar|nand|sala|sali|cousin|uncle|aunty|"
                    r"auntie|mother|father|mum|mom|dad|brother|sister|son|daughter|grandma|grandpa|wife|husband|"
                    r"begum|shohar|biwi|miyan)\b", re.I)
HONORIFIC = re.compile(r"\b([A-Z][a-z]{2,})\s+(?:sahab|sahib|saheb|bhai|baji|ji|jee|bhaijaan|uncle|aunty|apa|mian|"
                       r"chaudhry|khan)\b")
TITLED = re.compile(r"\b(?:mr|mrs|ms|dr|doctor|professor|sir|madam|haji|hafiz|maulana|molvi|chaudhry|syed|sheikh|"
                    r"mian|rana|malik|raja)\.?\s+([A-Z][a-z]{2,})\b")
OCCASION = re.compile(r"\b(?:shaadi|shadi|nikah|nikkah|walima|valima|mehndi|mehendi|barat|baraat|rukhsati|dholki|"
                      r"mayun|eid|eid ul fitr|eid ul adha|bakra eid|ramzan|ramadan|iftar|sehri|aqeeqa|aqiqa|"
                      r"janaza|funeral|chehlum|quran khwani|milad|birthday|salgirah|anniversary|graduation|"
                      r"wedding|engagement|mangni|party|dawat|picnic)\b", re.I)


def mentions(text: str, people: Sequence[str] = ()) -> List[Dict[str, Any]]:
    """Things a line mentions: [{kind, text, emoji, start, end}] in order, none overlapping."""
    if not text:
        return []
    found: List[Tuple[int, int, str]] = []

    def add(kind: str, rx, group: int = 0):
        for m in rx.finditer(text):
            a, b = m.span(group)
            if a < b and not any(a < y and x < b for x, y, _ in found):
                found.append((a, b, kind))
    for kind, rx in (("link", LINK), ("email", EMAIL), ("money", MONEY), ("phone", PHONE), ("time", TIME),
                     ("date", DATE), ("place", PLACE), ("event", OCCASION)):
        add(kind, rx)
    if people:
        names = sorted({p for p in people if p and not p.startswith("Unknown ")}, key=len, reverse=True)
        if names:
            add("person", re.compile(r"\b(?:" + "|".join(re.escape(n) for n in names) + r")\b", re.I))
    add("person", HONORIFIC, 1)
    add("person", TITLED, 1)
    add("family", FAMILY)
    add("number", NUMBER)
    out = []
    for a, b, kind in sorted(found):
        out.append({"kind": kind, "text": text[a:b], "emoji": KIND[kind], "start": a, "end": b})
    return out


def _norm(kind: str, text: str) -> str:
    t = re.sub(r"\s+", " ", text.strip().lower())
    return t.title() if kind in ("person", "place") else t


async def analyse(store, media_id: int) -> Dict[str, Any]:
    """Per line: sentiment (+ emoji), emotion and sounds (if SenseVoice has listened), mentions; and the
    recording's summary: tone over time and what's mentioned most."""
    from .people import score
    rows = await store._all(
        "SELECT s.idx, s.t0, s.t1, s.text, s.translation, s.language, COALESCE(v.name, s.speaker) AS speaker, "
        "ls.sentiment, ls.digest, ls.method, lt.emotion, lt.events FROM segments s LEFT JOIN speakers sp ON "
        "sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id "
        "LEFT JOIN line_scores ls ON ls.media_id = s.media_id AND ls.idx = s.idx "
        "LEFT JOIN line_tags lt ON lt.media_id = s.media_id AND lt.idx = s.idx WHERE s.media_id = ? ORDER BY s.idx",
        (media_id,))
    people = [r["name"] for r in await store._all("SELECT name FROM voices WHERE COALESCE(auto, 0) = 0")]
    fresh, lines = [], []
    tally: Dict[str, Dict[str, int]] = {}
    tone: Dict[str, float] = {}
    for r in rows:
        digest = hashlib.sha1(f"{r['text']}|{r['translation'] or ''}".encode()).hexdigest()[:16]
        if r["sentiment"] is None or r["digest"] != digest:
            s, how = score(r["text"], r["translation"], r["language"])
            r["sentiment"], r["method"] = s, how
            fresh.append((media_id, r["idx"], s, how, digest))
        ms = mentions(r["text"], people)
        for m in ms:
            if m["kind"] != "number":
                key = _norm(m["kind"], m["text"])
                tally.setdefault(m["kind"], {})[key] = tally.setdefault(m["kind"], {}).get(key, 0) + 1
        events = json.loads(r["events"]) if r["events"] else []
        lines.append({"idx": r["idx"], "t0": r["t0"], "speaker": r["speaker"], "sentiment": r["sentiment"],
                      "sentiment_emoji": sentiment_emoji(r["sentiment"]), "emotion": r["emotion"],
                      "emotion_emoji": EMOTION.get(r["emotion"] or "", ""),
                      "events": [{"event": e, "emoji": EVENT.get(e, "")} for e in events],
                      "mentions": ms})
        if r["speaker"]:
            tone[r["speaker"]] = tone.get(r["speaker"], 0.0) + (r["sentiment"] or 0.0)
    if fresh:
        await store.db.executemany("INSERT INTO line_scores(media_id, idx, sentiment, method, digest) VALUES "
                                   "(?, ?, ?, ?, ?) ON CONFLICT(media_id, idx) DO UPDATE SET sentiment = "
                                   "excluded.sentiment, method = excluded.method, digest = excluded.digest", fresh)
        await store.db.commit()
    counts: Dict[str, int] = {}
    for r in rows:
        counts[r["speaker"] or ""] = counts.get(r["speaker"] or "", 0) + 1
    scored = [l["sentiment"] for l in lines if l["sentiment"] is not None]
    emotions: Dict[str, int] = {}
    sounds: Dict[str, int] = {}
    for l in lines:
        if l["emotion"] and l["emotion"] != "neutral":
            emotions[l["emotion"]] = emotions.get(l["emotion"], 0) + 1
        for e in l["events"]:
            sounds[e["event"]] = sounds.get(e["event"], 0) + 1
    return {
        "lines": lines,
        "average": round(sum(scored) / len(scored), 3) if scored else None,
        "by_speaker": [{"speaker": k, "average": round(v / max(1, counts.get(k, 1)), 3),
                        "emoji": sentiment_emoji(v / max(1, counts.get(k, 1)))} for k, v in tone.items()],
        "mentioned": [{"kind": k, "label": KIND_LABELS[k], "emoji": KIND[k],
                       "items": [{"text": t, "count": n} for t, n in sorted(v.items(), key=lambda kv: -kv[1])[:15]]}
                      for k, v in sorted(tally.items(), key=lambda kv: -sum(kv[1].values()))],
        "emotions": [{"emotion": k, "emoji": EMOTION.get(k, ""), "lines": n} for k, n in sorted(emotions.items(), key=lambda kv: -kv[1])],
        "sounds": [{"event": k, "emoji": EVENT.get(k, ""), "lines": n} for k, n in sorted(sounds.items(), key=lambda kv: -kv[1])],
        "listened": any(l["emotion"] for l in lines),
        "sensevoice": sensevoice_ready(),
    }


# --------------------------------------------------------------------------- SenseVoice
SV_REPO = "csukuangfj/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17"
SV_FILES = ("model.int8.onnx", "tokens.txt")
_SV = None


def sv_dir() -> Path:
    from .settings import HOME
    return HOME / "models" / "sensevoice"


def sensevoice_ready() -> bool:
    try:
        import sherpa_onnx  # noqa: F401
    except ImportError:
        return False
    return all((sv_dir() / f).is_file() for f in SV_FILES)


def ensure_sensevoice(log: Callable[[str], None] = print) -> None:
    """sherpa-onnx (pip) and the SenseVoice model (~240 MB, once)."""
    from . import bootstrap
    why = bootstrap.ensure(["sensevoice"], "cpu", True, log).get("sensevoice")
    if why:
        raise RuntimeError(f"SenseVoice needs sherpa-onnx: {why}")
    from .voice import download
    d = sv_dir()
    for f in SV_FILES:
        p = d / f
        if not p.is_file() or p.stat().st_size < 1000:
            log(f"downloading SenseVoice ({f})")
            download(f"https://huggingface.co/{SV_REPO}/resolve/main/{f}", p)


def _recognizer(threads: int = 2):
    global _SV
    if _SV is None:
        import sherpa_onnx
        _SV = sherpa_onnx.OfflineRecognizer.from_sense_voice(model=str(sv_dir() / SV_FILES[0]),
                                                             tokens=str(sv_dir() / SV_FILES[1]), num_threads=threads)
    return _SV


def _tag(raw: str) -> str:
    return (raw or "").strip("<|>").lower()


def decode(path: str):
    import numpy as np
    from . import audio as A
    ff = A.need_ffmpeg()
    r = subprocess.run([ff, "-v", "error", "-nostdin", "-i", path, "-vn", "-ac", "1", "-ar", "16000", "-f", "f32le", "-"],
                       capture_output=True)
    if r.returncode != 0:
        raise RuntimeError(f"can't read the audio: {r.stderr.decode(errors='replace')[-200:]}")
    return np.frombuffer(r.stdout, dtype=np.float32)


def listen(path: str, spans: Sequence[Tuple[int, float, float]], progress: Optional[Callable[[int, int], None]] = None,
           batch: int = 16) -> List[Tuple[int, str, List[str], str]]:
    """(idx, emotion, sounds, language) for each line span, by SenseVoice."""
    x = decode(path)
    rec = _recognizer()
    out = []
    for i in range(0, len(spans), batch):
        part = spans[i:i + batch]
        streams = []
        for idx, t0, t1 in part:
            a, b = max(0, int((t0 - 0.1) * 16000)), min(len(x), int((t1 + 0.1) * 16000))
            s = rec.create_stream()
            s.accept_waveform(16000, x[a:b] if b - a >= 1600 else x[a:a + 1600])
            streams.append(s)
        rec.decode_streams(streams)
        for (idx, _, _), s in zip(part, streams):
            r = s.result
            emo = _tag(getattr(r, "emotion", ""))
            ev = _tag(getattr(r, "event", ""))
            out.append((idx, "" if emo in ("emo_unknown", "unk", "") else emo,
                        [] if ev in ("speech", "", "unk") else [ev], _tag(getattr(r, "lang", ""))))
        if progress:
            progress(min(len(spans), i + batch), len(spans))
    return out


async def listen_and_store(store, media_id: int, progress: Optional[Callable[[Dict[str, Any]], None]] = None) -> Dict[str, Any]:
    m = await store._one("SELECT path FROM media WHERE id = ?", (media_id,))
    if not m or not Path(m["path"]).is_file():
        raise LookupError("the recording's file isn't there")
    spans = [(r["idx"], r["t0"], r["t1"]) for r in await store._all(
        "SELECT idx, t0, t1 FROM segments WHERE media_id = ? AND t0 IS NOT NULL ORDER BY idx", (media_id,))]
    if not spans:
        return {"lines": 0}
    got = await asyncio.to_thread(listen, m["path"], spans,
                                  (lambda d, t: progress({"type": "progress", "step": "listening", "done": d, "total": t}))
                                  if progress else None)
    await store.db.executemany(
        "INSERT INTO line_tags(media_id, idx, emotion, events, lang, method) VALUES (?, ?, ?, ?, ?, 'sensevoice') "
        "ON CONFLICT(media_id, idx) DO UPDATE SET emotion = excluded.emotion, events = excluded.events, "
        "lang = excluded.lang, method = excluded.method",
        [(media_id, idx, emo or None, json.dumps(ev) if ev else None, lang) for idx, emo, ev, lang in got])
    await store.db.commit()
    return {"lines": len(got), "emotions": sum(1 for g in got if g[1] and g[1] != "neutral"),
            "sounds": sum(1 for g in got if g[2])}
