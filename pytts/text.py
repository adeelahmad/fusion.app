"""Text side: language probe, transcript cleanup, subtitles, dialog and JSON transcripts."""

import json
import logging
import re
from pathlib import Path
from typing import Any, Dict, Iterable, Iterator, List, Optional, Sequence, Tuple

logger = logging.getLogger("pytts")

Seg = Tuple[Optional[float], Optional[float], str]  # (start s, end s) on the original media's clock, text

# --------------------------------------------------------------------------- #
# Language probe (function-word share; Whisper's detector is bypassed by `-l en`)
# --------------------------------------------------------------------------- #
# Tokens common to both languages (to, the, is, us, main, par) are deliberately left out.
ROMAN_URDU_WORDS = set("""hai hain hun hoon tha thi thay rahe raha rahi ka ki ke ko se mein me kya kyun kyu kaise kahan kab kaun
woh wo yeh ye toh tum aap hum mera meri mere tera teri tere uska uski unka unki jo ab phir bhi nahi nahin nai kar karo
karna kiya kiye karte karta karti kare liye lekin magar acha accha achha theek thik bas bahut bohat bohot sab kuch koi
apna apni apne sath saath baat matlab chalo haan han ji bhai yaar abhi waqt din raat log logon ne wala wali wale gaya
gayi gaye aya ayi aaya aayi dekho suno bolo hota hoti hote sakta sakti sakte chahiye bilkul shukriya mujhe mujhko tumhe
tumhari tumhara aapko aapki aapka humko hamara hamari humara humari usne unhone maine tumne aapne kuchh zyada kam thoda
thodi sirf hamesha kabhi kyunki agar warna dobara pehle baad andar bahar upar neeche yahan wahan idhar udhar aaj kal
subah shaam baje ghar paisa paise kaam""".split())
ENGLISH_WORDS = set("""the and are was were of that it for with on this be have has not you we they he she but so if at by
from or as what which will would can do does did going just like yeah okay about there their them your our its into than
then because when where who how also been being am an any all some more very really think know want need get got""".split())
ENGLISH_SHARE_MAX = 0.20
ROMAN_URDU_SHARE_MIN = 0.65
PROBE_MIN_HITS = 15


def language_probe(texts: List[str]) -> Tuple[str, float, int]:
    """(label, roman_urdu_share, hits); label is english, roman-urdu, mixed or unknown."""
    tokens = re.findall(r"[a-z]+", " ".join(texts).lower())
    ur = sum(1 for w in tokens if w in ROMAN_URDU_WORDS)
    en = sum(1 for w in tokens if w in ENGLISH_WORDS)
    hits = ur + en
    if hits < PROBE_MIN_HITS:
        return "unknown", 0.0, hits
    share = ur / hits
    if share <= ENGLISH_SHARE_MAX:
        return "english", share, hits
    return ("roman-urdu" if share >= ROMAN_URDU_SHARE_MIN else "mixed"), share, hits


def segment_language(text: str) -> Optional[str]:
    """Per-line language tag (short lines are often undecidable: None)."""
    tokens = re.findall(r"[a-z]+", text.lower())
    ur = sum(1 for w in tokens if w in ROMAN_URDU_WORDS)
    en = sum(1 for w in tokens if w in ENGLISH_WORDS)
    if ur + en < 2:
        return None
    share = ur / (ur + en)
    return "english" if share <= 0.25 else "roman-urdu" if share >= 0.6 else "mixed"


# --------------------------------------------------------------------------- #
# Transcript cleanup
# --------------------------------------------------------------------------- #
# Whole-line Whisper artefacts on silence/noise.
HALLUCINATIONS = {"thank you", "thanks for watching", "subscribe", "please subscribe", "like and subscribe",
                  "bye", "you", "सब्सक्राइब", "thank you for watching", "see you in the next video",
                  "thanks", "thank you very much", "music", ""}
REPEAT_KEEP, REPEAT_MIN, MAX_NGRAM = 2, 3, 6
LOOP_WINDOW, LOOP_MIN_WORDS = 4, 4   # a line of 4+ words already among the last 4 kept is a decoder loop
PUNCT = re.compile(r"[!-/:-@\[-`{-~¡-¿،؛؟۔। -⁯]")
_NOTES = "♪♫\U0001f3b5\U0001f3b6"  # music notes
_NON_SPEECH = (r"(?:music|applause|laugh\w*|chuckl\w*|giggl\w*|sigh\w*|cough\w*|silence|inaudible|noise|"
               r"cheer\w*|clap\w*|cry\w*|sob\w*|whisper\w*|blank_audio|static|beep\w*)")
