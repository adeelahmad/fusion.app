"""pytts's unit 3 functions that need no catalogue (text.py, words.py, rules.py) as the Rust port is held to
them: rust-anything records these and diffs the port (rust/reads, bridge crate rust/reads_probe).

Values cross as JSON: segments as [start, end, text] lists (times as floats, as the app passes them), tuples
as lists. A RuleError (or the ValueError and
TypeError rules.py lets through) comes back as {"error": class, "message", "where", "at"} so both sides compare
the text. The clock rules.py and select.py read starts at 1800000000.0 for each call and moves a second at each
time.time() (as rust/catalogue's fixed clock does). Run under rust/tools/settings_env.sh (TZ fixed).
"""

import sys
import time
from pathlib import Path
from typing import Any

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO))

from pytts import rules as R  # noqa: E402
from pytts import select as SEL  # noqa: E402
from pytts import text as T  # noqa: E402
from pytts import words as W  # noqa: E402

START = 1800000000.0


class _Clock:
    def __init__(self) -> None:
        self.now = START

    def time(self) -> float:
        self.now += 1.0
        return self.now

    def __getattr__(self, name: str) -> Any:
        return getattr(time, name)


CLOCK = _Clock()
R.time = CLOCK  # type: ignore[assignment]
SEL.time = CLOCK  # type: ignore[assignment]


def _start() -> None:
    CLOCK.now = START


def _plain(v: Any) -> Any:
    if isinstance(v, (list, tuple)):
        return [_plain(x) for x in v]
    if isinstance(v, dict):
        return {k: _plain(x) for k, x in v.items()}
    return v


def _error(e: Exception) -> Any:
    return {"error": type(e).__name__, "message": str(e), "where": getattr(e, "where", None),
            "at": getattr(e, "at", None)}


def _need(ok: bool, what: str) -> None:
    if not ok:
        raise ValueError(f"the probe passes {what}")


def _num(v: Any) -> bool:
    return isinstance(v, (int, float)) and not isinstance(v, bool)


def _segs(segs: Any) -> Any:
    _need(isinstance(segs, list) and all(isinstance(s, list) and len(s) == 3 and (s[0] is None or _num(s[0]))
                                         and (s[1] is None or _num(s[1])) and isinstance(s[2], str) for s in segs),
          "segments as [start, end, text] lists")
    # times are floats, as whisper.cpp's JSON gives them
    return [(None if s[0] is None else float(s[0]), None if s[1] is None else float(s[1]), s[2]) for s in segs]


def _strs(v: Any, what: str, none: bool = False) -> None:
    _need(isinstance(v, list) and all(isinstance(x, str) or (none and x is None) for x in v), what)


# ---- text.py
def clean(segs: Any, language: str) -> Any:
    return _plain(T.clean_segments(_segs(segs), language))


def collapse(text: str, keep: int) -> str:
    _need(isinstance(keep, int) and 0 <= keep <= 1000, "keep as a count")
    return T.collapse_repeats(text, keep)


def punctuate(text: str, language: str) -> str:
    return T.punctuate(text, language)


def annotations(text: str) -> str:
    return T.strip_annotations(text)


def hallucination(text: str) -> bool:
    return T.is_hallucination(text)


def key(text: str) -> str:
    return T.normalise_key(text)


def probe_language(texts: Any) -> Any:
    _strs(texts, "texts as a list of strings")
    return list(T.language_probe(texts))


def line_language(text: str) -> Any:
    return T.segment_language(text)


def hms(t: Any, ms: bool) -> str:
    _need(t is None or (_num(t) and abs(t) < 1e12), "a time in seconds or None")
    return T.hms(t, ms)


def srt(segs: Any) -> str:
    return T.to_srt(_segs(segs))


def parse_srt(text: str) -> Any:
    return _plain(T.parse_srt(text))


def srt_seconds(timing: str) -> Any:
    return list(T.srt_seconds(timing))


def chunks(line: str) -> Any:
    return list(T.chunks(line))


def dialog(segs: Any, speakers: Any, names: Any) -> str:
    _strs(speakers, "speakers as strings or None", none=True)
    _need(names is None or (isinstance(names, dict) and all(isinstance(v, str) for v in names.values())), "names")
    return T.to_dialog(_segs(segs), speakers, names)


