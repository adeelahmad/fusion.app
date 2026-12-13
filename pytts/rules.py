"""Rules: which recordings belong to a collection, as conditions on anything the catalogue holds -
the recording and its result (name, folder, dates, length, language, status, people, audio
measurements, container tags, AI notes, other collections) and what was said (each line's
transcript, translation, speaker, language, time) - matched with regular expressions, keywords,
text, numbers and dates, combined with all / any / not, and line(...) groups whose conditions must
hold on one line together.

Stored as JSON:
    {"all": [{"field": "transcript", "op": "matches", "value": "budget|invoice"},
             {"any": [{"field": "duration", "op": ">", "value": "10m"},
                      {"field": "voice", "op": "is", "value": "Ali"}]},
             {"not": {"field": "folder", "op": "contains", "value": "Archive"}},
             {"line": {"all": [{"field": "speaker", "op": "is", "value": "Ali"},
                               {"field": "transcript", "op": "has", "value": "payment"}]}}]}
and written as text (the same rule):
    transcript ~ /budget|invoice/ and (duration > 10m or voice = Ali) and not folder contains Archive
    and line(speaker = Ali and transcript has payment)

A condition on what was said holds when one line of the recording matches ("at least N lines" for
more); its negative forms (not contains, !~, not has, ...) hold when no line does. Regular
expressions are Python's and ignore case unless written /.../c. `has` uses the full-text index:
whole words, matched as prefixes ("budg" finds budget); quoted words are phrases. Each rule
compiles to one SQL condition over `media m LEFT JOIN results r`."""

import datetime as _dt
import functools
import json
import re
import time
from dataclasses import dataclass, field as dfield
from typing import Any, Dict, List, Optional, Sequence, Tuple

Node = Dict[str, Any]


class RuleError(ValueError):
    """A rule that can't be used; `where` says which part (e.g. 'all.2.any.0'), `at` the column in text."""

    def __init__(self, message: str, where: str = "", at: Optional[int] = None):
        super().__init__(message)
        self.where, self.at = where, at


# --------------------------------------------------------------------------- #
# Fields
# --------------------------------------------------------------------------- #
@dataclass(frozen=True)
class Field:
    name: str
    label: str
    type: str                 # text | number | duration | size | date | bool
    sql: str = ""             # value expression (line fields: over segments `s`, voices `lv`)
    group: str = ""
    help: str = ""
    line: bool = False        # what was said: true for a recording when a line matches
    fts: Optional[str] = None  # full-text column for has / has any ("" = transcript and translation)
    many: str = ""            # many values per recording: EXISTS template, value is `x`, condition {cond}
    values: str = ""          # SQL listing the values in the catalogue (for pickers)
    unit: str = ""            # what a bare number means (duration: minutes, size: MB)


SAID, REC, RESULT, PEOPLE, MORE, MINE = "What was said", "Recording", "Transcription", "People", "More", "Your metadata"
_FIELDS = [
    Field("transcript", "Transcript", "text", "s.text", SAID, "a line of the transcript", line=True, fts="text"),
    Field("translation", "Translation", "text", "COALESCE(s.translation, '')", SAID, "a line's English translation",
          line=True, fts="translation"),
    Field("said", "Transcript or translation", "text", "(s.text || ' ' || COALESCE(s.translation, ''))", SAID,
          "a line, in either", line=True, fts=""),
    Field("speaker", "Speaker of the line", "text", "COALESCE(lv.name, s.speaker, '')", SAID,
          "who said the line (a named voice, or a label like S1)", line=True,
          values="SELECT DISTINCT name FROM voices ORDER BY auto, name"),
    Field("line_language", "Language of the line", "text", "COALESCE(s.language, '')", SAID, line=True,
          values="SELECT DISTINCT language FROM segments WHERE language IS NOT NULL ORDER BY 1"),
    Field("time", "Time in the recording", "duration", "s.t0", SAID, "when the line is said (5m = five minutes in)",
          line=True, unit="minutes"),
    Field("name", "File name", "text", "m.name", REC),
    Field("folder", "Folder", "text", "m.dir", REC, values="SELECT dir FROM media GROUP BY dir ORDER BY COUNT(*) DESC "
                                                           "LIMIT 60"),
    Field("path", "Full path", "text", "m.path", REC),
    Field("format", "Format", "text", "COALESCE(m.ext, '')", REC, "file extension, e.g. m4a",
          values="SELECT DISTINCT ext FROM media WHERE ext != '' ORDER BY 1"),
    Field("date", "Recorded", "date", "m.dated", REC, "when it was recorded (its own date tag, else the file's date)"),
    Field("added", "Found by pytts", "date", "m.first_seen", REC),
    Field("modified", "File modified", "date", "(m.mtime_ns / 1e9)", REC),
    Field("duration", "Length", "duration", "m.duration", REC, "10m, 1h30m, 1:30:00; a bare number is minutes",
          unit="minutes"),
    Field("size", "File size", "size", "m.size", REC, "20MB, 1.5G; a bare number is MB", unit="MB"),
    Field("video", "Has video", "bool", "COALESCE(m.has_video, 0)", REC),
    Field("tags", "Container tags", "text", "COALESCE(m.tags, '')", REC,
          "title, artist, comment... as written in the file (tags.title for one)"),
    Field("title", "Title", "text", "COALESCE(m.title, '')", MINE, "the title you gave it"),
    Field("description", "Description", "text", "COALESCE(m.description, '')", MINE),
    Field("notes", "Notes", "text", "(COALESCE(m.notes, '') || ' ' || COALESCE((SELECT group_concat(n.text, ' ') "
          "FROM notes n WHERE n.media_id = m.id), ''))", MINE, "your notes on it and on its lines"),
    Field("search", "Words anywhere", "words", "", MINE, "transcript, translation, title, notes, your fields, AI notes, "
          "earlier versions (fast, by the word index)", fts="*"),
    Field("anything", "Anything", "text", "(m.name || ' ' || COALESCE(m.title, '') || ' ' || COALESCE(m.description, '') "
          "|| ' ' || COALESCE(m.notes, '') || ' ' || COALESCE(r.transcript, '') || ' ' || COALESCE(r.translation, '') "
          "|| ' ' || COALESCE((SELECT group_concat(x.text, ' ') FROM extra_fts x WHERE x.media_id = m.id), ''))", MINE,
          "transcript, translation, metadata, your fields and notes, AI notes, earlier versions"),
    Field("status", "Status", "text", "CASE WHEN EXISTS (SELECT 1 FROM processing w WHERE w.path = m.path) THEN "
          "'in progress' ELSE COALESCE(r.kind, 'unprocessed') END", RESULT,
          "ok (completed), in progress (queued or being transcribed), failed, skipped, no speech, english, unprocessed",
          values="SELECT 'in progress' UNION SELECT DISTINCT COALESCE(kind, 'unprocessed') FROM results ORDER BY 1"),
    Field("language", "Language", "text", "COALESCE(r.language, '')", RESULT,
          values="SELECT DISTINCT language FROM results WHERE language IS NOT NULL ORDER BY 1"),
    Field("transcribed", "Transcribed", "date", "r.updated", RESULT, "when pytts last processed it"),
    Field("edited", "Edited by hand", "bool", "(r.edited IS NOT NULL)", RESULT),
    Field("translated", "Translated", "bool", "(COALESCE(r.translation, '') != '')", RESULT),
    Field("lines", "Lines", "number", "(SELECT COUNT(*) FROM segments x WHERE x.media_id = m.id)", RESULT),
    Field("words", "Words", "number", "(CASE WHEN COALESCE(r.transcript, '') = '' THEN 0 ELSE length(r.transcript) - "
          "length(replace(r.transcript, ' ', '')) + 1 END)", RESULT, "words in the transcript"),
    Field("urdu_share", "Urdu share", "number", "ROUND(r.urdu_share * 100, 1)", RESULT, "percent of Roman Urdu words"),
    Field("model", "Model", "text", "COALESCE(r.model, '')", RESULT, "the whisper model used",
          values="SELECT DISTINCT model FROM results WHERE model IS NOT NULL ORDER BY 1"),
    Field("voice", "Person in it", "text", many="EXISTS (SELECT 1 FROM speakers xs JOIN voices xv ON xv.id = xs.voice_id "
                                                "WHERE xs.media_id = m.id AND {cond})", sql="xv.name", group=PEOPLE,
          help="a named voice heard in the recording", values="SELECT DISTINCT name FROM voices ORDER BY auto, name"),
    Field("speakers", "Speakers", "number", "(SELECT COUNT(*) FROM speakers x WHERE x.media_id = m.id)", PEOPLE,
          "how many people speak"),
    Field("ai_notes", "AI notes", "text", many="EXISTS (SELECT 1 FROM ai_docs xd WHERE xd.media_id = m.id AND {cond})",
          sql="COALESCE(xd.content, '')", group=MORE, help="summaries and notes made for the recording"),
    Field("collection", "In collection", "text",
          many="EXISTS (SELECT 1 FROM collection_members xm JOIN collections xc ON xc.id = xm.collection_id "
               "WHERE xm.media_id = m.id AND {cond})", sql="xc.name", group=MORE,
          values="SELECT name FROM collections ORDER BY name COLLATE NOCASE"),
    Field("views", "Views", "number", "(SELECT COUNT(*) FROM activity a WHERE a.media_id = m.id AND a.action = 'view')",
          MORE, "times its page was opened (with activity on)"),
    Field("viewed", "Last viewed", "date", "(SELECT MAX(a.at) FROM activity a WHERE a.media_id = m.id AND a.action = 'view')",
          MORE, "when its page was last opened"),
    Field("codec", "Audio codec", "text", "COALESCE(m.codec, '')", MORE),
    Field("sample_rate", "Sample rate", "number", "m.sample_rate", MORE, "Hz"),
    Field("bit_rate", "Bit rate", "number", "(m.bit_rate / 1000.0)", MORE, "kbit/s"),
    Field("channels", "Channels", "text", "COALESCE(m.channels, '')", MORE),
]
FIELDS: Dict[str, Field] = {f.name: f for f in _FIELDS}
ALIASES = {"text": "transcript", "said_or_translated": "said", "person": "voice", "people": "voice", "who": "speaker",
           "file": "name", "filename": "name", "dir": "folder", "ext": "format", "length": "duration",
           "recorded": "date", "kind": "status", "lang": "language", "note": "notes", "ai": "ai_notes", "summary": "ai_notes", "in": "collection"}