# Non-speech annotations Whisper writes into the text. whisper.cpp emits [BLANK_AUDIO] on silence.
ANNOTATION = re.compile(
    r"\[[^\]]*\]"                                            # [Music], [BLANK_AUDIO], [inaudible]
    rf"|[{_NOTES}][^{_NOTES}]*[{_NOTES}]|[{_NOTES}]"          # sung / music runs
    rf"|\([^()]*\b{_NON_SPEECH}\b[^()]*\)"                   # (soft music), (laughs)
    rf"|\*[^*]*\b{_NON_SPEECH}\b[^*]*\*",                    # *laughs*
    re.IGNORECASE)
HAS_WORD = re.compile(r"[^\W_]")


def normalise_key(text: str) -> str:
    return PUNCT.sub("", text).strip().lower()


def strip_annotations(text: str) -> str:
    return re.sub(r"\s{2,}", " ", ANNOTATION.sub(" ", text)).strip()


def is_hallucination(text: str) -> bool:
    key = normalise_key(text)
    return key in HALLUCINATIONS or not HAS_WORD.search(key)


def collapse_repeats(text: str, keep: int = REPEAT_KEEP) -> str:
    """Trim stuttered n-grams: 'nahi nahi nahi nahi nahi' -> 'nahi nahi'."""
    words = text.split()
    key = [w.lower() for w in words]
    out, i = [], 0
    while i < len(words):
        matched = False
        for size in range(1, MAX_NGRAM + 1):
            if i + size > len(words):
                break
            reps = 1
            while key[i + reps * size:i + (reps + 1) * size] == key[i:i + size]:
                reps += 1
            if reps >= REPEAT_MIN:
                out.extend(words[i:i + size * min(reps, keep)])
                i += reps * size
                matched = True
                break
        if not matched:
            out.append(words[i])
            i += 1
    return " ".join(out)


def punctuate(text: str, language: str) -> str:
    t = re.sub(r"\s+([,.!?;:])", r"\1", text)
    t = re.sub(r"([,.!?;:])\1+", r"\1", t)
    t = re.sub(r"\s{2,}", " ", t).strip().replace("सब्सक्राइब", "").strip()
    if language == "english":
        t = re.sub(r"\bi\b", "I", t)
    if t and t[0].isalpha():
        t = t[0].upper() + t[1:]
    if t and t[-1].isalnum():
        t += "."
    return t


def clean_segments(segs: Sequence[Seg], language: str) -> List[Seg]:
    """Drop empty/hallucinated/annotation-only segments, consecutive duplicates and A-B-A-B loops
    of longer lines (Whisper loops across segments); collapse stutters; tidy punctuation."""
    out: List[Seg] = []
    recent: List[str] = []
    for start, end, raw in segs:
        text = strip_annotations(raw.strip())
        if not text or is_hallucination(text):
            continue
        text = punctuate(collapse_repeats(text), language)
        key = normalise_key(text)
        if recent and key == recent[-1]:
            continue
        if len(key.split()) >= LOOP_MIN_WORDS and key in recent[-LOOP_WINDOW:]:
            continue
        out.append((start, end, text))
        recent.append(key)
    return out


def clean_lines(lines: List[str], language: str) -> List[str]:
    """clean_segments for untimed lines."""
    return [t for _, _, t in clean_segments([(None, None, l) for l in lines], language)]


# --------------------------------------------------------------------------- #
# whisper.cpp output
# --------------------------------------------------------------------------- #
def read_whisper_output(base: Path) -> List[Seg]:
    """Segments from whisper.cpp's -oj JSON (times in seconds of its input audio); falls back to the
    -otxt lines (untimed) if the JSON is missing or unreadable."""
    js = Path(f"{base}.json")
    if js.is_file():
        try:
            doc = json.loads(js.read_text(encoding="utf-8", errors="replace"), strict=False)
            segs: List[Seg] = []
            for s in doc["transcription"]:
                text = str(s.get("text") or "").strip()
                if text:
                    off = s.get("offsets") or {}
                    segs.append((float(off["from"]) / 1000.0, float(off["to"]) / 1000.0, text))
            return segs
        except (ValueError, TypeError, KeyError, AttributeError) as e:
            logger.warning("unreadable whisper.cpp JSON (%s); using the text output without timestamps", e)
    txt = Path(f"{base}.txt")  # whisper.cpp appends .txt to -of
    if not txt.is_file():
        raise RuntimeError("whisper.cpp produced no transcript")
    return [(None, None, l.strip()) for l in txt.read_text(encoding="utf-8", errors="replace").splitlines()
            if l.strip()]


