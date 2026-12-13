"""The pytts catalogue: one SQLite file (WAL, async via aiosqlite) holding every file's metadata,
processing result, timed transcript (+ full-text index), speakers and voiceprints, run history
and system vitals. Readers (search, voice, show) can query it while a batch is writing."""

import asyncio
import json
import os
import socket
import sqlite3
import sys
import time
from pathlib import Path
from typing import Any, Callable, Dict, Iterable, List, Optional, Sequence, Tuple

SCHEMA_VERSION = 1
SCHEMA = """
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE IF NOT EXISTS runs (
  id INTEGER PRIMARY KEY, started REAL, finished REAL, host TEXT, argv TEXT, settings TEXT, summary TEXT);
CREATE TABLE IF NOT EXISTS media (
  id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, name TEXT, ext TEXT, dir TEXT,
  size INTEGER, mtime_ns INTEGER, ctime_ns INTEGER, birthtime REAL, content_key TEXT,
  duration REAL, format_name TEXT, codec TEXT, sample_rate INTEGER, channels TEXT, bit_rate INTEGER,
  has_video INTEGER, created TEXT, tags TEXT, probe TEXT, archive TEXT, first_seen REAL, updated REAL);
CREATE INDEX IF NOT EXISTS media_content ON media(content_key);
CREATE TABLE IF NOT EXISTS results (
  media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
  run_id INTEGER, kind TEXT, status TEXT, language TEXT, urdu_share REAL, probe_hits INTEGER, model TEXT,
  quality TEXT, speech TEXT, restore TEXT, timings TEXT, outputs TEXT, settings TEXT,
  transcript TEXT, translation TEXT, source TEXT, voice_model TEXT, updated REAL);
CREATE INDEX IF NOT EXISTS results_kind ON results(kind);
CREATE TABLE IF NOT EXISTS segments (
  id INTEGER PRIMARY KEY, media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL, t0 REAL, t1 REAL, speaker TEXT, language TEXT, text TEXT NOT NULL, translation TEXT,
  UNIQUE(media_id, idx));
CREATE TABLE IF NOT EXISTS voices (
  id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL, centroid BLOB, model TEXT, auto INTEGER DEFAULT 0,
  created REAL, updated REAL);
CREATE TABLE IF NOT EXISTS speakers (
  id INTEGER PRIMARY KEY, media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  label TEXT NOT NULL, seconds REAL, turns INTEGER, centroid BLOB, model TEXT,
  voice_id INTEGER REFERENCES voices(id) ON DELETE SET NULL, grouped INTEGER DEFAULT 0, UNIQUE(media_id, label));
CREATE TABLE IF NOT EXISTS windows (
  id INTEGER PRIMARY KEY, speaker_id INTEGER NOT NULL REFERENCES speakers(id) ON DELETE CASCADE,
  t0 REAL, t1 REAL, emb BLOB NOT NULL);
CREATE INDEX IF NOT EXISTS windows_speaker ON windows(speaker_id);
CREATE TABLE IF NOT EXISTS turns (
  media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, label TEXT, t0 REAL, t1 REAL);
CREATE INDEX IF NOT EXISTS turns_media ON turns(media_id);
CREATE TABLE IF NOT EXISTS vitals (run_id INTEGER, t REAL, data TEXT);
CREATE TABLE IF NOT EXISTS edits (
  id INTEGER PRIMARY KEY, media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  idx INTEGER, field TEXT, old TEXT, new TEXT, at REAL);
CREATE INDEX IF NOT EXISTS edits_media ON edits(media_id);
CREATE TABLE IF NOT EXISTS ai_docs (
  id INTEGER PRIMARY KEY, media_id INTEGER REFERENCES media(id) ON DELETE CASCADE, kind TEXT, title TEXT,
  workflow TEXT, prompt TEXT, model TEXT, content TEXT, meta TEXT, created REAL);
CREATE INDEX IF NOT EXISTS ai_docs_media ON ai_docs(media_id);
CREATE TABLE IF NOT EXISTS chats (
  id INTEGER PRIMARY KEY, media_id INTEGER REFERENCES media(id) ON DELETE CASCADE, title TEXT, created REAL,
  updated REAL);
CREATE TABLE IF NOT EXISTS chat_messages (
  id INTEGER PRIMARY KEY, chat_id INTEGER NOT NULL REFERENCES chats(id) ON DELETE CASCADE, role TEXT,
  content TEXT, meta TEXT, at REAL);
CREATE INDEX IF NOT EXISTS chat_messages_chat ON chat_messages(chat_id);
CREATE TABLE IF NOT EXISTS watches (
  id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, enabled INTEGER DEFAULT 1, options TEXT, added REAL,
  last_scan REAL, files INTEGER, queued INTEGER, done INTEGER DEFAULT 0, note TEXT);
CREATE TABLE IF NOT EXISTS copies (
  media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, store TEXT NOT NULL, path TEXT, size INTEGER,
  outputs_at REAL, at REAL, error TEXT, tries INTEGER DEFAULT 0, PRIMARY KEY (media_id, store));
CREATE TABLE IF NOT EXISTS collections (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, description TEXT, rules TEXT, created REAL,
  updated REAL, revision INTEGER DEFAULT -1, refreshed REAL, members INTEGER DEFAULT 0, seconds REAL DEFAULT 0,
  error TEXT);
CREATE TABLE IF NOT EXISTS collection_items (
  collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
  media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, how TEXT NOT NULL, at REAL,
  PRIMARY KEY (collection_id, media_id));
CREATE TABLE IF NOT EXISTS collection_members (
  collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
  media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, PRIMARY KEY (collection_id, media_id));
CREATE INDEX IF NOT EXISTS collection_members_media ON collection_members(media_id);
CREATE TABLE IF NOT EXISTS processing (
  path TEXT PRIMARY KEY, state TEXT NOT NULL, since REAL NOT NULL);
CREATE TABLE IF NOT EXISTS activity (
  id INTEGER PRIMARY KEY, at REAL NOT NULL, action TEXT NOT NULL,
  media_id INTEGER REFERENCES media(id) ON DELETE SET NULL, collection_id INTEGER, detail TEXT, source TEXT);
CREATE INDEX IF NOT EXISTS activity_at ON activity(at);
CREATE INDEX IF NOT EXISTS activity_media ON activity(media_id, action);
CREATE TABLE IF NOT EXISTS versions (
  id INTEGER PRIMARY KEY, media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, at REAL, label TEXT,
  source TEXT, lines INTEGER, chars INTEGER, digest TEXT, data BLOB);
CREATE INDEX IF NOT EXISTS versions_media ON versions(media_id, at);
CREATE TABLE IF NOT EXISTS line_scores (
  media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, idx INTEGER NOT NULL, sentiment REAL,
  method TEXT, digest TEXT, PRIMARY KEY (media_id, idx));
CREATE TABLE IF NOT EXISTS peaks (
  media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE, n INTEGER, data BLOB, size INTEGER,
  mtime_ns INTEGER, made REAL);
CREATE TABLE IF NOT EXISTS fields (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, label TEXT, type TEXT NOT NULL DEFAULT 'text',
  options TEXT, help TEXT, position INTEGER DEFAULT 0, created REAL);
CREATE TABLE IF NOT EXISTS field_values (
  media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  field_id INTEGER NOT NULL REFERENCES fields(id) ON DELETE CASCADE, value TEXT, updated REAL,
  PRIMARY KEY (media_id, field_id));
CREATE INDEX IF NOT EXISTS field_values_field ON field_values(field_id);
CREATE TABLE IF NOT EXISTS notes (
  id INTEGER PRIMARY KEY, media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, idx INTEGER, t REAL,
  text TEXT NOT NULL, created REAL, updated REAL);
CREATE INDEX IF NOT EXISTS notes_media ON notes(media_id);
CREATE TABLE IF NOT EXISTS voice_merges (
  id INTEGER PRIMARY KEY, into_id INTEGER, into_name TEXT, into_auto INTEGER, name TEXT NOT NULL, auto INTEGER,
  centroid BLOB, model TEXT, created REAL, speakers TEXT NOT NULL, at REAL, undone REAL);
CREATE TABLE IF NOT EXISTS line_tags (
  media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, idx INTEGER NOT NULL, emotion TEXT, events TEXT,
  lang TEXT, method TEXT, digest TEXT, PRIMARY KEY (media_id, idx));
CREATE TABLE IF NOT EXISTS highlights (
  id INTEGER PRIMARY KEY, media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  idx0 INTEGER NOT NULL, off0 INTEGER NOT NULL, idx1 INTEGER NOT NULL, off1 INTEGER NOT NULL,
  quote TEXT NOT NULL, prefix TEXT, suffix TEXT, color TEXT, t0 REAL, t1 REAL, created REAL, updated REAL);
CREATE INDEX IF NOT EXISTS highlights_media ON highlights(media_id);
CREATE TABLE IF NOT EXISTS kg_entities (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL, type TEXT NOT NULL, key TEXT NOT NULL, value TEXT, description TEXT,
  notes TEXT, voice_id INTEGER REFERENCES voices(id) ON DELETE SET NULL, uri TEXT, uri_types TEXT, wikidata TEXT,
  link_score REAL, link_state TEXT, hidden INTEGER DEFAULT 0, kept INTEGER DEFAULT 0, origin TEXT,
  created REAL, updated REAL);
CREATE INDEX IF NOT EXISTS kg_entities_key ON kg_entities(key);
CREATE INDEX IF NOT EXISTS kg_entities_voice ON kg_entities(voice_id);
CREATE INDEX IF NOT EXISTS kg_entities_uri ON kg_entities(uri);
CREATE TABLE IF NOT EXISTS kg_aliases (
  entity_id INTEGER NOT NULL REFERENCES kg_entities(id) ON DELETE CASCADE, alias TEXT NOT NULL, key TEXT NOT NULL,
  origin TEXT, PRIMARY KEY (entity_id, key));
CREATE INDEX IF NOT EXISTS kg_aliases_key ON kg_aliases(key);
CREATE TABLE IF NOT EXISTS kg_relations (
  id INTEGER PRIMARY KEY, src INTEGER NOT NULL REFERENCES kg_entities(id) ON DELETE CASCADE,
  dst INTEGER NOT NULL REFERENCES kg_entities(id) ON DELETE CASCADE, type TEXT NOT NULL, description TEXT,
  origin TEXT, hidden INTEGER DEFAULT 0, created REAL, updated REAL, UNIQUE(src, dst, type));
CREATE INDEX IF NOT EXISTS kg_relations_dst ON kg_relations(dst);
CREATE TABLE IF NOT EXISTS kg_evidence (
  id INTEGER PRIMARY KEY, media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  entity_id INTEGER REFERENCES kg_entities(id) ON DELETE CASCADE,
  relation_id INTEGER REFERENCES kg_relations(id) ON DELETE CASCADE,
  idx INTEGER NOT NULL, a INTEGER, b INTEGER, t REAL, quote TEXT, speaker TEXT, origin TEXT NOT NULL, how TEXT,
  created REAL);
CREATE INDEX IF NOT EXISTS kg_evidence_media ON kg_evidence(media_id);
CREATE INDEX IF NOT EXISTS kg_evidence_entity ON kg_evidence(entity_id);
CREATE INDEX IF NOT EXISTS kg_evidence_relation ON kg_evidence(relation_id);
CREATE TABLE IF NOT EXISTS kg_files (
  media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE, digest TEXT, built REAL, entities INTEGER,
  relations INTEGER, linked INTEGER, refined REAL, refine_model TEXT, refine_digest TEXT, error TEXT,
  dirty INTEGER DEFAULT 0);
CREATE TABLE IF NOT EXISTS kg_meta (key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE IF NOT EXISTS kg_merges (
  id INTEGER PRIMARY KEY, kept INTEGER, gone_name TEXT, gone_type TEXT, rule TEXT, data TEXT, created REAL, undone REAL);
CREATE TABLE IF NOT EXISTS kg_pairs (
  a INTEGER NOT NULL, b INTEGER NOT NULL, strength TEXT, why TEXT, state TEXT DEFAULT 'open', created REAL,
  PRIMARY KEY (a, b));
CREATE TABLE IF NOT EXISTS kg_bans (key TEXT PRIMARY KEY, name TEXT, created REAL);
CREATE TABLE IF NOT EXISTS kg_groups (
  id INTEGER PRIMARY KEY, level INTEGER, parent INTEGER, title TEXT, size INTEGER, digest TEXT, summary TEXT,
  summarized REAL, built REAL);
CREATE TABLE IF NOT EXISTS kg_group_members (group_id INTEGER NOT NULL, node TEXT NOT NULL, PRIMARY KEY (group_id, node));
CREATE INDEX IF NOT EXISTS kg_group_members_node ON kg_group_members(node);
CREATE TABLE IF NOT EXISTS kg_snapshots (
  id INTEGER PRIMARY KEY, name TEXT NOT NULL, description TEXT, created REAL, entities INTEGER, relations INTEGER,
  evidence INTEGER, data BLOB);
CREATE TABLE IF NOT EXISTS kg_claims (
  id INTEGER PRIMARY KEY, media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, idx INTEGER, t REAL,
  subject TEXT, object TEXT, subject_id INTEGER REFERENCES kg_entities(id) ON DELETE SET NULL,
  object_id INTEGER REFERENCES kg_entities(id) ON DELETE SET NULL, type TEXT, claim TEXT NOT NULL, value TEXT,
  date TEXT, status TEXT, quote TEXT, verified INTEGER DEFAULT 0, said_by TEXT, model TEXT, created REAL);
CREATE INDEX IF NOT EXISTS kg_claims_media ON kg_claims(media_id);
CREATE TABLE IF NOT EXISTS field_defs (
  id INTEGER PRIMARY KEY, scope TEXT NOT NULL, subtype TEXT NOT NULL DEFAULT '', name TEXT NOT NULL COLLATE NOCASE,
  label TEXT, type TEXT NOT NULL DEFAULT 'text', options TEXT, help TEXT, position INTEGER DEFAULT 0, created REAL,
  UNIQUE(scope, subtype, name));
CREATE TABLE IF NOT EXISTS field_data (
  def_id INTEGER NOT NULL REFERENCES field_defs(id) ON DELETE CASCADE, target TEXT NOT NULL, value TEXT, updated REAL,
  PRIMARY KEY (def_id, target));
CREATE INDEX IF NOT EXISTS field_data_target ON field_data(target);
CREATE TABLE IF NOT EXISTS kg_link_types (
  type TEXT PRIMARY KEY COLLATE NOCASE, two_way INTEGER DEFAULT 0, reverse TEXT COLLATE NOCASE, help TEXT,
  created REAL, updated REAL);
CREATE TABLE IF NOT EXISTS pages (
  target TEXT PRIMARY KEY, doc_id TEXT NOT NULL UNIQUE, state BLOB, text TEXT, title TEXT, mode TEXT DEFAULT 'page',
  created REAL, updated REAL);
CREATE TABLE IF NOT EXISTS page_blobs (
  key TEXT PRIMARY KEY, mime TEXT, size INTEGER, data BLOB, created REAL);
CREATE TABLE IF NOT EXISTS page_links (
  target TEXT NOT NULL, ref TEXT NOT NULL, how TEXT, PRIMARY KEY (target, ref));
CREATE INDEX IF NOT EXISTS page_links_ref ON page_links(ref);
CREATE INDEX IF NOT EXISTS kg_claims_subject ON kg_claims(subject_id);
CREATE INDEX IF NOT EXISTS kg_claims_object ON kg_claims(object_id);
CREATE TABLE IF NOT EXISTS media_class (
  media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE, auto TEXT, chosen TEXT, chosen_at REAL);
CREATE INDEX IF NOT EXISTS media_class_is ON media_class(COALESCE(chosen, auto));
CREATE TABLE IF NOT EXISTS media_covers (
  media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE, mime TEXT, size INTEGER, data BLOB, at REAL);
CREATE TABLE IF NOT EXISTS media_tag_edits (
  media_id INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, key TEXT NOT NULL, value TEXT, at REAL,
  PRIMARY KEY (media_id, key));
CREATE TABLE IF NOT EXISTS media_dupes (
  media_id INTEGER PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE, of_id INTEGER REFERENCES media(id) ON DELETE SET NULL,
  how TEXT, score REAL, by TEXT, at REAL, prior TEXT);
CREATE TABLE IF NOT EXISTS dupe_pairs (
  a INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE, b INTEGER NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  verdict TEXT NOT NULL, at REAL, PRIMARY KEY (a, b));
"""
# What the speech check (inaVAMOS) found, as a recording's class: results.speech's category, as SQL on a column
CLASS_OF = ("CASE WHEN json_valid({s}) THEN CASE json_extract({s}, '$.category') WHEN 'music_likely' THEN 'music' "
            "WHEN 'mixed' THEN 'mixed' WHEN 'speech_likely' THEN 'conversation' END END")