# measurements and settings kept as JSON: quality.snr_db > 15, tags.title contains interview
JSON_COLUMNS = {"quality": "r.quality", "speech": "r.speech", "restore": "r.restore", "timings": "r.timings",
                "settings": "r.settings", "outputs": "r.outputs", "tags": "m.tags", "archive": "m.archive"}


def get_field(name: str) -> Field:
    raw = str(name or "").strip()
    key = raw.lower()
    key = ALIASES.get(key, key)
    if key in FIELDS:
        return FIELDS[key]
    head, dot, rest = raw.partition(".")
    if dot and head.lower() in ("field", "fields") and rest.strip():
        # one of your fields; tags lists stay JSON (so "contains" finds a tag), other values are unquoted
        name = rest.strip().replace("'", "''")
        sql = ("(SELECT CASE WHEN json_valid(fv.value) AND json_type(fv.value) NOT IN ('array', 'object') "
               "THEN json_extract(fv.value, '$') ELSE fv.value END FROM field_values fv JOIN fields f ON "
               f"f.id = fv.field_id WHERE fv.media_id = m.id AND f.name = '{name}' COLLATE NOCASE)")
        return Field(raw, rest.strip(), "json", sql, MINE, values=f"SELECT DISTINCT CASE WHEN json_valid(fv.value) AND "
                     f"json_type(fv.value) NOT IN ('array', 'object') THEN json_extract(fv.value, '$') ELSE fv.value END "
                     f"FROM field_values fv JOIN fields f ON f.id = fv.field_id WHERE f.name = '{name}' COLLATE NOCASE "
                     f"LIMIT 60")
    if dot and head.lower() in JSON_COLUMNS and re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.\-]*", rest):
        path = "$." + ".".join(f'"{p}"' for p in rest.split("."))
        return Field(raw, raw, "json", f"json_extract({JSON_COLUMNS[head.lower()]}, '{path}')", MORE)
    raise RuleError(f"unknown field {raw!r}: {', '.join(FIELDS)} (or field.<your field>, quality.<key>, tags.<key>, ...)")


# --------------------------------------------------------------------------- #
# Operators
# --------------------------------------------------------------------------- #
TEXT_OPS = ["contains", "not contains", "matches", "not matches", "has", "has any", "not has", "is", "is not", "in",
            "not in", "starts with", "ends with", "is empty", "is set"]
NUMBER_OPS = ["=", "!=", ">", ">=", "<", "<=", "between", "is empty", "is set"]
DATE_OPS = ["on", "after", "before", "until", "between", "within", "not within", "is empty", "is set"]
BOOL_OPS = ["is true", "is false"]
OPS_BY_TYPE = {"words": ["has", "has any", "not has", "not has any"],
               "text": TEXT_OPS, "number": NUMBER_OPS, "duration": NUMBER_OPS, "size": NUMBER_OPS, "date": DATE_OPS,
               "bool": BOOL_OPS, "json": TEXT_OPS + [o for o in NUMBER_OPS if o not in TEXT_OPS]}
OP_LABELS = {"contains": "contains", "not contains": "doesn't contain", "matches": "matches the pattern",
             "not matches": "doesn't match the pattern", "has": "has the words", "has any": "has any of the words",
             "not has": "doesn't have the words", "is": "is", "is not": "isn't", "in": "is one of",
             "not in": "is none of", "starts with": "starts with", "ends with": "ends with", "is empty": "is empty",
             "is set": "isn't empty", "=": "=", "!=": "≠", ">": ">", ">=": "≥", "<": "<", "<=": "≤",
             "between": "between", "on": "on", "after": "on or after", "before": "before", "until": "up to and on",
             "within": "in the last", "not within": "not in the last", "is true": "yes", "is false": "no",
             "not has any": "has none of the words"}
NO_VALUE = {"is empty", "is set", "is true", "is false"}
NEGATIVE = {"not contains": "contains", "not matches": "matches", "not has": "has", "is not": "is", "not in": "in"}
_OP_ALIASES = {"~": "matches", "!~": "not matches", "==": "is", "=~": "matches", "regex": "matches",
               "not regex": "not matches", "equals": "is", "not equals": "is not", "since": "after",
               "older than": "not within", "includes": "contains", "doesn't contain": "not contains",
               "has all": "has", "any of": "has any", "one of": "in", "none of": "not in", "not has any": "not has any"}


def _op(op: str, f: Field) -> str:
    o = " ".join(str(op or "").lower().split())
    o = _OP_ALIASES.get(o, o)
    t = f.type
    if t in ("number", "duration", "size", "json") and o in ("is", "is not"):
        o = "=" if o == "is" else "!="
    if t == "text" and o in ("=", "!="):
        o = "is" if o == "=" else "is not"
    if t == "date":
        o = {">": "after", ">=": "after", "<": "before", "<=": "until", "=": "on", "is": "on"}.get(o, o)
    if t == "bool" and o in ("is", "=", "is not", "!="):
        raise RuleError(f"{f.name}: use 'is true' / 'is false' (or just '{f.name}' / 'not {f.name}')")
    allowed = OPS_BY_TYPE[t] + (["not has any"] if t in ("text", "json") else [])
    if o not in allowed:
        raise RuleError(f"{f.name} can't use {op!r}: {', '.join(OPS_BY_TYPE[t])}")
    return o