# --------------------------------------------------------------------------- #
# Translation chunks
# --------------------------------------------------------------------------- #
SENTENCE_SPLIT = re.compile(r"(?<=[.?!])\s+")
MAX_WORDS_PER_CHUNK = 40  # keeps unpunctuated runs well inside the translator's length limits


def chunks(line: str) -> Iterator[str]:
    """Sentences, with unpunctuated runs cut to MAX_WORDS_PER_CHUNK words."""
    for sentence in SENTENCE_SPLIT.split(line.strip()):
        words = sentence.split()
        for i in range(0, len(words), MAX_WORDS_PER_CHUNK):
            yield " ".join(words[i:i + MAX_WORDS_PER_CHUNK])


# --------------------------------------------------------------------------- #
# Subtitles, dialog, JSON
# --------------------------------------------------------------------------- #
MIN_CUE_S = 0.3


def hms(t: Optional[float], ms: bool = False) -> str:
    if t is None:
        return "--:--:--"
    t = max(0.0, t)
    h, rem = divmod(t, 3600)
    m, s = divmod(rem, 60)
    return f"{int(h):02d}:{int(m):02d}:{s:06.3f}" if ms else f"{int(h):02d}:{int(m):02d}:{int(s):02d}"


def srt_stamp(t: float) -> str:
    ms = max(0, int(round(t * 1000)))
    h, ms = divmod(ms, 3_600_000)
    m, ms = divmod(ms, 60_000)
    s, ms = divmod(ms, 1000)
    return f"{h:02d}:{m:02d}:{s:02d},{ms:03d}"


def format_srt(cues: Iterable[Tuple[str, str]]) -> str:
    return "\n".join(f"{i}\n{timing}\n{text}\n" for i, (timing, text) in enumerate(cues, 1))


def to_srt(segs: Sequence[Seg]) -> str:
    """SRT for the segments that have times ('' if none do)."""
    timed = [(s, e, t) for s, e, t in segs if s is not None and e is not None]
    cues = []
    for i, (start, end, text) in enumerate(timed):
        end = max(end, start + MIN_CUE_S)
        if i + 1 < len(timed):
            end = max(min(end, timed[i + 1][0]), start + 0.05)
        cues.append((f"{srt_stamp(start)} --> {srt_stamp(end)}", text))
    return format_srt(cues)


def parse_srt(text: str) -> List[Tuple[str, str]]:
    """(timing line, text) per cue."""
    cues = []
    for block in re.split(r"\r?\n\s*\r?\n", text.strip()):
        lines = block.strip().splitlines()
        i = next((k for k, l in enumerate(lines) if "-->" in l), None)
        if i is not None:
            cues.append((lines[i].strip(), " ".join(l.strip() for l in lines[i + 1:] if l.strip())))
    return cues


def srt_seconds(timing: str) -> Tuple[Optional[float], Optional[float]]:
    m = re.match(r"\s*(\d+):(\d+):(\d+)[,.](\d+)\s*-->\s*(\d+):(\d+):(\d+)[,.](\d+)", timing)
    if not m:
        return None, None
    g = [int(x) for x in m.groups()]
    return g[0] * 3600 + g[1] * 60 + g[2] + g[3] / 1000, g[4] * 3600 + g[5] * 60 + g[6] + g[7] / 1000


def to_dialog(segs: Sequence[Seg], speakers: Sequence[Optional[str]], names: Optional[Dict[str, str]] = None) -> str:
    """'[00:01:23] S1: text' per line; consecutive lines of one speaker stay separate (they're timed)."""
    names = names or {}
    lines = []
    for (start, _, text), spk in zip(segs, speakers):
        who = names.get(spk or "", spk or "?")
        lines.append(f"[{hms(start)}] {who}: {text}")
    return "\n".join(lines) + "\n" if lines else ""


def transcript_doc(src: Path, segs: Sequence[Seg], speakers: Sequence[Optional[str]],
                   translations: Optional[Sequence[str]] = None, extra: Optional[Dict[str, Any]] = None) -> str:
    """The .transcription.json sidecar: everything one file produced, in one document."""
    rows = []
    for i, ((start, end, text), spk) in enumerate(zip(segs, speakers)):
        row: Dict[str, Any] = {"i": i, "start": start, "end": end, "speaker": spk, "text": text,
                               "language": segment_language(text)}
        if translations is not None and i < len(translations):
            row["translation"] = translations[i]
        rows.append(row)
    doc = {"file": str(src), "segments": rows, **(extra or {})}
    return json.dumps(doc, ensure_ascii=False, indent=1) + "\n"