# Every change a collection rule could see bumps meta.revision; collections then refresh their members on use.
_BUMP = "UPDATE meta SET value = CAST(value AS INTEGER) + 1 WHERE key = 'revision';"
_NOW = "CAST(strftime('%s', 'now') AS REAL)"
REVISION = "".join(
    f"CREATE TRIGGER IF NOT EXISTS rev_{t}_{w[0]} AFTER {w} ON {t} BEGIN {_BUMP} END;\n"
    for t, whats in (("media", ("INSERT", "UPDATE", "DELETE")), ("segments", ("INSERT", "UPDATE", "DELETE")),
                     ("speakers", ("INSERT", "UPDATE", "DELETE")), ("voices", ("UPDATE", "DELETE")),
                     ("ai_docs", ("INSERT", "DELETE")), ("collection_items", ("INSERT", "UPDATE", "DELETE")),
                     ("fields", ("INSERT", "UPDATE", "DELETE")), ("field_values", ("INSERT", "UPDATE", "DELETE")),
                     ("notes", ("INSERT", "UPDATE", "DELETE")), ("versions", ("INSERT", "DELETE")),
                     ("line_tags", ("INSERT", "UPDATE", "DELETE")))
    for w in whats) + f"""
CREATE TRIGGER IF NOT EXISTS rev_results_i AFTER INSERT ON results BEGIN {_BUMP} END;
CREATE TRIGGER IF NOT EXISTS rev_results_d AFTER DELETE ON results BEGIN {_BUMP} END;
CREATE TRIGGER IF NOT EXISTS rev_results_u AFTER UPDATE OF kind, status, language, urdu_share, model, transcript,
  translation, edited, updated ON results BEGIN {_BUMP} END;
CREATE TRIGGER IF NOT EXISTS rev_collections_i AFTER INSERT ON collections BEGIN {_BUMP} END;
CREATE TRIGGER IF NOT EXISTS rev_collections_d AFTER DELETE ON collections BEGIN {_BUMP} END;
CREATE TRIGGER IF NOT EXISTS rev_collections_u AFTER UPDATE OF name, rules ON collections BEGIN {_BUMP} END;
CREATE TRIGGER IF NOT EXISTS names_speakers AFTER UPDATE OF voice_id ON speakers BEGIN
  UPDATE results SET names_at = {_NOW} WHERE media_id = NEW.media_id; END;
CREATE TRIGGER IF NOT EXISTS names_voices AFTER UPDATE OF name ON voices BEGIN
  UPDATE results SET names_at = {_NOW} WHERE media_id IN (SELECT media_id FROM speakers WHERE voice_id = NEW.id); END;
CREATE TRIGGER IF NOT EXISTS names_voices_d BEFORE DELETE ON voices BEGIN
  UPDATE results SET names_at = {_NOW} WHERE media_id IN (SELECT media_id FROM speakers WHERE voice_id = OLD.id); END;
CREATE TRIGGER IF NOT EXISTS class_results_i AFTER INSERT ON results BEGIN
  INSERT INTO media_class(media_id) SELECT NEW.media_id WHERE NOT EXISTS (
    SELECT 1 FROM media_class WHERE media_id = NEW.media_id);
  UPDATE media_class SET auto = {CLASS_OF.format(s='NEW.speech')} WHERE media_id = NEW.media_id; END;
CREATE TRIGGER IF NOT EXISTS class_results_u AFTER UPDATE OF speech ON results BEGIN
  INSERT INTO media_class(media_id) SELECT NEW.media_id WHERE NOT EXISTS (
    SELECT 1 FROM media_class WHERE media_id = NEW.media_id);
  UPDATE media_class SET auto = {CLASS_OF.format(s='NEW.speech')} WHERE media_id = NEW.media_id; END;
CREATE TRIGGER IF NOT EXISTS rev_media_class_i AFTER INSERT ON media_class BEGIN {_BUMP} END;
CREATE TRIGGER IF NOT EXISTS rev_media_class_d AFTER DELETE ON media_class BEGIN {_BUMP} END;
CREATE TRIGGER IF NOT EXISTS rev_media_class_u AFTER UPDATE OF auto, chosen ON media_class BEGIN {_BUMP} END;
"""
# a catalogue from before media_class: what the speech check found for each recording done (run on open, only
# when some are missing, so opening it doesn't wait for the write lock)
CLASS_MISSING = ("FROM results r WHERE NOT EXISTS (SELECT 1 FROM media_class c WHERE c.media_id = r.media_id) "
                 "AND EXISTS (SELECT 1 FROM media m WHERE m.id = r.media_id)")