# --------------------------------------------------------------------------- #
# Values
# --------------------------------------------------------------------------- #
def _seconds(v: Any, unit: str) -> float:
    from .select import parse_seconds
    if isinstance(v, (int, float)) and not isinstance(v, bool):
        return float(v) * (60 if unit == "minutes" else 1)
    return parse_seconds(str(v), default_unit="m" if unit == "minutes" else "s")


def _bytes(v: Any) -> float:
    from .select import parse_size
    if isinstance(v, (int, float)) and not isinstance(v, bool):
        return float(v) * 1e6
    t = str(v).strip()
    return float(t) * 1e6 if re.fullmatch(r"[\d.]+", t) else float(parse_size(t))


def _number(v: Any) -> float:
    try:
        return float(v)
    except (TypeError, ValueError):
        raise RuleError(f"{v!r} isn't a number") from None


def _span(v: Any) -> Tuple[float, float]:
    """A date as [start, end): a day, a month (2024-05), a year (2024), an exact time, or today/yesterday/30d."""
    from .select import parse_when
    t = str(v).strip()
    try:
        start = parse_when(t)
    except ValueError as e:
        raise RuleError(str(e)) from None
    d = _dt.datetime.fromtimestamp(start)
    if re.fullmatch(r"\d{4}", t):
        end = d.replace(year=d.year + 1)
    elif re.fullmatch(r"\d{4}-\d{2}", t):
        end = d.replace(year=d.year + (d.month == 12), month=d.month % 12 + 1)
    elif re.fullmatch(r"\d{4}-\d{2}-\d{2}", t) or t.lower() in ("today", "yesterday"):
        end = d + _dt.timedelta(days=1)
    else:
        return start, start + 1
    return start, end.timestamp()


def _age(v: Any) -> float:
    from .select import parse_seconds
    try:
        return parse_seconds(str(v), default_unit="d")
    except ValueError:
        raise RuleError(f"{v!r}: use an age like 30d, 2w, 6mo, 1y") from None


def _list(v: Any) -> List[str]:
    if isinstance(v, (list, tuple)):
        out = [str(x) for x in v]
    else:
        out = [x.strip() for x in re.split(r"[,\n]", str(v or ""))]
    out = [x for x in out if x != ""]
    if not out:
        raise RuleError("give at least one value")
    return out


def _pair(v: Any) -> Tuple[Any, Any]:
    if isinstance(v, (list, tuple)) and len(v) == 2:
        return v[0], v[1]
    parts = re.split(r"\s*(?:,|\band\b|\.\.|–)\s*", str(v or "").strip())
    if len(parts) == 2 and all(parts):
        return parts[0], parts[1]
    raise RuleError(f"between needs two values (e.g. [5m, 30m]), not {v!r}")


@functools.lru_cache(maxsize=512)
def _rx(pattern: str, flags: int):
    return re.compile(pattern, flags)


def regexp(pattern: Optional[str], value: Optional[str], ignore_case: int) -> int:
    """SQL pytts_re(pattern, value, ignore_case): 1 when the Python regular expression is found in value."""
    if value is None or pattern is None:
        return 0
    try:
        return 1 if _rx(pattern, re.I if ignore_case else 0).search(str(value)) else 0
    except re.error:
        return 0


def _pattern(v: Any) -> str:
    p = str(v if v is not None else "")
    if not p:
        raise RuleError("an empty pattern matches everything")
    try:
        re.compile(p)
    except re.error as e:
        raise RuleError(f"pattern /{p}/: {e}") from None
    return p


def terms(v: Any) -> List[Tuple[str, bool]]:
    """Words and "quoted phrases" -> [(text, is_phrase)]."""
    out = []
    for m in re.finditer(r'"([^"]*)"|(\S+)', str(v or "")):
        if m.group(1) is not None:
            if m.group(1).strip():
                out.append((" ".join(m.group(1).split()), True))
        else:
            w = m.group(2).strip("'*")
            if w:
                out.append((w, False))
    if not out:
        raise RuleError("give at least one word")
    return out


def _fts_term(text: str, phrase: bool, column: Optional[str]) -> str:
    q = '"' + text.replace('"', '""') + '"' + ("" if phrase else "*")
    return f"{column} : {q}" if column else q


# --------------------------------------------------------------------------- #
# Compiling to SQL
# --------------------------------------------------------------------------- #
LINE_FROM = ("FROM segments s LEFT JOIN speakers lsp ON lsp.media_id = s.media_id AND lsp.label = s.speaker "
             "LEFT JOIN voices lv ON lv.id = lsp.voice_id WHERE s.media_id = m.id")


@dataclass
class Compiled:
    sql: str
    args: List[Any] = dfield(default_factory=list)
    collections: List[str] = dfield(default_factory=list)  # other collections it reads (refresh those first)