def transcript_doc(src: str, segs: Any, speakers: Any, translations: Any, extra: Any) -> str:
    _strs(speakers, "speakers as strings or None", none=True)
    _need(translations is None or (isinstance(translations, list) and all(isinstance(x, str) for x in translations)),
          "translations")
    _need(extra is None or isinstance(extra, dict), "extra as a dict")
    return T.transcript_doc(Path(src), _segs(segs), speakers, translations, extra)


# ---- words.py
def tokens(text: str, min_len: int) -> Any:
    return W.tokens(text, min_len)


def norm(word: str) -> str:
    return W.norm(word)


def extra_stopwords(setting: str) -> Any:
    return sorted(W.extra_stopwords(setting))


def svg(words: Any, width: int, height: int, title: str) -> str:
    _need(isinstance(words, list) and all(isinstance(w, dict) and isinstance(w.get("word"), str)
                                          and isinstance(w.get("count"), int) and _num(w.get("weight", 0))
                                          for w in words), "words as {word, count, weight}")
    _need(isinstance(width, int) and isinstance(height, int) and 0 < width <= 4000 and 0 < height <= 4000, "a size")
    return W.svg(words, width, height, title)


# ---- rules.py
def rule_parse(text: str) -> Any:
    _start()
    try:
        return R.parse(text)
    except ValueError as e:
        return _error(e)


def rule_text(node: Any) -> Any:
    _start()
    try:
        return R.to_text(R.check(node))
    except (ValueError, TypeError) as e:
        return _error(e)


def rule_normalize(node: Any) -> Any:
    _start()
    try:
        return R.normalize(R.check(node))
    except (ValueError, TypeError) as e:
        return _error(e)


def rule_compile(node: Any, fts: bool, near: Any) -> Any:
    _need(near is None or (isinstance(near, dict) and all(isinstance(v, list) and all(isinstance(i, int) and
                                                                                   not isinstance(i, bool) for i in v)
                                                          for v in near.values())), "near as word -> ids")
    _start()
    try:
        c = R.compile_rule(node, fts=fts, near=near)
    except (ValueError, TypeError) as e:
        return _error(e)
    return {"sql": c.sql, "args": c.args, "collections": c.collections}


def rule_check(node: Any) -> Any:
    _start()
    try:
        return R.check(node)
    except (ValueError, TypeError) as e:
        return _error(e)


def rule_hint(node: Any, fts: bool) -> Any:
    _start()
    try:
        c = R.line_hint(node, fts)
    except (ValueError, TypeError) as e:
        return _error(e)
    return None if c is None else {"sql": c.sql, "args": c.args}


def rule_field(name: Any) -> Any:
    try:
        f = R.get_field(name)
    except ValueError as e:
        return _error(e)
    return {"name": f.name, "label": f.label, "type": f.type, "sql": f.sql, "group": f.group, "help": f.help,
            "line": f.line, "fts": f.fts, "many": f.many, "values": f.values, "unit": f.unit}


def rule_fields() -> Any:
    return R.describe_fields()


def rule_terms(v: Any) -> Any:
    try:
        return _plain(R.terms(v))
    except ValueError as e:
        return _error(e)


def rule_unknown(node: Any, known: Any) -> Any:
    _strs(known, "known as strings")
    return _plain(R.replace_unknown_fields(node, known))


def rule_custom(node: Any) -> Any:
    return R.custom_fields_in(node)


def rule_positive(node: Any) -> Any:
    return R.positive_words(node)


def search_parse(q: str) -> Any:
    return _plain(R.parse_search(q))


def search_plain(q: str) -> str:
    return R.plain_words(q)


def search_operators(q: str) -> bool:
    return R.has_operators(q)


def search_boolean(q: str) -> bool:
    return R.is_boolean(q)


def search_fts(words: Any) -> str:
    _strs(words, "words as strings")
    return R.search_fts(words)


def search_rule(q: str, filters: Any, date_from: str, date_to: str, min_minutes: Any, max_minutes: Any) -> Any:
    _need(filters is None or (isinstance(filters, dict) and all(isinstance(v, list) for v in filters.values())),
          "filters as name -> values")
    _need((min_minutes is None or _num(min_minutes)) and (max_minutes is None or _num(max_minutes)), "minutes")
    _start()
    return _plain(R.from_search(q, filters, date_from, date_to, min_minutes, max_minutes))


def when(text: str) -> Any:
    _start()
    try:
        return SEL.parse_when(text)
    except ValueError as e:
        return _error(e)