CLASS_FILL = f"INSERT INTO media_class(media_id, auto) SELECT r.media_id, {CLASS_OF.format(s='r.speech')} {CLASS_MISSING}"
FTS = """
CREATE VIRTUAL TABLE IF NOT EXISTS segments_fts USING fts5(
  text, translation, content='segments', content_rowid='id', tokenize='unicode61 remove_diacritics 2');
CREATE TRIGGER IF NOT EXISTS segments_ai AFTER INSERT ON segments BEGIN
  INSERT INTO segments_fts(rowid, text, translation) VALUES (new.id, new.text, new.translation); END;
CREATE TRIGGER IF NOT EXISTS segments_ad AFTER DELETE ON segments BEGIN
  INSERT INTO segments_fts(segments_fts, rowid, text, translation) VALUES ('delete', old.id, old.text, old.translation);
END;
CREATE TRIGGER IF NOT EXISTS segments_au AFTER UPDATE ON segments BEGIN
  INSERT INTO segments_fts(segments_fts, rowid, text, translation) VALUES ('delete', old.id, old.text, old.translation);
  INSERT INTO segments_fts(rowid, text, translation) VALUES (new.id, new.text, new.translation);
END;
CREATE VIRTUAL TABLE IF NOT EXISTS extra_fts USING fts5(
  text, kind UNINDEXED, ref UNINDEXED, label UNINDEXED, media_id UNINDEXED, tokenize='unicode61 remove_diacritics 2');
"""
JSON_FIELDS = ("quality", "speech", "restore", "timings", "outputs", "settings", "reused_parts")


def _j(v: Any) -> Optional[str]:
    return None if v is None else json.dumps(v, ensure_ascii=False, default=str)


def media_date(created: Any, birthtime: Optional[float], mtime_ns: Optional[int]) -> Optional[float]:
    """When a recording was made, as best known: its own date tag, else the file's birth / modified time."""
    from .select import parse_media_date
    when = parse_media_date(created)
    if when is None and birthtime:
        when = float(birthtime)
    if when is None and mtime_ns:
        when = mtime_ns / 1e9
    return when


def _blob(vec) -> bytes:
    import numpy as np
    return np.asarray(vec, dtype=np.float16).tobytes()


def _vec(blob: bytes):
    import numpy as np
    return np.frombuffer(blob, dtype=np.float16).astype(np.float32)


LONG_WRITE = float(os.environ.get("PYTTS_LONG_WRITE") or 20)  # seconds a write may hold the catalogue unremarked


def busy_ms() -> int:
    """How long a connection waits for another's write to finish before "database is locked" (PYTTS_BUSY_MS)."""
    try:
        return max(50, int(os.environ.get("PYTTS_BUSY_MS") or 60000))
    except ValueError:
        return 60000


# the write transactions open in this process: connection -> (since, where it began, catalogue file name)
_HOLDING: Dict[int, Tuple[float, str, str]] = {}


def is_busy(e: BaseException) -> bool:
    """SQLite's "database is locked": another connection held the write lock for longer than this one waits."""
    s = str(e).lower()
    return "database is locked" in s or "database table is locked" in s or "sqlite_busy" in s


def who_writes(path: Optional[Path] = None, me: Any = None) -> str:
    """Who holds the catalogue's write lock, as far as this process can tell: one of its own connections (and
    where that write began), else another process."""
    now = time.monotonic()
    for key, (since, where, name) in sorted(_HOLDING.items(), key=lambda kv: kv[1][0]):
        if me is not None and key == id(me):
            continue
        if path is None or name == Path(path).name:
            return f"this pytts process ({where.split(' <- ')[0]}, for {now - since:.0f} s)"
    return "another process using it (a transcription run, a pytts command, or the other pytts server)"


def _caller() -> str:
    """Where a write transaction began: the first two frames outside this connection wrapper."""
    out = []
    f = sys._getframe(2)
    while f is not None and len(out) < 2:
        name = Path(f.f_code.co_filename).name
        if f.f_code.co_name not in ("execute", "executemany", "_note") and "asyncio" not in f.f_code.co_filename:
            out.append(f"{name}:{f.f_lineno} {f.f_code.co_name}")
        f = f.f_back
    return " <- ".join(out)


SLOW_SQL = float(os.environ.get("PYTTS_SLOW_SQL_MS") or 300) / 1000


def _slow(sql: str, took: float) -> None:
    """Debug logging: a statement that took a while, and where it came from."""
    if took >= SLOW_SQL:
        from .logs import log
        log.debug("slow statement (%.0f ms) from %s: %s", took * 1000, _caller(),
                  " ".join(sql.split())[:300])


class _Timed:
    """aiosqlite's execute() result (awaited, or used with async with), timed - debug logging only."""

    def __init__(self, result: Any, sql: str):
        self._r, self._sql, self._t = result, sql, time.monotonic()

    def __await__(self):
        cur = yield from self._r.__await__()
        _slow(self._sql, time.monotonic() - self._t)
        return cur

    async def __aenter__(self):
        cur = await self._r.__aenter__()
        _slow(self._sql, time.monotonic() - self._t)
        return cur

    async def __aexit__(self, *exc):
        return await self._r.__aexit__(*exc)


def _clean_after_busy(conn: Any) -> None:
    """A write refused with "database is locked" leaves the connection in a transaction with nothing written
    (a connection that had written holds the lock, and isn't refused) - but reading the catalogue as it was. It's
    let go of at once, in the connection's own thread, so nothing else on the connection comes in between."""
    run = getattr(conn, "_execute", None)
    if run is None:  # (another aiosqlite: left as it is)
        return

    async def _execute(fn: Any, *args: Any, **kwargs: Any) -> Any:
        if getattr(fn, "__name__", "") not in ("execute", "executemany"):
            return await run(fn, *args, **kwargs)

        def guarded() -> Any:
            try:
                return fn(*args, **kwargs)
            except sqlite3.OperationalError as e:
                raw = getattr(conn, "_connection", None)
                if is_busy(e) and raw is not None and raw.in_transaction:
                    try:
                        raw.rollback()
                    except sqlite3.Error:
                        pass
                raise
        return await run(guarded)
    conn._execute = _execute


class _Again:
    """execute() / executemany() of a write, awaited or used with async with, tried again when it's refused at
    once: "database is locked" straight away means this connection was still reading an older state of the
    catalogue (a statement of its own, from another request, still going) while another connection wrote - not
    a write holding the lock. Shortly after, it goes through; up to pytts's wait in all."""

    def __init__(self, make: Callable[[], Any], sql: str):
        self._make, self._sql, self._cur = make, sql, None

    async def _run(self) -> Any:
        from . import logs
        start = time.monotonic()
        wait = busy_ms() / 1000
        quick = min(1.0, wait / 2)
        delay = 0.02
        while True:
            t = time.monotonic()
            try:
                cur = await self._make()
            except sqlite3.OperationalError as e:
                now = time.monotonic()
                if not is_busy(e) or now - t > quick or now - start > wait:
                    raise
                await asyncio.sleep(delay)
                delay = min(delay * 2, 0.5)
                continue
            if logs.DEBUG:
                _slow(self._sql, time.monotonic() - start)
            return cur

    def __await__(self):
        return self._run().__await__()

    async def __aenter__(self) -> Any:
        self._cur = await self._run()
        return self._cur

    async def __aexit__(self, *exc: Any) -> None:
        if self._cur is not None:
            await self._cur.close()


class _Watched:
    """The aiosqlite connection, timing each write transaction: while one is open every other connection to the
    catalogue (other pytts processes too) waits to write, so one held past LONG_WRITE seconds is reported with
    where it began."""
    _DML = ("INSERT", "UPDATE", "DELETE", "REPLACE")

    def __init__(self, conn: Any, path: Path):
        object.__setattr__(self, "_c", conn)
        object.__setattr__(self, "_path", path)
        object.__setattr__(self, "_since", 0.0)
        object.__setattr__(self, "_where", "")
        _clean_after_busy(conn)

    def __getattr__(self, name: str) -> Any:
        return getattr(self._c, name)

    def __setattr__(self, name: str, value: Any) -> None:
        setattr(self._c, name, value)

    def _note(self, sql: str) -> None:
        if not self._since and sql.lstrip()[:7].upper().startswith(self._DML):
            object.__setattr__(self, "_since", time.monotonic())
            object.__setattr__(self, "_where", _caller())
            _HOLDING[id(self)] = (self._since, self._where, self._path.name)

    def _end(self) -> None:
        _HOLDING.pop(id(self), None)
        if self._since:
            held = time.monotonic() - self._since
            object.__setattr__(self, "_since", 0.0)
            if held > LONG_WRITE:
                msg = (f"a write held the catalogue ({self._path.name}) for {held:.0f} s, from {self._where}; "
                       "other connections and pytts processes wait to write meanwhile")
                print(f"pytts: {msg}", file=sys.stderr, flush=True)
                from .logs import log
                log.warning("%s", msg, extra={"file_only": True})
            elif held > 1.0:
                from . import logs
                if logs.DEBUG:
                    logs.log.debug("a write held the catalogue for %.1f s, from %s", held, self._where)

    def _writes(self, sql: str) -> bool:
        return sql.lstrip()[:7].upper().startswith(self._DML) or sql.lstrip()[:4].upper() == "WITH"

    def execute(self, sql: str, parameters: Any = None) -> Any:
        self._note(sql)
        if self._writes(sql):
            return _Again(lambda: self._c.execute(sql, parameters), sql)
        from . import logs
        if logs.DEBUG:
            return _Timed(self._c.execute(sql, parameters), sql)
        return self._c.execute(sql, parameters)

    def executemany(self, sql: str, parameters: Any) -> Any:
        self._note(sql)
        rows = parameters if isinstance(parameters, (list, tuple)) else list(parameters)  # (tried again: kept)
        return _Again(lambda: self._c.executemany(sql, rows), sql)

    async def first(self, sql: str, parameters: Any = None) -> Any:
        """The first row, read in one go on the connection's thread (no other statement on the connection can
        come between the query and its row, reading the catalogue as it was)."""
        def one(con: Any) -> Any:
            cur = con.execute(sql, parameters or ())
            try:
                return cur.fetchone()
            finally:
                cur.close()
        run, raw = getattr(self._c, "_execute", None), getattr(self._c, "_connection", None)
        if run is None or raw is None:
            async with self._c.execute(sql, parameters) as cur:
                return await cur.fetchone()
        return await run(one, raw)

    async def execute_fetchall(self, sql: str, parameters: Any = None) -> Any:
        from . import logs
        t = time.monotonic()
        rows = await self._c.execute_fetchall(sql, parameters)
        if logs.DEBUG:
            _slow(sql, time.monotonic() - t)
        return rows

    async def executescript(self, script: str) -> Any:
        out = await self._c.executescript(script)  # (it commits what was open first)
        self._end()
        return out

    async def commit(self) -> None:
        await self._c.commit()
        self._end()

    async def rollback(self) -> None:
        await self._c.rollback()
        self._end()

    async def close(self) -> None:
        self._end()
        await self._c.close()