class Compiler:
    def __init__(self, fts: bool = True, now: Optional[float] = None, near: Optional[Dict[str, List[int]]] = None):
        self.fts, self.now = fts, time.time() if now is None else now
        self.args: List[Any] = []
        self.collections: List[str] = []
        self.near = {k.lower(): v for k, v in (near or {}).items()}  # word -> recordings with it spelled otherwise (Sonic)

    def compile(self, node: Optional[Node]) -> Compiled:
        sql = self.node(node, "file", "") if node else "1"
        return Compiled(sql, self.args, self.collections)

    # ---- groups
    def node(self, node: Any, scope: str, where: str) -> str:
        if not isinstance(node, dict):
            raise RuleError("expected a condition or a group", where)
        for key, glue, none in (("all", " AND ", "1"), ("any", " OR ", "0")):
            if key in node:
                kids = node[key]
                if not isinstance(kids, list):
                    raise RuleError(f"'{key}' takes a list", where)
                parts = [self.node(k, scope, f"{where}.{key}.{i}".lstrip(".")) for i, k in enumerate(kids)]
                return f"({glue.join(parts)})" if parts else none
        if "not" in node:
            return f"(NOT {self.node(node['not'], scope, (where + '.not').lstrip('.'))})"
        if "line" in node:
            if scope == "line":
                raise RuleError("line(...) can't be inside another line(...)", where)
            inner = self.node(node["line"], "line", (where + ".line").lstrip("."))
            return self._lines(inner, node.get("min"), where)
        if "field" in node:
            try:
                return self.cond(node, scope)
            except RuleError as e:
                raise RuleError(str(e), where) from None
        raise RuleError("expected all / any / not / line, or a field", where)

    def _lines(self, cond: str, minimum: Any, where: str = "") -> str:
        try:
            n = int(minimum or 1)
        except (TypeError, ValueError):
            raise RuleError(f"'at least' takes a number, not {minimum!r}", where) from None
        if n > 1:
            return f"((SELECT COUNT(*) {LINE_FROM} AND {cond}) >= {n})"
        return f"EXISTS (SELECT 1 {LINE_FROM} AND {cond})"

    # ---- one condition
    def cond(self, c: Node, scope: str) -> str:
        f = get_field(c.get("field"))
        op = _op(c.get("op", "is set" if f.type != "bool" else "is true"), f)
        value = c.get("value")
        if op not in NO_VALUE and (value is None or value == "" or value == []):
            raise RuleError(f"{f.name} {op}: what value?")
        if f.name == "collection" and op in ("is", "in"):
            self.collections += [value] if op == "is" else _list(value)
        elif f.name == "collection":
            self.collections.append("*")
        if f.fts == "*":
            if op not in OPS_BY_TYPE["words"]:
                raise RuleError(f"words anywhere: has, has any, not has (not {op})")
            pos = self._fts_all("has any" if "any" in op else "has", value)
            return f"(NOT {pos})" if op.startswith("not") else pos
        negative = NEGATIVE.get(op) or ("has any" if op == "not has any" else None)
        if f.line and scope == "file":
            if op in ("has", "has any", "not has", "not has any") and self.fts and f.fts is not None:
                pos = self._fts_file(f, "has any" if "any" in op else "has", value, c.get("min"))
                return f"(NOT {pos})" if op.startswith("not") else pos
            if negative:  # "transcript doesn't contain x": no line contains it
                return f"(NOT {self._lines(self.expr(f, negative, value, c), None)})"
            return self._lines(self.expr(f, op, value, c), c.get("min"))
        if f.many:
            if negative:
                return f"(NOT {f.many.format(cond=self.expr(f, negative, value, c))})"
            if op == "is empty":
                return f"(NOT {f.many.format(cond=self.expr(f, 'is set', None, c))})"
            return f.many.format(cond=self.expr(f, op, value, c))
        if negative and op != "is not" and op != "not in":
            return f"(NOT {self.expr(f, negative, value, c)})"
        return self.expr(f, op, value, c)

    def _fts_all(self, op: str, value: Any) -> str:
        """Words anywhere about a recording: its lines (transcript and translation) and everything else indexed."""
        ts = terms(value)
        if not self.fts:
            hay = ("LOWER(m.name || ' ' || COALESCE(m.title, '') || ' ' || COALESCE(m.description, '') || ' ' || "
                   "COALESCE(m.notes, '') || ' ' || COALESCE(r.transcript, '') || ' ' || COALESCE(r.translation, ''))")
            parts = []
            for t, _ in ts:
                self.args.append(f"%{t.lower()}%")
                parts.append(f"{hay} LIKE ?")
            return "(" + (" OR " if op == "has any" else " AND ").join(parts) + ")"
        sub = ("SELECT s.media_id FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid WHERE segments_fts "
               "MATCH ? UNION SELECT CAST(media_id AS INTEGER) FROM extra_fts WHERE extra_fts MATCH ?")

        def near(t: str, p: bool) -> str:
            ids = None if p else self.near.get(t.lower())
            if not ids:
                return ""
            self.args.append(json.dumps(ids))
            return " OR m.id IN (SELECT value FROM json_each(?))"
        if op == "has any":
            q = " OR ".join(_fts_term(t, p, None) for t, p in ts)
            self.args += [q, q]
            return f"(m.id IN ({sub})" + "".join(near(t, p) for t, p in ts) + ")"
        parts = []
        for t, p in ts:
            q = _fts_term(t, p, None)
            self.args += [q, q]
            parts.append(f"(m.id IN ({sub}){near(t, p)})")
        return "(" + " AND ".join(parts) + ")"

    def _fts_file(self, f: Field, op: str, value: Any, minimum: Any) -> str:
        """has / has any over the full-text index (fast); `has` wants every word somewhere in the recording."""
        col = f.fts or None
        ts = terms(value)
        sub = "SELECT s.media_id FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid WHERE segments_fts MATCH ?"
        if minimum and int(minimum) > 1:  # lines that each have the words
            self.args.append((" OR " if op == "has any" else " AND ").join(_fts_term(t, p, col) for t, p in ts))
            return (f"((SELECT COUNT(*) FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid "
                    f"WHERE segments_fts MATCH ? AND s.media_id = m.id) >= {int(minimum)})")
        if op == "has any":
            self.args.append(" OR ".join(_fts_term(t, p, col) for t, p in ts))
            return f"m.id IN ({sub})"
        parts = []
        for t, p in ts:
            self.args.append(_fts_term(t, p, col))
            parts.append(f"m.id IN ({sub})")
        return "(" + " AND ".join(parts) + ")"

    def expr(self, f: Field, op: str, value: Any, c: Node) -> str:
        """The positive condition on the field's value expression (one line, one recording, one row)."""
        x = f.sql
        a = self.args
        t = f.type
        if op in ("is empty", "is set"):
            empty = f"({x} IS NULL OR CAST({x} AS TEXT) = '')"
            return empty if op == "is empty" else f"(NOT {empty})"
        if t == "bool":
            return f"(COALESCE({x}, 0) {'!=' if op == 'is true' else '='} 0)"
        if t == "date":
            if op in ("within", "not within"):
                a.append(self.now - _age(value))
                return f"({x} {'>=' if op == 'within' else '<'} ?)"
            if op == "between":
                lo, hi = _pair(value)
                a += [_span(lo)[0], _span(hi)[1]]
                return f"({x} >= ? AND {x} < ?)"
            start, end = _span(value)
            if op == "on":
                a += [start, end]
                return f"({x} >= ? AND {x} < ?)"
            a.append(start if op in ("after", "before") else end)
            return f"({x} {'>=' if op == 'after' else '<'} ?)"
        numeric = op in ("=", "!=", ">", ">=", "<", "<=", "between")
        if t in ("number", "duration", "size") or (t == "json" and numeric):
            conv = {"duration": lambda v: _seconds(v, f.unit), "size": _bytes}.get(t, _number)
            try:
                if op == "between":
                    lo, hi = _pair(value)
                    a += [conv(lo), conv(hi)]
                    return f"(CAST({x} AS REAL) BETWEEN ? AND ?)"
                a.append(conv(value))
            except ValueError as e:
                raise RuleError(f"{f.name}: {e}") from None
            sym = {"=": "=", "!=": "!="}.get(op, op)
            if op in ("=", "!=") and t in ("duration", "size"):  # lengths and sizes are never exact: within 1 %
                a.append(max(abs(a[-1]) * 0.01, 1.0))
                return f"({'NOT ' if op == '!=' else ''}abs(CAST({x} AS REAL) - ?) <= ?)"
            return f"(CAST({x} AS REAL) {sym} ?)"
        # text (and json read as text)
        x = f"CAST({x} AS TEXT)" if t == "json" else x
        if op == "contains":
            a.append(str(value))
            return f"(instr(lower({x}), lower(?)) > 0)"
        if op in ("is", "is not"):
            a.append(str(value))
            return f"(lower({x}) {'=' if op == 'is' else '!='} lower(?))"
        if op in ("in", "not in"):
            vals = _list(value)
            a += vals
            return f"(lower({x}) {'IN' if op == 'in' else 'NOT IN'} ({', '.join('lower(?)' for _ in vals)}))"
        if op in ("starts with", "ends with"):
            v = str(value).lower()
            a += [len(v), v] if op == "starts with" else [-len(v), v]
            return f"(substr(lower({x}), {'1, ?' if op == 'starts with' else '?'}) = ?)"
        if op == "matches":
            a += [_pattern(value), 0 if c.get("case") else 1]
            return f"(pytts_re(?, {x}, ?) = 1)"
        if op in ("has", "has any"):
            ts = terms(value)
            if f.line and f.fts is not None and self.fts:  # one line, through the index
                col = f.fts or None
                a.append((" OR " if op == "has any" else " AND ").join(_fts_term(w, p, col) for w, p in ts))
                return "(s.id IN (SELECT rowid FROM segments_fts WHERE segments_fts MATCH ?))"
            parts = []
            for w, phrase in ts:  # whole words (prefix), as the index would
                a += [r"(?<!\w)" + re.escape(w) + ("" if phrase else r"\w*"), 1]
                parts.append(f"(pytts_re(?, {x}, ?) = 1)")
            return "(" + (" OR " if op == "has any" else " AND ").join(parts) + ")"
        raise RuleError(f"{f.name} can't use {op!r}")


def compile_rule(node: Optional[Node], fts: bool = True, now: Optional[float] = None,
                 near: Optional[Dict[str, List[int]]] = None) -> Compiled:
    """The rule as SQL. near: for words anywhere, the recordings Sonic found them in spelled another way (they
    count as having the word)."""
    return Compiler(fts, now, near).compile(node)


def check(node: Optional[Node]) -> Optional[Node]:
    """The rule, if it compiles (else RuleError saying where)."""
    if node is None:
        return None
    if isinstance(node, str):
        node = parse(node)
    compile_rule(node)
    return node


def line_hint(node: Optional[Node], fts: bool = True) -> Optional[Compiled]:
    """A condition on one line that's true for the lines that made a recording match (the positive
    conditions on what was said, any of them): to show why it's in."""
    conds: List[Node] = []

    def walk(n: Any, negated: bool) -> None:
        if not isinstance(n, dict):
            return
        for key in ("all", "any"):
            for k in n.get(key, []) if isinstance(n.get(key), list) else []:
                walk(k, negated)
        if "not" in n:
            walk(n["not"], not negated)
        if "line" in n and not negated:
            conds.append({"line": n["line"]})
        if "field" in n and not negated:
            try:
                f = get_field(n["field"])
                op = _op(n.get("op", ""), f)
            except RuleError:
                return
            if f.line and op not in NEGATIVE and op not in ("is empty", "not has any"):
                conds.append(n)
            elif f.fts == "*" and op in ("has", "has any"):
                conds.append({"field": "said", "op": "has any", "value": n.get("value")})
    walk(node, False)
    if not conds:
        return None
    comp = Compiler(fts)
    parts = []
    for c in conds:
        parts.append(comp.node(c["line"], "line", "") if "line" in c else comp.cond(c, "line"))
    return Compiled("(" + " OR ".join(parts) + ")", comp.args)


# --------------------------------------------------------------------------- #
# Text form: parse and write
# --------------------------------------------------------------------------- #
KEYWORDS = {"and", "or", "not", "line", "in", "contains", "has", "any", "is", "empty", "set", "true", "false",
            "starts", "ends", "with", "matches", "before", "after", "since", "until", "on", "within", "between",
            "at", "least", "lines", "times"}


class _Parser:
    def __init__(self, text: str):
        self.s, self.i = text, 0

    # ---- scanning
    def ws(self) -> None:
        while self.i < len(self.s) and self.s[self.i].isspace():
            self.i += 1

    def eof(self) -> bool:
        self.ws()
        return self.i >= len(self.s)

    def err(self, msg: str) -> RuleError:
        return RuleError(f"{msg} (at {self.i + 1}: {self.s[self.i:self.i + 24]!r})" if self.i < len(self.s)
                         else f"{msg} (at the end)", at=self.i)

    def peek_word(self) -> str:
        self.ws()
        m = re.compile(r"[A-Za-z_][\w.\-']*").match(self.s, self.i)
        return m.group(0) if m else ""

    def kw(self, *words: str) -> bool:
        """Consume these keywords if they come next."""
        save = self.i
        for w in words:
            self.ws()
            m = re.compile(r"[A-Za-z']+").match(self.s, self.i)
            if not m or m.group(0).lower() != w:
                self.i = save
                return False
            self.i = m.end()
        return True

    def sym(self, ch: str) -> bool:
        self.ws()
        if self.s.startswith(ch, self.i):
            self.i += len(ch)
            return True
        return False

    def expect(self, ch: str) -> None:
        if not self.sym(ch):
            raise self.err(f"expected {ch!r}")

    # ---- grammar
    def rule(self) -> Node:
        node = self.any_()
        if not self.eof():
            raise self.err("expected 'and', 'or' or the end")
        return node

    def any_(self) -> Node:
        kids = [self.all_()]
        while self.kw("or"):
            kids.append(self.all_())
        return kids[0] if len(kids) == 1 else {"any": kids}

    def all_(self) -> Node:
        kids = [self.unary()]
        while self.kw("and"):
            kids.append(self.unary())
        return kids[0] if len(kids) == 1 else {"all": kids}

    def unary(self) -> Node:
        if self.kw("not"):
            return {"not": self.unary()}
        if self.sym("("):
            node = self.any_()
            self.expect(")")
            return node
        save = self.i
        if self.kw("line") and self.sym("("):
            node: Node = {"line": self.any_()}
            self.expect(")")
            n = self.at_least()
            if n:
                node["min"] = n
            return node
        self.i = save
        return self.condition()

    def at_least(self) -> Optional[int]:
        if self.kw("at", "least"):
            self.ws()
            m = re.compile(r"\d+").match(self.s, self.i)
            if not m:
                raise self.err("'at least' needs a number")
            self.i = m.end()
            self.kw("lines") or self.kw("times") or self.kw("line") or self.kw("time")
            return int(m.group(0))
        return None

    def condition(self) -> Node:
        self.ws()
        start = self.i
        name = self.peek_word()
        if not name or name.lower() in KEYWORDS - {"in"}:
            raise self.err("expected a field (transcript, speaker, duration, date, ...)")
        self.i += len(name)
        try:
            f = get_field(name)
        except RuleError as e:
            raise RuleError(str(e), at=start) from None
        if self.eof() or self.s.startswith(")", self.i) or self.peek_word().lower() in ("and", "or"):
            if f.type == "bool":
                return {"field": f.name if f.name in FIELDS else name, "op": "is true"}
            raise self.err(f"what about {name}? (e.g. {name} contains ..., {name} ~ /.../)")
        op = self.operator()
        node: Node = {"field": f.name if f.name in FIELDS else name, "op": op}
        if op not in NO_VALUE:
            if op == "between":
                lo = self.value(False)
                if not (self.kw("and") or self.sym(",")):
                    raise self.err("between ... and ...")
                node["value"] = [lo, self.value(False)]
            elif op in ("in", "not in"):
                node["value"] = self.list_()
            elif op in ("has", "has any", "not has", "not has any"):
                node["value"] = self.words()
            else:
                regex = op in ("matches", "not matches")
                v = self.value(regex)
                if isinstance(v, tuple):  # /pattern/flags
                    node["value"] = v[0]
                    if "c" in v[1]:
                        node["case"] = True
                else:
                    node["value"] = v
        n = self.at_least()
        if n:
            node["min"] = n
        word = self.peek_word()
        if word and word.lower() not in ("and", "or") and not self.eof():
            raise self.err("put a value of several words in quotes")
        return node

    def words(self) -> str:
        """The words after has / has any: up to and / or / ) / 'at least' / the end; "quoted" = a phrase."""
        out = []
        while True:
            self.ws()
            if self.i >= len(self.s) or self.s[self.i] == ")":
                break
            w = self.peek_word().lower()
            if w in ("and", "or") or (w == "at" and re.compile(r"at\s+least\b", re.I).match(self.s, self.i)):
                break
            if self.s[self.i] in "\"'":
                out.append('"' + str(self.value(False)) + '"')
            else:
                m = re.compile(r"[^\s()]+").match(self.s, self.i)
                self.i = m.end()
                out.append(m.group(0))
        if not out:
            raise self.err("which words?")
        return " ".join(out)

    def operator(self) -> str:
        self.ws()
        for sym_, op in (("!~", "not matches"), ("=~", "matches"), ("~", "matches"), (">=", ">="), ("<=", "<="),
                         ("!=", "!="), ("==", "is"), ("=", "is"), (">", ">"), ("<", "<")):
            if self.s.startswith(sym_, self.i):
                self.i += len(sym_)
                return op
        neg = self.kw("not") or self.kw("doesn't") or self.kw("does", "not")
        phrases = [(("contains",), "contains"), (("contain",), "contains"), (("matches",), "matches"),
                   (("match",), "matches"), (("has", "any"), "has any"), (("has",), "has"), (("have", "any"), "has any"),
                   (("have",), "has"), (("starts", "with"), "starts with"), (("ends", "with"), "ends with"),
                   (("in",), "in"), (("before",), "before"), (("after",), "after"), (("since",), "after"),
                   (("until",), "until"), (("on",), "on"), (("within",), "within"), (("between",), "between")]
        if not neg and self.kw("is"):
            if self.kw("not"):
                for w, op in (("empty", "is set"), ("set", "is empty"), ("true", "is false"), ("false", "is true")):
                    if self.kw(w):
                        return op
                return "is not"
            for w in ("empty", "set", "true", "false"):
                if self.kw(w):
                    return f"is {w}"
            return "is"
        for words, op in phrases:
            if self.kw(*words):
                if not neg:
                    return op
                neg_op = {"contains": "not contains", "matches": "not matches", "has": "not has",
                          "has any": "not has any", "in": "not in", "within": "not within"}.get(op)
                if not neg_op:
                    raise self.err(f"'not {op}' isn't available: put not before the condition")
                return neg_op
        raise self.err("expected an operator (contains, ~, has, is, =, >, <, in, before, after, within, between, ...)")

    def value(self, regex: bool):
        self.ws()
        s, i = self.s, self.i
        if i >= len(s):
            raise self.err("expected a value")
        if regex and s[i] == "/":
            j = i + 1
            buf = []
            while j < len(s) and s[j] != "/":
                if s[j] == "\\" and j + 1 < len(s) and s[j + 1] == "/":
                    buf.append("/")
                    j += 2
                    continue
                buf.append(s[j])
                j += 1
            if j >= len(s):
                raise self.err("a /pattern/ needs its closing /")
            m = re.compile(r"[a-z]*").match(s, j + 1)
            self.i = m.end()
            return ("".join(buf), m.group(0))
        if s[i] in "\"'":
            q, j, buf = s[i], i + 1, []
            while j < len(s) and s[j] != q:
                if s[j] == "\\" and j + 1 < len(s):
                    buf.append(s[j + 1])
                    j += 2
                    continue
                buf.append(s[j])
                j += 1
            if j >= len(s):
                raise self.err("missing closing quote")
            self.i = j + 1
            return "".join(buf)
        m = re.compile(r"[^\s()\[\],]+").match(s, i)
        if not m:
            raise self.err("expected a value")
        self.i = m.end()
        return m.group(0)

    def list_(self) -> List[str]:
        if self.sym("[") or self.sym("("):
            close = "]" if self.s[self.i - 1] == "[" else ")"
            out = []
            while True:
                out.append(str(self.value(False)))
                if self.sym(close):
                    return out
                self.expect(",")
        out = [str(self.value(False))]
        while self.sym(","):
            out.append(str(self.value(False)))
        return out