class Store:
    def __init__(self, path: str):
        self.last_merge: Optional[int] = None  # the merge the last rename_voice made (to offer undo)
        self.path = Path(path).expanduser()
        self.db = None
        self.fts = True
        self._side: Optional["Store"] = None
        self._side_lock: Optional[Any] = None

    async def side(self) -> "Store":
        """A second connection to the same catalogue, for upkeep a page can do without waiting (collections
        brought up to date, notes indexed for search, the activity log): when another process holds the write
        lock, waiting for it there doesn't hold up this connection (aiosqlite runs one statement at a time)."""
        import asyncio
        if self._side_lock is None:
            self._side_lock = asyncio.Lock()
        async with self._side_lock:
            if self._side is None:
                self._side = await Store(str(self.path)).open()
        return self._side

    async def open(self) -> "Store":
        try:
            import aiosqlite
        except ImportError:
            raise SystemExit("the database needs aiosqlite: pip install aiosqlite (or run with --no-db)") from None
        self.path.parent.mkdir(parents=True, exist_ok=True)
        wait = busy_ms()
        conn = await aiosqlite.connect(str(self.path), timeout=wait / 1000)
        conn.row_factory = aiosqlite.Row
        self.db = _Watched(conn, self.path)
        for pragma in ("journal_mode=WAL", "synchronous=NORMAL", "foreign_keys=ON", f"busy_timeout={wait}"):
            await self.db.execute(f"PRAGMA {pragma}")
        await self.db.executescript(SCHEMA)
        for table, column, decl in (("results", "voice_model", "TEXT"),       # voice indexing tracked
                                    ("speakers", "grouped", "INTEGER DEFAULT 0"),  # cross-file grouping done
                                    ("voices", "auto", "INTEGER DEFAULT 0"),       # "Unknown N", made by pytts
                                    ("results", "edited", "REAL"),                 # last hand edit of the transcript
                                    ("media", "dated", "REAL"),                    # recorded, else created/modified
                                    ("kg_entities", "profile", "TEXT"),            # what AI wrote about it (JSON)
                                    ("kg_entities", "profiled", "REAL"),
                                    ("results", "outputs_at", "REAL"),             # files next to it last written
                                    ("results", "names_at", "REAL"),               # its speaker names last changed
                                    ("ai_docs", "collection_id", "INTEGER"),       # a collection's summary / notes
                                    ("chats", "collection_id", "INTEGER"),         # a conversation about a collection
                                    ("edits", "batch", "TEXT"),                    # edits made together (AI fix, revert)
                                    ("edits", "source", "TEXT"),                   # hand | ai | revert | restore
                                    ("edits", "undone", "REAL"),                   # undone (kept in the history)
                                    ("ai_docs", "voice", "TEXT"),                  # notes about a person
                                    ("media", "remote", "TEXT"),                   # where it came from (rclone)
                                    ("media", "title", "TEXT"),                    # a title you gave it
                                    ("media", "description", "TEXT"),              # what it is, in your words
                                    ("media", "notes", "TEXT"),                    # your notes about it
                                    ("media", "chapters", "TEXT"),                 # chapters you made (JSON)
                                    ("media", "descriptive", "TEXT"),              # archival description (JSON)
                                    ("media", "access", "TEXT"),                   # private | restricted | public
                                    ("media", "date_set", "REAL"),                 # a date you set (wins over the file's)
                                    ("media", "extra_at", "REAL"),                 # metadata, notes, etc. indexed for search
                                    ("collections", "voice_policy", "TEXT"),       # transcribe / not, by who speaks
                                    ("results", "error", "TEXT"),                  # a failure's traceback
                                    ("media", "audio_key", "TEXT"),                # its decoded sound, hashed
                                    ("results", "reused_from", "INTEGER"),         # transcript of the same recording
                                    ("results", "reused_parts", "TEXT"),           # lines taken from others (JSON)
                                    ("notes", "highlight_id",                      # a comment on a highlight
                                     "INTEGER REFERENCES highlights(id) ON DELETE CASCADE"),
                                    ("kg_pairs", "tier", "TEXT"),                  # possible duplicates: A, B or C
                                    ("kg_pairs", "rules", "TEXT"),                 # ... the rules that paired them (JSON)
                                    ("kg_pairs", "sim", "REAL"),                   # ... how alike the names are, 0-1
                                    ("kg_pairs", "shared_docs", "INTEGER"),        # ... recordings both are in
                                    ("kg_pairs", "shared_links", "INTEGER"),       # ... things both link to
                                    ("kg_pairs", "types", "TEXT"),                 # ... same | unknown | conflict
                                    ("kg_pairs", "several", "INTEGER"),            # ... longer names a short one fits
                                    ("kg_pairs", "people", "INTEGER"),             # ... both are people
                                    ("kg_pairs", "decided", "REAL"),               # ... when you said same / different
                                    ("kg_groups", "recs", "INTEGER"),              # groups: recordings in it
                                    ("kg_groups", "entities", "INTEGER"),          # ... people and things in it
                                    ("kg_groups", "period_from", "REAL"),          # ... its recordings' first date
                                    ("kg_groups", "period_to", "REAL"),            # ... and last
                                    ("fields", "collection_id",                    # a field a collection gives its
                                     "INTEGER REFERENCES collections(id) ON DELETE CASCADE"),  # members (null: all)
                                    ("kg_relations", "valid_from", "TEXT"),        # a link held from (a date)
                                    ("kg_relations", "valid_to", "TEXT"),          # ... to
                                    ("kg_relations", "confidence", "REAL"),        # ... how sure, 0-1
                                    ("kg_files", "tries", "INTEGER"),              # a failed read: tried this often
                                    ("collections", "starred", "REAL"),            # starred in the sidebar (when)
                                    ("collections", "seen_at", "REAL"),            # last opened: newer members are new
                                    ("collection_members", "at", "REAL"),          # when a recording came into it
                                    ("kg_files", "error_at", "REAL")):             # ... last at (tried again later)
            cols = {r[1] for r in await self.db.execute_fetchall(f"PRAGMA table_info({table})")}
            if column not in cols:
                await self.db.execute(f"ALTER TABLE {table} ADD COLUMN {column} {decl}")
        await self._fill_dates()
        await self.db.execute("CREATE INDEX IF NOT EXISTS media_dated ON media(dated)")
        await self.db.execute("CREATE INDEX IF NOT EXISTS media_audio ON media(audio_key)")
        try:
            await self.db.executescript(FTS)
        except Exception:  # SQLite built without FTS5: search falls back to LIKE
            self.fts = False
        if await self._one("SELECT 1 FROM sqlite_master WHERE name = 'segments_vocab'"):
            try:  # 2.6 and older: one shared vocabulary table, 'row' or 'col' by who made it first (now temp tables)
                await self.db.execute("DROP TABLE segments_vocab")
            except Exception:
                pass
        # write only what's missing: an INSERT OR IGNORE waits for the write lock even when the row is there, and
        # opening the catalogue mustn't wait on another process's write
        if not await self._one("SELECT 1 FROM meta WHERE key = 'revision'"):
            await self.db.execute("INSERT OR IGNORE INTO meta(key, value) VALUES ('revision', '0')")
        await self.db.executescript(REVISION)
        if await self._one(f"SELECT 1 {CLASS_MISSING} LIMIT 1"):
            await self.db.execute(CLASS_FILL)
        from .rules import regexp
        try:
            await self.db.create_function("pytts_re", 3, regexp, deterministic=True)
        except TypeError:  # older aiosqlite
            await self.db.create_function("pytts_re", 3, regexp)
        if not await self._one("SELECT 1 FROM meta WHERE key = 'schema'"):
            await self.db.execute("INSERT OR IGNORE INTO meta(key, value) VALUES ('schema', ?)", (str(SCHEMA_VERSION),))
        await self.db.commit()
        return self

    async def _fill_dates(self) -> None:
        """media.dated for rows from before it existed: the recording's own date tag, else birth/modified time.
        Only rows a date is found for are written: one with none (a recording known from another node's
        catalogue, without its file's times) was set to NULL again on every open - a write each time, and each
        one marked the recording changed, to publish to the other nodes again."""
        rows = await self.db.execute_fetchall(
            "SELECT id, created, birthtime, mtime_ns FROM media WHERE dated IS NULL LIMIT 200000")
        found = [(d, i) for d, i in ((media_date(c, b, m), i) for i, c, b, m in rows) if d is not None]
        if found:
            await self.db.executemany("UPDATE media SET dated = ? WHERE id = ?", found)

    async def close(self) -> None:
        from . import upkeep
        await upkeep.settle(self)
        if self._side is not None:
            await self._side.close()
            self._side = None
        if self.db is not None:
            await self.db.commit()
            await self.db.close()
            self.db = None

    async def _one(self, sql: str, args: Sequence = ()) -> Optional[Dict[str, Any]]:
        row = await self.db.first(sql, args)  # (in one go: see _Watched.first)
        return dict(row) if row else None

    async def _all(self, sql: str, args: Sequence = ()) -> List[Dict[str, Any]]:
        return [dict(r) for r in await self.db.execute_fetchall(sql, args)]  # (in one go, likewise)

    # -- runs ---------------------------------------------------------------- #
    async def begin_run(self, settings: Dict[str, Any]) -> int:
        cur = await self.db.execute("INSERT INTO runs(started, host, argv, settings) VALUES (?, ?, ?, ?)",
                                    (time.time(), socket.gethostname(), _j(sys.argv), _j(settings)))
        await self.db.commit()
        return cur.lastrowid

    async def end_run(self, run_id: int, summary: Dict[str, Any]) -> None:
        await self.db.execute("UPDATE runs SET finished = ?, summary = ? WHERE id = ?", (time.time(), _j(summary), run_id))
        await self.db.commit()

    async def add_vitals(self, run_id: int, data: Dict[str, Any]) -> None:
        await self.db.execute("INSERT INTO vitals(run_id, t, data) VALUES (?, ?, ?)", (run_id, time.time(), _j(data)))
        await self.db.commit()

    # -- media / results ----------------------------------------------------- #
    async def done(self, path: str, size: int, mtime_ns: int) -> Optional[Dict[str, Any]]:
        """This exact file (same path, size, mtime) with a finished result, if any."""
        return await self._one(
            "SELECT m.id, r.kind, r.status, r.language FROM media m JOIN results r ON r.media_id = m.id "
            "WHERE m.path = ? AND m.size = ? AND m.mtime_ns = ? AND r.kind IN ('ok', 'no speech')",
            (path, size, mtime_ns))

    async def voices_only(self, path: str, size: int, mtime_ns: int) -> Optional[Dict[str, Any]]:
        """This exact file, catalogued with its voices but not transcribed (only_known_voices)."""
        return await self._one(
            "SELECT m.id FROM media m JOIN results r ON r.media_id = m.id "
            "WHERE m.path = ? AND m.size = ? AND m.mtime_ns = ? AND r.kind = 'voices'", (path, size, mtime_ns))

    async def known_voices_in(self, media_id: int) -> List[str]:
        """Named voices (not "Unknown N") among a recording's speakers."""
        rows = await self._all("SELECT DISTINCT v.name FROM speakers sp JOIN voices v ON v.id = sp.voice_id "
                               "WHERE sp.media_id = ? AND COALESCE(v.auto, 0) = 0", (media_id,))
        return [r["name"] for r in rows]

    async def named_voice_vectors(self) -> List[Tuple[str, Any, List[Any]]]:
        """Named voices with their centroid and their speakers' centroids, for telling who speaks in a file."""
        out = []
        for v in await self._all("SELECT id, name, centroid FROM voices WHERE COALESCE(auto, 0) = 0 "
                                 "AND centroid IS NOT NULL"):
            members = await self._all("SELECT centroid FROM speakers WHERE voice_id = ? AND centroid IS NOT NULL",
                                      (v["id"],))
            out.append((v["name"], _vec(v["centroid"]), [_vec(m["centroid"]) for m in members]))
        return out

    async def voice_vectors(self, ids: Iterable[int]) -> List[Tuple[int, str, Any, List[Any]]]:
        """These voices with their print and their speakers' prints: (id, name, centroid, member centroids)."""
        ids = sorted(set(int(i) for i in ids))
        if not ids:
            return []
        marks = ",".join("?" * len(ids))
        members: Dict[int, List[Any]] = {}
        for m in await self._all(f"SELECT voice_id, centroid FROM speakers WHERE voice_id IN ({marks}) "
                                 f"AND centroid IS NOT NULL", ids):
            members.setdefault(m["voice_id"], []).append(_vec(m["centroid"]))
        return [(v["id"], v["name"], _vec(v["centroid"]), members.get(v["id"], [])) for v in await self._all(
            f"SELECT id, name, centroid FROM voices WHERE id IN ({marks}) AND centroid IS NOT NULL", ids)]

    async def voices_of(self, media_id: int) -> List[Dict[str, Any]]:
        """The voices among a recording's speakers: id, name, auto (an "Unknown N")."""
        return await self._all("SELECT DISTINCT v.id, v.name, COALESCE(v.auto, 0) AS auto FROM speakers sp "
                               "JOIN voices v ON v.id = sp.voice_id WHERE sp.media_id = ?", (media_id,))

    REUSABLE = ("ok", "no speech")  # results another file of the same recording can take as its own

    async def same_audio(self, key: str, path: str) -> Optional[Dict[str, Any]]:
        """Another path holding the same recording (the same bytes), done: its transcript can be this one's."""
        return await self._one(
            "SELECT m.id, m.path, m.name, r.kind FROM media m JOIN results r ON r.media_id = m.id "
            "WHERE m.content_key = ? AND m.path != ? AND r.kind IN ('ok', 'no speech') "
            "ORDER BY r.kind = 'ok' DESC, r.reused_from IS NULL DESC, m.id LIMIT 1", (key, path))

    async def same_sound(self, audio_key: str, path: str) -> Optional[Dict[str, Any]]:
        """Another file whose sound decodes to exactly the same samples (re-tagged, re-wrapped), done."""
        return await self._one(
            "SELECT m.id, m.path, m.name, r.kind FROM media m JOIN results r ON r.media_id = m.id "
            "WHERE m.audio_key = ? AND m.path != ? AND r.kind IN ('ok', 'no speech') "
            "ORDER BY r.kind = 'ok' DESC, r.reused_from IS NULL DESC, m.id LIMIT 1", (audio_key, path))

    async def reuse_transcription(self, src_id: int, dst_id: int, audio_key: Optional[str] = None) -> int:
        """The same recording, done as another file: its transcript (every line, with its speaker and translation),
        speakers (their voices and voiceprints too), turns, mood tags and scores, AI notes, and what you gave it -
        title, description, notes, chapters, date, fields, notes on lines - become this file's own, in one
        transaction. What this file already has of its own (a title, notes) stays. Returns the lines copied."""
        r = await self._one("SELECT * FROM results WHERE media_id = ?", (src_id,))
        if not r:
            raise LookupError(f"#{src_id} has nothing to reuse")
        db = self.db

        async def none_yet(table: str) -> bool:
            return not await self._one(f"SELECT 1 FROM {table} WHERE media_id = ? LIMIT 1", (dst_id,))

        await db.execute("DELETE FROM segments WHERE media_id = ?", (dst_id,))
        await db.execute("INSERT INTO segments(media_id, idx, t0, t1, speaker, language, text, translation) "
                         "SELECT ?, idx, t0, t1, speaker, language, text, translation FROM segments "
                         "WHERE media_id = ? ORDER BY idx", (dst_id, src_id))
        await db.execute("DELETE FROM speakers WHERE media_id = ?", (dst_id,))
        for sp in await self._all("SELECT id, label, seconds, turns, centroid, model, voice_id, grouped FROM speakers "
                                  "WHERE media_id = ? ORDER BY id", (src_id,)):
            cur = await db.execute("INSERT INTO speakers(media_id, label, seconds, turns, centroid, model, voice_id, "
                                   "grouped) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                                   (dst_id, sp["label"], sp["seconds"], sp["turns"], sp["centroid"], sp["model"],
                                    sp["voice_id"], sp["grouped"]))
            await db.execute("INSERT INTO windows(speaker_id, t0, t1, emb) SELECT ?, t0, t1, emb FROM windows "
                             "WHERE speaker_id = ? ORDER BY id", (cur.lastrowid, sp["id"]))
        await db.execute("DELETE FROM turns WHERE media_id = ?", (dst_id,))
        await db.execute("INSERT INTO turns(media_id, label, t0, t1) SELECT ?, label, t0, t1 FROM turns "
                         "WHERE media_id = ? ORDER BY t0", (dst_id, src_id))
        for table, cols in (("line_tags", "idx, emotion, events, lang, method, digest"),
                            ("line_scores", "idx, sentiment, method, digest")):
            await db.execute(f"DELETE FROM {table} WHERE media_id = ?", (dst_id,))
            await db.execute(f"INSERT INTO {table}(media_id, {cols}) SELECT ?, {cols} FROM {table} WHERE media_id = ?",
                             (dst_id, src_id))
        if await none_yet("ai_docs"):
            await db.execute("INSERT INTO ai_docs(media_id, kind, title, workflow, prompt, model, content, meta, created, "
                             "voice) SELECT ?, kind, title, workflow, prompt, model, content, meta, created, voice "
                             "FROM ai_docs WHERE media_id = ? ORDER BY id", (dst_id, src_id))
        if await none_yet("notes"):
            await db.execute("INSERT INTO notes(media_id, idx, t, text, created, updated) SELECT ?, idx, t, text, "
                             "created, updated FROM notes WHERE media_id = ? ORDER BY id", (dst_id, src_id))
        if await none_yet("field_values"):
            await db.execute("INSERT INTO field_values(media_id, field_id, value, updated) SELECT ?, field_id, value, "
                             "updated FROM field_values WHERE media_id = ?", (dst_id, src_id))
        # (no UPDATE ... FROM: older SQLite builds don't have it)
        theirs = {c: "(SELECT %s FROM media WHERE id = :src)" % c for c in
                  ("title", "description", "notes", "chapters", "descriptive", "access", "date_set", "audio_key")}
        await db.execute("UPDATE media SET " + ", ".join(f"{c} = COALESCE({c}, {q})" for c, q in theirs.items()
                                                       if c != "audio_key")
                         + f", dated = COALESCE(date_set, {theirs['date_set']}, dated), "
                           f"audio_key = COALESCE(:key, audio_key, {theirs['audio_key']}), extra_at = NULL "
                           "WHERE id = :dst", {"src": src_id, "dst": dst_id, "key": audio_key})
        await db.execute("UPDATE results SET kind = ?, language = ?, urdu_share = ?, probe_hits = ?, model = ?, "
                         "quality = ?, speech = ?, restore = ?, transcript = ?, translation = ?, voice_model = ?, "
                         "edited = ?, names_at = ?, reused_from = ?, updated = ? WHERE media_id = ?",
                         (r["kind"], r["language"], r["urdu_share"], r["probe_hits"], r["model"], r["quality"],
                          r["speech"], r["restore"], r["transcript"], r["translation"], r["voice_model"], r["edited"],
                          r["names_at"], src_id, time.time(), dst_id))
        await db.commit()
        n = await self._one("SELECT COUNT(*) AS n FROM segments WHERE media_id = ?", (dst_id,))
        return n["n"] if n else 0

    async def set_audio_key(self, media_id: int, audio_key: str) -> None:
        await self.db.execute("UPDATE media SET audio_key = ? WHERE id = ?", (audio_key, media_id))
        await self.db.commit()

    async def media_id(self, path: str) -> Optional[int]:
        row = await self._one("SELECT id FROM media WHERE path = ?", (path,))
        return row["id"] if row else None

    async def upsert_media(self, path: Path, fs: Dict[str, Any], info: Dict[str, Any], key: Optional[str],
                           probe: Optional[Dict[str, Any]] = None, archive: Optional[Dict[str, Any]] = None,
                           audio_key: Optional[str] = None) -> int:
        now = time.time()
        vals = dict(path=str(path), name=path.name, ext=path.suffix.lower().lstrip("."), dir=str(path.parent),
                    size=fs.get("size"), mtime_ns=fs.get("mtime_ns"), ctime_ns=fs.get("ctime_ns"),
                    birthtime=fs.get("birthtime"), content_key=key, duration=info.get("duration"),
                    format_name=info.get("format_name"), codec=info.get("codec"), sample_rate=info.get("sample_rate"),
                    channels=None if info.get("channels") is None else str(info.get("channels")),
                    bit_rate=info.get("bit_rate"), has_video=int(bool(info.get("has_video"))),
                    created=info.get("created"), tags=_j(info.get("tags")), probe=_j(probe), archive=_j(archive),
                    dated=media_date(info.get("created"), fs.get("birthtime"), fs.get("mtime_ns")), updated=now,
                    audio_key=audio_key)
        cols = list(vals)
        sets = ", ".join(f"{c} = COALESCE(media.date_set, excluded.{c}, media.{c})" if c == "dated" else
                         f"{c} = COALESCE(excluded.{c}, media.{c})" for c in cols if c != "path")
        await self.db.execute(
            f"INSERT INTO media({', '.join(cols)}, first_seen) VALUES ({', '.join('?' * len(cols))}, ?) "
            f"ON CONFLICT(path) DO UPDATE SET {sets}", [*vals.values(), now])
        row = await self._one("SELECT id FROM media WHERE path = ?", (str(path),))
        if fs.get("deep"):
            from . import fsmeta
            await fsmeta.save(self, row["id"], fs["deep"], commit=False)
        await self.db.commit()
        return row["id"]

    async def save_result(self, media_id: int, run_id: Optional[int], **fields: Any) -> None:
        data = {k: (_j(v) if k in JSON_FIELDS else v) for k, v in fields.items()}
        data.update(media_id=media_id, run_id=run_id, updated=time.time())
        cols = list(data)
        sets = ", ".join(f"{c} = excluded.{c}" for c in cols if c != "media_id")
        await self.db.execute(f"INSERT INTO results({', '.join(cols)}) VALUES ({', '.join('?' * len(cols))}) "
                              f"ON CONFLICT(media_id) DO UPDATE SET {sets}", list(data.values()))
        await self.db.commit()

    async def save_segments(self, media_id: int, segs: Sequence[Tuple[Optional[float], Optional[float], str]],
                            speakers: Sequence[Optional[str]], languages: Sequence[Optional[str]],
                            translations: Optional[Sequence[str]] = None) -> None:
        await self.db.execute("DELETE FROM segments WHERE media_id = ?", (media_id,))
        rows = []
        for i, (t0, t1, text) in enumerate(segs):
            tr = translations[i] if translations is not None and i < len(translations) else None
            rows.append((media_id, i, t0, t1, speakers[i] if i < len(speakers) else None,
                         languages[i] if i < len(languages) else None, text, tr))
        await self.db.executemany("INSERT INTO segments(media_id, idx, t0, t1, speaker, language, text, translation) "
                                  "VALUES (?, ?, ?, ?, ?, ?, ?, ?)", rows)
        await self.db.commit()

    async def set_outputs(self, media_id: int, outputs: Sequence[str]) -> None:
        """The files written next to the recording, just now."""
        await self.db.execute("UPDATE results SET outputs = ?, outputs_at = ? WHERE media_id = ?",
                              (_j(list(outputs)), time.time(), media_id))
        await self.db.commit()

    async def save_translation(self, media_id: int, lines: Sequence[str]) -> None:
        await self.db.executemany("UPDATE segments SET translation = ? WHERE media_id = ? AND idx = ?",
                                  [(t, media_id, i) for i, t in enumerate(lines)])
        await self.db.execute("UPDATE results SET translation = ?, updated = ? WHERE media_id = ?",
                              ("\n".join(lines), time.time(), media_id))
        await self.db.commit()

    async def has_voice(self, media_id: int) -> bool:
        return await self._one("SELECT 1 AS x FROM speakers WHERE media_id = ? LIMIT 1", (media_id,)) is not None

    async def save_voice(self, media_id: int, model: str, speakers: Dict[str, Dict[str, Any]],
                         windows: Sequence[Tuple[float, float, str, Any]],
                         turns: Sequence[Tuple[float, float, str]]) -> None:
        """speakers: label -> {seconds, turns, centroid}; windows: (t0, t1, label, emb) on the media clock."""
        await self.db.execute("DELETE FROM speakers WHERE media_id = ?", (media_id,))
        await self.db.execute("DELETE FROM turns WHERE media_id = ?", (media_id,))
        ids = {}
        for label, sp in speakers.items():
            cur = await self.db.execute(
                "INSERT INTO speakers(media_id, label, seconds, turns, centroid, model) VALUES (?, ?, ?, ?, ?, ?)",
                (media_id, label, sp.get("seconds"), sp.get("turns"), _blob(sp["centroid"]), model))
            ids[label] = cur.lastrowid
        await self.db.executemany("INSERT INTO windows(speaker_id, t0, t1, emb) VALUES (?, ?, ?, ?)",
                                  [(ids[lab], a, b, _blob(e)) for a, b, lab, e in windows if lab in ids])
        await self.db.executemany("INSERT INTO turns(media_id, label, t0, t1) VALUES (?, ?, ?, ?)",
                                  [(media_id, lab, a, b) for a, b, lab in turns])
        await self.db.commit()

    # -- queries ------------------------------------------------------------- #
    async def media(self, path: str) -> Optional[Dict[str, Any]]:
        return await self._one("SELECT m.*, r.kind, r.status, r.language, r.quality, r.speech, r.restore, r.timings, "
                               "r.outputs, r.source, r.voice_model, r.reused_from FROM media m "
                               "LEFT JOIN results r ON r.media_id = m.id "
                               "WHERE m.path = ?", (path,))

    async def media_many(self, paths: Sequence[str]) -> Dict[str, Dict[str, Any]]:
        """media() for many files in one query: path -> row (what scanning a huge list needs)."""
        out: Dict[str, Dict[str, Any]] = {}
        for i in range(0, len(paths), 900):
            part = list(paths[i:i + 900])
            for r in await self._all(f"SELECT m.id, m.path, m.size, m.duration, r.kind, r.voice_model, r.reused_from "
                                     f"FROM media m LEFT JOIN results r ON r.media_id = m.id "
                                     f"WHERE m.path IN ({','.join('?' * len(part))})", part):
                out[r["path"]] = r
        return out

    async def set_voice_model(self, media_id: int, model: Optional[str]) -> None:
        await self.db.execute("UPDATE results SET voice_model = ?, updated = ? WHERE media_id = ?",
                              (model, time.time(), media_id))
        await self.db.commit()

    async def set_speakers(self, media_id: int, speakers: Sequence[Optional[str]]) -> None:
        await self.db.executemany("UPDATE segments SET speaker = ? WHERE media_id = ? AND idx = ?",
                                  [(s, media_id, i) for i, s in enumerate(speakers)])
        await self.db.commit()

    async def segments(self, media_id: int) -> List[Dict[str, Any]]:
        return await self._all("SELECT idx, t0, t1, speaker, language, text, translation FROM segments "
                               "WHERE media_id = ? ORDER BY idx", (media_id,))

    async def turns(self, media_id: int, label: Optional[str] = None) -> List[Dict[str, Any]]:
        if label:
            return await self._all("SELECT label, t0, t1 FROM turns WHERE media_id = ? AND label = ? ORDER BY t0",
                                   (media_id, label))
        return await self._all("SELECT label, t0, t1 FROM turns WHERE media_id = ? ORDER BY t0", (media_id,))

    async def search(self, query: str, language: Optional[str] = None, speaker: Optional[str] = None,
                     path_like: Optional[str] = None, limit: int = 20) -> List[Dict[str, Any]]:
        where, args = [], []
        if self.fts:
            base = ("SELECT m.path, s.idx, s.t0, s.t1, s.speaker, s.language, s.text, s.translation, "
                    "v.name AS voice, snippet(segments_fts, -1, '[', ']', '…', 12) AS snippet, bm25(segments_fts) AS score "
                    "FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid JOIN media m ON m.id = s.media_id "
                    "LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker "
                    "LEFT JOIN voices v ON v.id = sp.voice_id WHERE segments_fts MATCH ?")
            args.append(_fts_query(query))
        else:
            base = ("SELECT m.path, s.idx, s.t0, s.t1, s.speaker, s.language, s.text, s.translation, v.name AS voice, "
                    "s.text AS snippet, 0 AS score FROM segments s JOIN media m ON m.id = s.media_id "
                    "LEFT JOIN speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker "
                    "LEFT JOIN voices v ON v.id = sp.voice_id WHERE (s.text LIKE ? OR s.translation LIKE ?)")
            args += [f"%{query}%", f"%{query}%"]
        if language:
            where.append("s.language = ?")
            args.append(language)
        if speaker:
            where.append("(v.name = ? OR s.speaker = ?)")
            args += [speaker, speaker]
        if path_like:
            where.append("m.path LIKE ?")
            args.append(f"%{path_like}%")
        sql = base + "".join(f" AND {w}" for w in where) + " ORDER BY score LIMIT ?"
        return await self._all(sql, [*args, limit])

    async def speakers(self, path: Optional[str] = None, unnamed: bool = False,
                       voice: Optional[str] = None) -> List[Dict[str, Any]]:
        sql = ("SELECT sp.id, m.path, sp.label, sp.seconds, sp.turns, v.name AS voice FROM speakers sp "
               "JOIN media m ON m.id = sp.media_id LEFT JOIN voices v ON v.id = sp.voice_id")
        where, args = [], []
        if path:
            where.append("m.path = ?")
            args.append(path)
        if unnamed:
            where.append("sp.voice_id IS NULL")
        if voice:
            where.append("v.name = ?")
            args.append(voice)
        sql += (" WHERE " + " AND ".join(where)) if where else ""
        return await self._all(sql + " ORDER BY m.path, sp.label", args)

    async def voices(self) -> List[Dict[str, Any]]:
        """Named voices with how much of them the catalogue holds."""
        return await self._all(
            "SELECT v.id, v.name, COALESCE(v.auto, 0) AS auto, COUNT(sp.id) AS speakers, "
            "COUNT(DISTINCT sp.media_id) AS files, ROUND(COALESCE(SUM(sp.seconds), 0) / 60.0, 1) AS minutes "
            "FROM voices v LEFT JOIN speakers sp ON sp.voice_id = v.id AND sp.media_id NOT IN "
            "(SELECT media_id FROM media_class WHERE COALESCE(chosen, auto) = 'music') GROUP BY v.id "
            "ORDER BY COALESCE(v.auto, 0), CASE WHEN v.auto THEN CAST(substr(v.name, 9) AS INTEGER) END, "
            "v.name COLLATE NOCASE")

    async def speaker_by_id(self, speaker_id: int) -> Optional[Dict[str, Any]]:
        return await self._one("SELECT sp.id, sp.media_id, sp.label, sp.seconds, sp.turns, sp.centroid, m.path, "
                               "v.name AS voice FROM speakers sp JOIN media m ON m.id = sp.media_id "
                               "LEFT JOIN voices v ON v.id = sp.voice_id WHERE sp.id = ?", (speaker_id,))

    async def _refresh_voice(self, voice_id: int) -> None:
        """A voice's print = seconds-weighted mean of its speakers; a voice left with none is removed."""
        import numpy as np
        rows = await self._all("SELECT centroid, seconds, model FROM speakers WHERE voice_id = ?", (voice_id,))
        if not rows:
            await self.db.execute("DELETE FROM voices WHERE id = ?", (voice_id,))
            return
        w = np.array([max(r["seconds"] or 1.0, 1.0) for r in rows])[:, None]
        c = (np.stack([_vec(r["centroid"]) for r in rows]) * w).sum(axis=0)
        c /= max(float(np.linalg.norm(c)), 1e-9)
        await self.db.execute("UPDATE voices SET centroid = ?, model = ?, updated = ? WHERE id = ?",
                              (_blob(c), rows[0]["model"], time.time(), voice_id))

    async def _voice_ids_of(self, speaker_ids: Sequence[int]) -> List[int]:
        if not speaker_ids:
            return []
        marks = ",".join("?" * len(speaker_ids))
        rows = await self._all(f"SELECT DISTINCT voice_id FROM speakers WHERE id IN ({marks}) AND voice_id IS NOT NULL",
                               list(speaker_ids))
        return [r["voice_id"] for r in rows]

    async def unname_speakers(self, speaker_ids: Iterable[int]) -> int:
        ids = list(speaker_ids)
        before = await self._voice_ids_of(ids)
        await self.db.executemany("UPDATE speakers SET voice_id = NULL, grouped = 1 WHERE id = ?", [(i,) for i in ids])
        for vid in before:
            await self._refresh_voice(vid)
        await self.db.commit()
        return len(ids)

    async def rename_voice(self, old: str, new: str) -> str:
        """Rename a voice; renaming onto an existing name merges the two."""
        src = await self.voice(old)
        if not src:
            raise KeyError(old)
        new = new.strip()
        dst = await self.voice(new)
        if dst and dst["id"] != src["id"]:
            # kept so the merge can be undone: the name, its print and which speakers it had
            moved = [r["id"] for r in await self._all("SELECT id FROM speakers WHERE voice_id = ?", (src["id"],))]
            cur = await self.db.execute(
                "INSERT INTO voice_merges(into_id, into_name, into_auto, name, auto, centroid, model, created, "
                "speakers, at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                (dst["id"], dst["name"], dst.get("auto") or 0, src["name"], src.get("auto") or 0, src.get("centroid"),
                 src.get("model"), src.get("created"), json.dumps(moved), time.time()))
            self.last_merge = cur.lastrowid
            await self.db.execute("UPDATE speakers SET voice_id = ? WHERE voice_id = ?", (dst["id"], src["id"]))
            if not src.get("auto"):  # merging a name you gave into an Unknown keeps it yours
                await self.db.execute("UPDATE voices SET auto = 0 WHERE id = ?", (dst["id"],))
            await self.db.execute("DELETE FROM voices WHERE id = ?", (src["id"],))
            await self._refresh_voice(dst["id"])
            await self._policies_follow(src["id"], dst["id"])
            await self.db.commit()
            return "merged"
        await self.db.execute("UPDATE voices SET name = ?, auto = 0, updated = ? WHERE id = ?",
                              (new, time.time(), src["id"]))
        await self.db.commit()
        return "renamed"

    async def _policies_follow(self, gone: int, into: int) -> None:
        """A merged voice's place in collections' voice rules goes to the voice it was merged into."""
        for c in await self._all("SELECT id, voice_policy FROM collections WHERE voice_policy LIKE ?",
                                 (f"%{gone}%",)):
            try:
                p = json.loads(c["voice_policy"])
            except ValueError:
                continue
            chosen = [into if v == gone else v for v in p.get("chosen") or []]
            if chosen != (p.get("chosen") or []):
                p["chosen"] = list(dict.fromkeys(chosen))
                await self.db.execute("UPDATE collections SET voice_policy = ? WHERE id = ?", (json.dumps(p), c["id"]))

    async def merges(self, into: Optional[str] = None, include_undone: bool = False) -> List[Dict[str, Any]]:
        """Voices merged into others (newest first): what each brought, and how much of it is still there."""
        where, args = [], []
        if not include_undone:
            where.append("vm.undone IS NULL")
        if into:
            v = await self.voice(into)
            if not v:
                raise KeyError(into)
            where.append("vm.into_id = ?")
            args.append(v["id"])
        rows = await self._all(
            "SELECT vm.id, vm.name, vm.auto, vm.into_id, COALESCE(v.name, vm.into_name) AS into_name, vm.speakers, "
            "vm.at, vm.undone FROM voice_merges vm LEFT JOIN voices v ON v.id = vm.into_id"
            + (" WHERE " + " AND ".join(where) if where else "") + " ORDER BY vm.at DESC", args)
        out = []
        for r in rows:
            ids = json.loads(r.pop("speakers") or "[]")
            still = []
            if ids:
                marks = ",".join("?" * len(ids))
                still = await self._all(
                    f"SELECT sp.id, sp.media_id, sp.seconds, m.name AS file FROM speakers sp JOIN media m ON "
                    f"m.id = sp.media_id WHERE sp.id IN ({marks}) AND (sp.voice_id = ? OR sp.voice_id IS NULL)",
                    [*ids, r["into_id"]])
            out.append({**r, "auto": bool(r["auto"]), "speakers": len(ids), "still": len(still),
                        "recordings": len({x["media_id"] for x in still}),
                        "seconds": round(sum(x["seconds"] or 0 for x in still), 1)})
        return out

    async def unmerge(self, merge_id: int, name: Optional[str] = None) -> Dict[str, Any]:
        """Undo a merge: the voice comes back (its name, or `name`) with the speakers it brought that are still
        in the one it went into (or unnamed since); both prints are recomputed."""
        m = await self._one("SELECT * FROM voice_merges WHERE id = ?", (merge_id,))
        if not m:
            raise KeyError(f"no merge #{merge_id}")
        if m["undone"]:
            raise ValueError(f"{m['name']} was already taken back out")
        ids = json.loads(m["speakers"] or "[]")
        marks = ",".join("?" * len(ids)) or "NULL"
        still = [r["id"] for r in await self._all(
            f"SELECT id FROM speakers WHERE id IN ({marks}) AND (voice_id = ? OR voice_id IS NULL)", [*ids, m["into_id"]])]
        if not still:
            raise ValueError(f"none of {m['name']}'s speakers are in {m['into_name']} any more")
        want = (name or m["name"]).strip()
        new, n = want, 2
        while await self.voice(new):
            new = f"{want} ({n})"
            n += 1
        now = time.time()
        cur = await self.db.execute(
            "INSERT INTO voices(name, centroid, model, auto, created, updated) VALUES (?, ?, ?, ?, ?, ?)",
            (new, m["centroid"], m["model"], 0 if name else (m["auto"] or 0), m["created"] or now, now))
        vid = cur.lastrowid
        await self.db.executemany("UPDATE speakers SET voice_id = ?, grouped = 1 WHERE id = ?", [(vid, i) for i in still])
        into = await self._one("SELECT id, name FROM voices WHERE id = ?", (m["into_id"],))
        if into and into["name"] == m["into_name"] and m["into_auto"]:
            await self.db.execute("UPDATE voices SET auto = 1 WHERE id = ?", (into["id"],))  # as it was before
        await self._refresh_voice(vid)
        if into:
            await self._refresh_voice(into["id"])
        await self.db.execute("UPDATE voice_merges SET undone = ? WHERE id = ?", (now, merge_id))
        await self.db.commit()
        return {"name": new, "into": into["name"] if into else m["into_name"], "speakers": len(still),
                "media_ids": [r["media_id"] for r in await self._all(
                    f"SELECT DISTINCT media_id FROM speakers WHERE id IN ({','.join('?' * len(still))})", still)]}

    async def delete_voice(self, name: str) -> int:
        """Forget a name; its speakers stay, unnamed. Returns how many speakers it had."""
        v = await self.voice(name)
        if not v:
            raise KeyError(name)
        n = (await self._one("SELECT COUNT(*) AS n FROM speakers WHERE voice_id = ?", (v["id"],)))["n"]
        await self.db.execute("UPDATE speakers SET voice_id = NULL WHERE voice_id = ?", (v["id"],))
        await self.db.execute("DELETE FROM voices WHERE id = ?", (v["id"],))
        await self.db.commit()
        return n

    async def centroids(self) -> Tuple[List[Dict[str, Any]], Any]:
        import numpy as np
        rows = await self._all("SELECT sp.id, m.path, sp.label, sp.seconds, sp.turns, sp.model, sp.centroid, "
                               "v.name AS voice FROM speakers sp JOIN media m ON m.id = sp.media_id "
                               "LEFT JOIN voices v ON v.id = sp.voice_id")
        mat = np.stack([_vec(r.pop("centroid")) for r in rows]) if rows else np.zeros((0, 0), np.float32)
        return rows, mat

    async def windows(self, speaker_id: int):
        import numpy as np
        rows = await self._all("SELECT t0, t1, emb FROM windows WHERE speaker_id = ? ORDER BY t0", (speaker_id,))
        if not rows:
            return [], np.zeros((0, 0), np.float32)
        return [(r["t0"], r["t1"]) for r in rows], np.stack([_vec(r["emb"]) for r in rows])

    async def speaker(self, ref: str) -> Optional[Dict[str, Any]]:
        """A speaker by id ('12') or by 'path:S1'."""
        if ref.isdigit():
            return await self._one("SELECT sp.*, m.path FROM speakers sp JOIN media m ON m.id = sp.media_id "
                                   "WHERE sp.id = ?", (int(ref),))
        path, _, label = ref.rpartition(":")
        return await self._one("SELECT sp.*, m.path FROM speakers sp JOIN media m ON m.id = sp.media_id "
                               "WHERE m.path = ? AND sp.label = ?", (str(Path(path).expanduser().resolve()), label))

    async def voice(self, name: str) -> Optional[Dict[str, Any]]:
        return await self._one("SELECT * FROM voices WHERE name = ?", (name,))

    async def name_speakers(self, name: str, speaker_ids: Iterable[int]) -> int:
        """Attach speakers to a named voice (moving them from any other); every voice touched gets its
        print recomputed (seconds-weighted mean of its speakers)."""
        name = name.strip()
        if not name:
            raise ValueError("empty name")
        now = time.time()
        await self.db.execute("INSERT INTO voices(name, created, updated) VALUES (?, ?, ?) "
                              "ON CONFLICT(name) DO UPDATE SET updated = excluded.updated", (name, now, now))
        vid = (await self._one("SELECT id FROM voices WHERE name = ?", (name,)))["id"]
        ids = list(speaker_ids)
        before = [v for v in await self._voice_ids_of(ids) if v != vid]
        await self.db.executemany("UPDATE speakers SET voice_id = ?, grouped = 1 WHERE id = ?", [(vid, i) for i in ids])
        for v in [vid, *before]:
            await self._refresh_voice(v)
        await self.db.commit()
        return vid

    async def group_speakers(self, media_id: Optional[int] = None, sim: float = 0.70, min_seconds: float = 8.0,
                             regroup: bool = False) -> Dict[str, int]:
        """Put each new speaker under the voice it matches (named or "Unknown N"), or start a new
        "Unknown N". A match needs similarity >= sim to the voice AND to one of its speakers; two speakers
        of one file never join the same voice; speakers with under min_seconds of speech stay unnamed.
        Only speakers not grouped before are touched, so your own naming / unnaming sticks.
        regroup: first dissolve every Unknown voice you haven't renamed, then group everything again.
        The matching is worked out first (reads, then numpy away from the event loop) and written in one short
        transaction at the end: a write transaction held through it would hold up every other writer."""
        import asyncio
        import numpy as np
        auto = {r["id"] for r in await self._all("SELECT id FROM voices WHERE auto = 1")} if regroup else set()
        if regroup:
            where = "(sp.grouped = 0 OR sp.voice_id IS NULL OR sp.voice_id IN (SELECT id FROM voices WHERE auto = 1))"
        else:
            where = "sp.grouped = 0"
        where += " AND sp.media_id = ?" if media_id is not None else ""
        todo = await self._all(f"SELECT sp.id, sp.media_id, sp.seconds, sp.voice_id, sp.centroid, sp.model "
                               f"FROM speakers sp WHERE {where} ORDER BY sp.media_id, sp.seconds DESC",
                               [media_id] if media_id is not None else [])
        out = {"linked": 0, "new": 0, "short": 0}
        if not todo and not regroup:
            return out
        for sp in todo:
            if sp["voice_id"] in auto:
                sp["voice_id"] = None  # dissolved
        # the voices a speaker here could join: the others are never looked at (their print stays below sim)
        vecs = [_vec(sp["centroid"]) for sp in todo if sp["voice_id"] is None and (sp["seconds"] or 0) >= min_seconds]
        voices: Dict[Any, Dict[str, Any]] = {}
        if vecs:
            dim = vecs[0].shape[0]
            mat = np.stack([v / max(float(np.linalg.norm(v)), 1e-9) for v in vecs if v.shape[0] == dim])
            for v in await self._all("SELECT id, centroid FROM voices WHERE centroid IS NOT NULL"):
                c = _vec(v["centroid"])
                if v["id"] in auto or c.shape[0] != dim or float((mat @ c).max()) < sim:
                    continue
                voices[v["id"]] = {"c": c, "members": []}
        members: Dict[Any, List[Tuple[Any, float, Any]]] = {}  # voice -> (raw print, seconds, model), for its new print
        if voices:
            marks = ",".join("?" * len(voices))
            for m in await self._all(f"SELECT voice_id, centroid, seconds, model FROM speakers WHERE voice_id IN ({marks}) "
                                     f"ORDER BY id", list(voices)):
                raw = _vec(m["centroid"])
                voices[m["voice_id"]]["members"].append((raw, m["seconds"] or 1.0))
                members.setdefault(m["voice_id"], []).append((raw, m["seconds"] or 1.0, m["model"]))

        def plan():
            mark, assign, new, touched = [], [], [], set()
            used: Dict[int, set] = {}
            for sp in todo:
                if sp["voice_id"] is not None or (sp["seconds"] or 0) < min_seconds:
                    out["short"] += sp["voice_id"] is None
                    mark.append(sp["id"])
                    continue
                raw = _vec(sp["centroid"])
                c = raw / max(float(np.linalg.norm(raw)), 1e-9)
                taken = used.setdefault(sp["media_id"], set())
                best = None
                for vid, v in sorted(voices.items(), key=lambda kv: -float(kv[1]["c"] @ c)):
                    if float(v["c"] @ c) < sim:
                        break
                    if vid in taken:
                        continue
                    if v["members"] and max(float(m @ c) for m, _ in v["members"]) < sim:
                        continue
                    best = vid
                    break
                if best is None:
                    best = ("new", len(new))
                    new.append(best)
                    voices[best] = {"c": c, "members": []}
                    out["new"] += 1
                else:
                    out["linked"] += 1
                assign.append((sp["id"], best))
                members.setdefault(best, []).append((raw, sp["seconds"] or 1.0, sp["model"]))
                v = voices[best]
                v["members"].append((c, sp["seconds"] or 1.0))
                w = np.array([s_ for _, s_ in v["members"]])[:, None]
                mean = (np.stack([m for m, _ in v["members"]]) * w).sum(axis=0)
                v["c"] = mean / max(float(np.linalg.norm(mean)), 1e-9)
                taken.add(best)
                touched.add(best)
            prints = {}
            for vid in touched:  # as _refresh_voice: the seconds-weighted mean of its speakers' prints
                rows = members[vid]
                w = np.array([max(s_, 1.0) for _, s_, _ in rows])[:, None]
                p = (np.stack([r for r, _, _ in rows]) * w).sum(axis=0)
                prints[vid] = (_blob(p / max(float(np.linalg.norm(p)), 1e-9)), rows[0][2])
            return mark, assign, new, prints
        mark, assign, new, prints = await asyncio.to_thread(plan)

        now = time.time()
        if regroup:
            await self.db.execute("UPDATE speakers SET voice_id = NULL, grouped = 0 WHERE voice_id IN "
                                  "(SELECT id FROM voices WHERE auto = 1)")
            await self.db.execute("DELETE FROM voices WHERE auto = 1")
            await self.db.execute("UPDATE speakers SET grouped = 0 WHERE voice_id IS NULL")
        top = await self._one("SELECT MAX(CAST(substr(name, 9) AS INTEGER)) AS n FROM voices WHERE auto = 1")
        n = (top["n"] or 0) + 1 if top else 1
        ids: Dict[Any, int] = {}
        for key in new:  # numbered now, inside the transaction: another process may have made one meanwhile
            cur = await self.db.execute("INSERT INTO voices(name, auto, created, updated) VALUES (?, 1, ?, ?)",
                                        (f"Unknown {n}", now, now))
            ids[key] = cur.lastrowid
            n += 1
        alive = {r["id"] for r in await self._all("SELECT id FROM voices")}  # (one deleted meanwhile is skipped)
        await self.db.executemany("UPDATE speakers SET grouped = 1 WHERE id = ?", [(i,) for i in mark])
        await self.db.executemany("UPDATE speakers SET voice_id = ?, grouped = 1 WHERE id = ?",
                                  [(ids.get(k, k), sid) for sid, k in assign if ids.get(k, k) in alive])
        await self.db.executemany("UPDATE voices SET centroid = ?, model = ?, updated = ? WHERE id = ?",
                                  [(blob, model, now, ids.get(k, k)) for k, (blob, model) in prints.items()
                                   if ids.get(k, k) in alive])
        await self.db.commit()
        return out

    async def stats(self) -> Dict[str, Any]:
        out: Dict[str, Any] = {"db": str(self.path)}
        for kind, n, secs in await self.db.execute_fetchall(
                "SELECT COALESCE(r.kind, 'unprocessed'), COUNT(*), SUM(m.duration) FROM media m "
                "LEFT JOIN results r ON r.media_id = m.id GROUP BY 1"):
            out.setdefault("files", {})[kind] = {"count": n, "hours": round((secs or 0) / 3600, 2)}
        for key, sql in (("segments", "SELECT COUNT(*) FROM segments"), ("speakers", "SELECT COUNT(*) FROM speakers"),
                         ("voiceprints", "SELECT COUNT(*) FROM windows"), ("named voices", "SELECT COUNT(*) FROM voices"),
                         ("runs", "SELECT COUNT(*) FROM runs")):
            out[key] = (await self.db.execute_fetchall(sql))[0][0]
        langs = await self.db.execute_fetchall("SELECT language, COUNT(*) FROM results WHERE language IS NOT NULL GROUP BY 1")
        out["languages"] = {l: n for l, n in langs}
        out["size_mb"] = round(self.path.stat().st_size / 1e6, 1) if self.path.exists() else 0
        return out


    async def timings(self, runs: int = 5) -> Dict[str, Any]:
        """Where the time goes: seconds per stage summed over transcribed files, their audio hours,
        and the last few runs' speed and GPU use."""
        totals: Dict[str, float] = {}
        hours, files = 0.0, 0
        rows = await self.db.execute_fetchall(
            "SELECT r.timings, m.duration FROM results r JOIN media m ON m.id = r.media_id "
            "WHERE r.kind = 'ok' AND r.timings IS NOT NULL AND m.duration > 0")
        for tj, dur in rows:
            try:
                t = json.loads(tj) or {}
            except ValueError:
                continue
            files += 1
            hours += dur / 3600
            for k, v in t.items():
                if isinstance(v, (int, float)) and not k.endswith("_pieces"):
                    key = "whisper" if k.startswith("whisper") else k
                    totals[key] = totals.get(key, 0.0) + v
        recent = []
        for started, finished, summary in await self.db.execute_fetchall(
                "SELECT started, finished, summary FROM runs WHERE summary IS NOT NULL ORDER BY id DESC LIMIT ?", (runs,)):
            try:
                sm = json.loads(summary) or {}
            except ValueError:
                continue
            recent.append({"started": started, "seconds": sm.get("seconds"), "audio_hours": sm.get("audio_hours"),
                           "x_realtime": sm.get("x_realtime"), "gpu_busy_pct": sm.get("gpu_busy_pct"),
                           "files": sm.get("files")})
        return {"files": files, "audio_hours": round(hours, 3), "stage_seconds": {k: round(v, 1) for k, v in totals.items()},
                "runs": recent}


def _fts_query(q: str) -> str:
    """Plain words -> an FTS5 query (each word prefix-matched); FTS syntax passes through when quoted."""
    q = q.strip()
    if any(op in q for op in ('"', " OR ", " AND ", " NOT ", "NEAR(")):
        return q
    words = [w for w in q.replace("'", " ").split() if w]
    return " ".join(f'"{w}"*' for w in words) or '""'