def parse(text: str) -> Optional[Node]:
    """Text -> rule (None for empty text). Raises RuleError with the position."""
    if not str(text or "").strip():
        return None
    p = _Parser(str(text))
    node = p.rule()
    # `has "car payment"` keeps its quotes: the quotes make it a phrase
    return node


def _quote(v: Any) -> str:
    s = str(v)
    if s and re.fullmatch(r"[^\s()\[\],\"'/=<>!~]+", s) and s.lower() not in KEYWORDS:
        return s
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"') + '"'


def to_text(node: Optional[Node]) -> str:
    """Rule -> text that parse() reads back."""
    if not node:
        return ""

    def go(n: Node, parent: str) -> str:
        if "all" in n or "any" in n:
            key = "all" if "all" in n else "any"
            kids = n[key]
            if not kids:
                return "(not line(transcript is set and transcript is empty))" if key == "any" else "duration is set or duration is empty"
            if len(kids) == 1:
                return go(kids[0], parent)
            out = f" {'and' if key == 'all' else 'or'} ".join(go(k, key) for k in kids)
            return f"({out})" if parent in ("not",) or (parent == "all" and key == "any") else out
        if "not" in n:
            return "not " + go(n["not"], "not")
        if "line" in n:
            out = f"line({go(n['line'], 'line')})"
            return out + (f" at least {int(n['min'])} lines" if n.get("min") and int(n["min"]) > 1 else "")
        f, op, v = n.get("field", ""), n.get("op", ""), n.get("value")
        try:
            fld = get_field(f)
            op = _op(op, fld)
        except RuleError:
            fld = None
        if fld is not None and fld.type == "bool":
            return f if op == "is true" else f"not {f}"
        if op in NO_VALUE:
            text = f"{f} {op}"
        elif op in ("matches", "not matches"):
            sym_ = "~" if op == "matches" else "!~"
            text = f"{f} {sym_} /{str(v).replace('/', chr(92) + '/')}/{'c' if n.get('case') else ''}"
        elif op == "between":
            lo, hi = _pair(v)
            text = f"{f} between {_quote(lo)} and {_quote(hi)}"
        elif op in ("in", "not in"):
            text = f"{f} {op} [{', '.join(_quote(x) for x in _list(v))}]"
        elif op in ("has", "has any", "not has", "not has any"):
            text = f"{f} {op} " + " ".join(f'"{t}"' if phrase or t.lower() in KEYWORDS else t for t, phrase in terms(v))
        else:
            text = f"{f} {op} {_quote(v)}"
        if n.get("min") and int(n["min"]) > 1:
            text += f" at least {int(n['min'])} lines"
        return text
    return go(node, "")


def normalize(node: Optional[Node]) -> Optional[Node]:
    """Flatten nested all/all and any/any, drop one-item groups (for comparing rules)."""
    if not node:
        return None
    if "all" in node or "any" in node:
        key = "all" if "all" in node else "any"
        kids: List[Node] = []
        for k in node[key]:
            k = normalize(k)
            if k is None:
                continue
            kids += k[key] if key in k else [k]
        return kids[0] if len(kids) == 1 else {key: kids}
    if "not" in node:
        return {"not": normalize(node["not"])}
    if "line" in node:
        out = {"line": normalize(node["line"])}
        if node.get("min") and int(node["min"]) > 1:
            out["min"] = int(node["min"])
        return out
    out = {k: node[k] for k in ("field", "op", "value", "case", "min") if k in node and node[k] not in (None, False)}
    if out.get("min") in (1, "1"):
        out.pop("min")
    return out


def describe_fields(values: Optional[Dict[str, List[str]]] = None) -> List[Dict[str, Any]]:
    """Fields and their operators, for a rule builder."""
    out = []
    for f in _FIELDS:
        out.append({"name": f.name, "label": f.label, "type": f.type, "group": f.group, "help": f.help, "line": f.line,
                    "unit": f.unit, "ops": [{"op": o, "label": OP_LABELS[o], "value": _value_kind(f, o)}
                                            for o in OPS_BY_TYPE[f.type]],
                    "values": (values or {}).get(f.name, [])})
    return out


def _value_kind(f: Field, op: str) -> Optional[str]:
    if op in NO_VALUE:
        return None
    if op in ("in", "not in"):
        return "list"
    if op in ("matches", "not matches"):
        return "pattern"
    if op == "between":
        return f"{f.type}-range"
    if op in ("within", "not within"):
        return "age"
    return "text" if f.type == "words" else f.type


async def known_values(store) -> Dict[str, List[str]]:
    out: Dict[str, List[str]] = {}
    for f in _FIELDS:
        if f.values:
            try:
                rows = await store.db.execute_fetchall(f.values)
                out[f.name] = [str(r[0]) for r in rows if r[0] not in (None, "")][:80]
            except Exception:
                out[f.name] = []
    return out


def dumps(node: Optional[Node]) -> Optional[str]:
    return None if node is None else json.dumps(node, ensure_ascii=False)


def loads(text: Optional[str]) -> Optional[Node]:
    if not text:
        return None
    try:
        return json.loads(text)
    except ValueError:
        return None


def from_search(q: str = "", filters: Optional[Dict[str, Sequence[str]]] = None, date_from: str = "",
                date_to: str = "", min_minutes: Optional[float] = None, max_minutes: Optional[float] = None
                ) -> Tuple[Optional[Node], List[str]]:
    """The rule for a search (words, facets, ranges); and the parts it can't say (left out)."""
    conds: List[Node] = []
    skipped: List[str] = []
    if q and q.strip():
        node, _ = parse_search(q)
        if node is not None:
            conds.append(node)
    facet_fields = {"kind": "status", "language": "language", "folder": "folder", "format": "format"}
    for name, vals in (filters or {}).items():
        vals = [v for v in vals if v not in (None, "")]
        if not vals:
            continue
        if name in facet_fields:
            conds.append({"field": facet_fields[name], "op": "is", "value": vals[0]} if len(vals) == 1
                         else {"field": facet_fields[name], "op": "in", "value": list(vals)})
        elif name in ("voice", "collection"):
            conds += [{"field": name, "op": "is", "value": v} for v in vals]  # all of them, as the facet does
        elif name in ("year", "month"):
            conds.append({"field": "date", "op": "on", "value": vals[0]} if len(vals) == 1
                         else {"any": [{"field": "date", "op": "on", "value": v} for v in vals]})
        elif name == "length":
            spans = {"< 1 min": (None, 1), "1-5 min": (1, 5), "5-15 min": (5, 15), "15-60 min": (15, 60),
                     "> 1 h": (60, None)}
            alts = []
            for v in vals:
                lo, hi = spans.get(v, (None, None))
                part = []
                if lo is not None:
                    part.append({"field": "duration", "op": ">=", "value": f"{lo}m"})
                if hi is not None:
                    part.append({"field": "duration", "op": "<", "value": f"{hi}m"})
                if part:
                    alts.append(part[0] if len(part) == 1 else {"all": part})
            if alts:
                conds.append(alts[0] if len(alts) == 1 else {"any": alts})
        elif name == "views":
            from .catalog import VIEW_BUCKETS
            spans = {b: (lo, hi) for b, lo, hi in VIEW_BUCKETS}
            alts = []
            for v in vals:
                if v not in spans:
                    continue
                lo, hi = spans[v]
                part = [{"field": "views", "op": ">=", "value": lo}] + ([{"field": "views", "op": "<=", "value": hi}]
                                                                        if hi is not None else [])
                alts.append(part[0] if len(part) == 1 else {"all": part})
            if alts:
                conds.append(alts[0] if len(alts) == 1 else {"any": alts})
        elif name == "media":
            conds += [{"field": "video", "op": "is true" if v == "video" else "is false"} for v in vals[:1]]
        elif name == "edited":
            conds.append({"field": "edited", "op": "is true"})
        elif name == "ai":
            conds.append({"field": "ai_notes", "op": "is set"})
        else:
            skipped.append(name)
    if date_from:
        conds.append({"field": "date", "op": "after", "value": date_from})
    if date_to:
        conds.append({"field": "date", "op": "until", "value": date_to})
    if min_minutes is not None:
        conds.append({"field": "duration", "op": ">=", "value": f"{min_minutes:g}m"})
    if max_minutes is not None:
        conds.append({"field": "duration", "op": "<=", "value": f"{max_minutes:g}m"})
    if not conds:
        return None, skipped
    return (conds[0] if len(conds) == 1 else {"all": conds}), skipped


# --------------------------------------------------------------------------- #
# The search box: boolean expressions over words and fields
# --------------------------------------------------------------------------- #
SEARCH_FIELDS = {
    "speaker": ("voice", "is"), "voice": ("voice", "is"), "who": ("voice", "is"), "person": ("voice", "is"),
    "said": ("said", "has"), "transcript": ("transcript", "has"), "translation": ("translation", "has"),
    "title": ("title", "contains"), "description": ("description", "contains"), "notes": ("notes", "contains"),
    "note": ("notes", "contains"), "folder": ("folder", "contains"), "dir": ("folder", "contains"),
    "file": ("name", "contains"), "name": ("name", "contains"), "path": ("path", "contains"),
    "language": ("language", "is"), "lang": ("language", "is"), "status": ("status", "is"),
    "collection": ("collection", "is"), "in": ("collection", "is"), "format": ("format", "is"),
    "ext": ("format", "is"), "ai": ("ai_notes", "contains"), "summary": ("ai_notes", "contains"),
    "tags": ("tags", "contains"), "model": ("model", "is"), "codec": ("codec", "is"),
}
DATE_TERMS = {"date": "date", "recorded": "date", "added": "added", "modified": "modified", "transcribed": "transcribed",
              "viewed": "viewed"}
NUMBER_TERMS = {"duration": "duration", "length": "duration", "size": "size", "lines": "lines", "words": "words",
                "speakers": "speakers", "urdu": "urdu_share", "views": "views"}
# status:completed and the other words the search page shows for a status
STATUS_WORDS = {"completed": "ok", "complete": "ok", "done": "ok", "transcribed": "ok", "progress": "in progress",
                "in-progress": "in progress", "inprogress": "in progress", "queued": "in progress",
                "transcribing": "in progress", "running": "in progress", "nospeech": "no speech",
                "no-speech": "no speech", "new": "unprocessed", "untranscribed": "unprocessed", "music": "background"}
FLAG_TERMS = {"edited": {"field": "edited", "op": "is true"}, "translated": {"field": "translated", "op": "is true"},
              "video": {"field": "video", "op": "is true"}, "audio": {"field": "video", "op": "is false"},
              "notes": {"field": "notes", "op": "is set"}, "title": {"field": "title", "op": "is set"},
              "description": {"field": "description", "op": "is set"}, "ai": {"field": "ai_notes", "op": "is set"},
              "summary": {"field": "ai_notes", "op": "is set"}, "translation": {"field": "translated", "op": "is true"}}
SEARCH_HELP = ("words: all of them, anywhere about a recording (prefix-matched; \"a phrase\"), or a file name or path "
               "as typed. "
               "AND, OR, NOT (or & | ! and -word), ( ) to group. Fields: speaker:Ali said:budget title: notes: "
               "folder: name: path: lang: status: (completed, \"in progress\", failed) in:<collection> year:2024 after:2024-03 "
               "before: duration>10m size<50MB words>500 speakers>=3 views>5 viewed>2026-01 is:edited has:notes, and "
               "your own fields (venue:Lahore, budget>1000).")
_TOKEN = re.compile(r'\s*(\(|\)|"[^"]*"?|&&|\|\||[!&|]|[^\s()"]+(?:"[^"]*"?)?)')
_FIELD_TERM = re.compile(r'([A-Za-z_][\w.]*)(>=|<=|!=|>|<|=|:)(.+)', re.S)
_PLAIN_WORD = re.compile(r"[^\W_][\w'.\-]*")


def is_boolean(q: str) -> bool:
    """Anything but one plain word: operators, groups, fields, exclusions, phrases, several words."""
    q = (q or "").strip()
    return bool(q) and not _PLAIN_WORD.fullmatch(q)


def has_operators(q: str) -> bool:
    """The search uses the boolean language (not just words)."""
    q = (q or "").strip()
    if re.search(r'[()|&!"]|(^|\s)[-+][^\s\d]|\b(AND|OR|NOT)\b', q):
        return True
    return any(_FIELD_TERM.fullmatch(t) for t in q.split())


def _kind(t: Optional[str]) -> Optional[str]:
    u = (t or "").upper()
    return {"AND": "AND", "&": "AND", "&&": "AND", "OR": "OR", "|": "OR", "||": "OR", "NOT": "NOT", "!": "NOT"}.get(u)


def parse_search(q: str) -> Tuple[Optional[Node], List[str]]:
    """'budget AND (lahore OR karachi) -draft speaker:Ali duration>10m' -> (the rule, the words that rank and mark).
    Words are prefix-matched ("quoted" = a phrase), anywhere about the recording; neighbours are ANDed.
    AND / OR / NOT in any case (or & | ! and -word / +word) where they sit between words, else they're words.
    A missing ) is closed for you; a stray ) is skipped."""
    toks = [t for t in _TOKEN.findall(q or "") if t.strip()]
    pos: List[str] = []
    i = 0

    def peek(k: int = 0) -> Optional[str]:
        return toks[i + k] if i + k < len(toks) else None

    def operand_at(k: int) -> bool:
        t = peek(k)
        return t is not None and t != ")" and _kind(t) not in ("AND", "OR")

    def or_() -> Optional[Node]:
        nonlocal i
        items = [and_()]
        while _kind(peek()) == "OR" and operand_at(1):
            i += 1
            items.append(and_())
        items = [x for x in items if x is not None]
        return None if not items else items[0] if len(items) == 1 else {"any": items}

    def and_() -> Optional[Node]:
        nonlocal i
        items = []
        while peek() is not None and peek() != ")" and not (_kind(peek()) == "OR" and operand_at(1)):
            if _kind(peek()) == "AND" and operand_at(1) and items:
                i += 1
            x = unary()
            if x is not None:
                items.append(x)
        return None if not items else items[0] if len(items) == 1 else {"all": items}

    def unary(negated: bool = False) -> Optional[Node]:
        nonlocal i
        t = peek()
        if _kind(t) == "NOT" and operand_at(1):
            i += 1
            inner = unary(not negated)
            return None if inner is None else {"not": inner}
        if len(t) > 1 and t[0] == "-" and not re.fullmatch(r"-[\d.,:]+", t):
            toks[i] = t[1:]
            inner = unary(not negated)
            return None if inner is None else {"not": inner}
        if len(t) > 1 and t[0] == "+":
            toks[i] = t[1:]
            return unary(negated)
        if t == "(":
            i += 1
            node = or_()
            if peek() == ")":
                i += 1
            return node
        i += 1
        return term(t, negated)

    def word(t: str, negated: bool) -> Optional[Node]:
        w = t if t.startswith('"') else t.strip("*")
        if w.startswith('"') and not (len(w) > 1 and w.endswith('"')):
            w += '"'
        if not re.search(r"\w", w):
            return None  # punctuation: nothing to look for
        if not negated:
            pos.append(w)
        return {"field": "search", "op": "has", "value": w}

    def term(t: str, negated: bool) -> Optional[Node]:
        m = _FIELD_TERM.fullmatch(t)
        if not m or re.fullmatch(r"https?|ftp|mailto", m.group(1), re.I):
            return word(t, negated)
        name, op, raw = m.group(1).lower(), m.group(2), m.group(3)
        val = raw[1:-1] if len(raw) > 1 and raw.startswith('"') and raw.endswith('"') else raw.strip('"')
        if not val.strip():
            return word(t, negated)
        if op == "!=":
            inner = term(f"{m.group(1)}{':' if name in SEARCH_FIELDS else '='}{raw}", True)
            return None if inner is None else {"not": inner}
        if name in ("is", "has") and op == ":" and val.lower() in FLAG_TERMS:
            return dict(FLAG_TERMS[val.lower()])
        if name == "year" and re.fullmatch(r"\d{4}", val):
            y = int(val)
            lo, hi = {":": (y, y + 1), "=": (y, y + 1), ">": (y + 1, None), ">=": (y, None), "<": (None, y),
                      "<=": (None, y + 1)}[op]
            parts = ([{"field": "date", "op": "after", "value": f"{lo}-01-01"}] if lo else []) + \
                    ([{"field": "date", "op": "before", "value": f"{hi}-01-01"}] if hi else [])
            return parts[0] if len(parts) == 1 else {"all": parts}
        if name in ("after", "since", "from") and op == ":":
            return {"field": "date", "op": "after", "value": val}
        if name in ("before", "until", "to") and op == ":":
            return {"field": "date", "op": "before" if name == "before" else "until", "value": val}
        if name in DATE_TERMS:
            return {"field": DATE_TERMS[name], "op": {":": "on", "=": "on", ">": "after", ">=": "after", "<": "before",
                                                      "<=": "until"}[op], "value": val}
        if name in NUMBER_TERMS:
            return {"field": NUMBER_TERMS[name], "op": "=" if op in (":", "=") else op, "value": val}
        if op == ":" and name in ("status", "kind"):
            return {"field": "status", "op": "is", "value": STATUS_WORDS.get(val.lower(), val.lower())}
        if op == ":" and name in SEARCH_FIELDS:
            field, how = SEARCH_FIELDS[name]
            if how == "has":
                v = f'"{val}"' if re.search(r"\s", val) else val
                if not negated:
                    pos.append(v)
                return {"field": field, "op": "has", "value": v}
            return {"field": field, "op": how, "value": val}
        if name.startswith("field.") or name.startswith("fields."):
            name = name.split(".", 1)[1]
        if not name or re.fullmatch(r"\d+", name):
            return word(t, negated)
        if op == ":":
            return {"field": f"field.{name}", "op": "contains", "value": val}  # one of your fields
        return {"field": f"field.{name}", "op": "=" if op == "=" else op, "value": val}

    nodes: List[Node] = []
    while i < len(toks):
        if toks[i] == ")":
            i += 1
            continue
        n = or_()
        if n is not None:
            nodes.append(n)
    if not nodes:
        return None, pos
    return (nodes[0] if len(nodes) == 1 else {"all": nodes}), pos


def custom_fields_in(node: Optional[Node]) -> List[str]:
    """The names of your fields a search uses (field.<name>)."""
    out: List[str] = []

    def walk(n: Any) -> None:
        if isinstance(n, dict):
            for k in ("all", "any"):
                for x in n.get(k, []) if isinstance(n.get(k), list) else []:
                    walk(x)
            if "not" in n:
                walk(n["not"])
            f = str(n.get("field") or "")
            if f.lower().startswith("field."):
                out.append(f.split(".", 1)[1])
    walk(node)
    return out


def replace_unknown_fields(node: Optional[Node], known: Sequence[str]) -> Tuple[Optional[Node], List[str]]:
    """field.<name> conditions for fields that don't exist become words ('venue:Lahore' -> Lahore, anywhere)."""
    have = {k.lower() for k in known}
    missing: List[str] = []

    def walk(n: Any) -> Any:
        if not isinstance(n, dict):
            return n
        out = dict(n)
        for k in ("all", "any"):
            if isinstance(n.get(k), list):
                out[k] = [walk(x) for x in n[k]]
        if "not" in n:
            out["not"] = walk(n["not"])
        f = str(n.get("field") or "")
        if f.lower().startswith("field.") and f.split(".", 1)[1].lower() not in have:
            name = f.split(".", 1)[1]
            missing.append(name)
            v = str(n.get("value") or "").strip()
            return {"field": "search", "op": "has", "value": (f'"{v}"' if " " in v else v) or name}
        return out
    return walk(node), missing


def positive_words(node: Optional[Node]) -> List[str]:
    """The words a search looks for (not under a NOT): they rank the results and mark the lines shown."""
    out: List[str] = []

    def walk(n: Any, negated: bool) -> None:
        if not isinstance(n, dict):
            return
        for k in ("all", "any"):
            for x in n.get(k, []) if isinstance(n.get(k), list) else []:
                walk(x, negated)
        if "not" in n:
            walk(n["not"], not negated)
        if not negated and n.get("field") in ("search", "said", "transcript", "translation") and \
                n.get("op") in ("has", "has any") and n.get("value"):
            out.append(str(n["value"]))
    walk(node, False)
    return out


def plain_words(q: str) -> str:
    """The words of a search, without its operators and fields (what's left when the expression can't be used)."""
    words = re.findall(r'"[^"]+"|[^\s()"!|&]+', q or "")
    return " ".join(w.lstrip("-+") for w in words if _kind(w) is None and re.search(r"\w", w))


def search_fts(words: Sequence[str]) -> str:
    """The positive words as one FTS query (any of them): for ranking and marking matches."""
    parts = []
    for w in words:
        try:
            parts += [_fts_term(t, p, None) for t, p in terms(w)]
        except RuleError:
            continue
    return " OR ".join(parts)
