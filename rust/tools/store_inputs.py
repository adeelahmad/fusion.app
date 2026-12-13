"""Writes rust/store/inputs.jsonl: the scenes the catalogue unit is recorded on, for
`rust/tools/settings_env.sh rust-anything record rust/store --inputs rust/store/inputs.jsonl`.

In order: reads on the HTTP fixture's catalogue, then writes (runs, media, results, lines, voices: naming,
grouping, merging and undoing), then the catalogue's care (a damaged index found, healed and rebuilt; a
salvage), an empty catalogue, the SQL console and the upkeep on the second connection.
"""

import json
import random
import sqlite3
from pathlib import Path

import numpy as np

REPO = Path(__file__).resolve().parents[2]
OUT = REPO / "rust" / "store" / "inputs.jsonl"
FIXTURE = REPO / "rust" / "fixture" / "home" / "pytts.db"
MEDIA = "/tmp/pytts-rust-fixture/media"
P1 = f"{MEDIA}/2024-03-02 Launch planning.wav"
P2 = f"{MEDIA}/2024-04-15 Budget meeting.wav"
NEW = "/tmp/pytts-rust-store/rec/2025-01-02 New call.wav"
cases = []


def call(fn, *args):
    cases.append({"fn": fn, "args": list(args)})


def vectors():
    """A print near Hina's (it joins her voice), one far from everyone (a new Unknown), and a short one."""
    db = sqlite3.connect(f"file:{FIXTURE}?mode=ro&immutable=1", uri=True)  # leaves no -wal/-shm behind
    hina = np.frombuffer(db.execute("SELECT centroid FROM voices WHERE name = 'Hina'").fetchone()[0],
                         dtype=np.float16).astype(np.float64)
    r = random.Random(11)
    near = [round(float(x) + r.uniform(-0.002, 0.002), 5) for x in hina]
    far = [round(r.uniform(-1, 1), 5) for _ in hina]
    return near, far, [round(r.uniform(-1, 1), 5) for _ in hina]


def reads():
    call("reset", "fixture")
    call("schema")
    for t in ("media", "results", "kg_pairs", "nope"):
        call("columns", t)
    call("one", "SELECT COUNT(*) AS n FROM media", [])
    call("rows", "SELECT id, name, auto FROM voices ORDER BY id", [])
    call("rows", "SELECT ? AS a, ? AS b, ? AS c, ? AS d", [1, "x", 2.5, None])
    call("rows", "SELECT length(?) AS n, ? AS raw", [{"blob": "00ff10"}, {"blob": "beef"}])
    call("one", "SELECT x'00ff' AS b, 1 AS a, 2 AS a", [])
    call("one", "SELECT 1 AS A, 2 AS a, 3 AS x, 4 AS X, 5 AS \"\u00e4\", 6 AS \"\u00c4\"", [])
    call("one", "DELETE FROM media", [])
    call("rows", "  with v AS (SELECT name FROM voices) SELECT COUNT(*) AS n FROM v", [])
    call("one", "SELECT ? AS a", [{"blob": "0g"}])
    call("one", "SELECT ? AS a", [[1]])
    call("one", "SELECT ? AS a", [1, 2])
    call("one", "SELECT 1; SELECT 2", [])
    call("columns", "Media")
    call("rows", "SELECT key, value FROM meta ORDER BY key", [])
    call("one", "SELECT nope FROM media", [])
    call("one", "SELECT * FROM media WHERE id = ?", [99])
    call("rows", "SELECT name FROM media WHERE id IN (?, ?) ORDER BY id DESC", [2, 1])
    call("one", "SELECT pytts_re('part?y', 'Party tonight', 1) AS a, pytts_re('part?y', 'Party', 0) AS b, "
                "pytts_re('(', 'x', 0) AS c, pytts_re(NULL, 'x', 0) AS d, pytts_re('\\d+\\Z', 'room 12', 0) AS e", [])
    call("side_one", "SELECT COUNT(*) AS n FROM segments")
    call("done", P1, 4363374, 1709368200000000000)
    call("done", P1, 1, 1709368200000000000)
    call("voices_only", P1, 4363374, 1709368200000000000)
    for i in (1, 2, 99):
        call("known_voices_in", i)
        call("voices_of", i)
    call("named_voice_vectors")
    for ids in ([1, 2], [], [4, 4, 1], [99]):
        call("voice_vectors", ids)
    call("same_audio", "key-2024-03-02 Launch planning.wav", "/elsewhere/x.wav")
    call("same_audio", "key-2024-03-02 Launch planning.wav", P1)
    call("same_sound", "nope", "/x.wav")
    call("media_id", P1)
    call("media_id", "nope")
    call("media", P1)
    call("media", "nope")
    call("media_many", [P1, P2, "nope"])
    call("media_many", [])
    call("segments", 1)
    call("segments", 99)
    call("turns", 1)
    call("turns", 1, "S2")
    call("turns", 1, "")
    for q, kw in (("party", {}), ("lahore", {}), ("budget contractor", {}), ('"twelve lakh"', {}),
                  ("khana", {"language": "roman-urdu"}), ("khana", {"speaker": "Hina"}), ("budget", {"speaker": "S1"}),
                  ("budget", {"path_like": "2023"}), ("hina", {"limit": 2}), ("", {}), ("it's", {}),
                  ("NEAR(budget contractor)", {}), ("lahore OR party", {}), ("x*", {}), ("-", {}),
                  ("hina NOT dukaan", {}), ("ghar", {"language": "english"})):
        call("search", q, kw.get("language"), kw.get("speaker"), kw.get("path_like"), kw.get("limit", 20))
    for q in ("party", "  two words ", "it's", '"phrase"', "a OR b", "", "x NOT y", "NEAR(a b)", "ک", "a  'b'  c"):
        call("fts_query", q)
    call("stats")
    call("timings", 5)
    call("timings", 1)
    call("speakers", None, False, None)
    call("speakers", P1, False, None)
    call("speakers", None, True, None)
    call("speakers", None, False, "Ali")
    call("speakers", None, False, "nobody")
    call("voices")
    call("speaker_by_id", 1)
    call("speaker_by_id", 99)
    for ref in ("1", f"{P1}:S2", "nope:S1", "x", "007"):
        call("speaker", ref)
    call("voice", "Hina")
    call("voice", "nope")
    call("centroids")
    call("windows", 1)
    call("windows", 99)
    call("merges", None, False)
    call("merges", "Ali", False)
    call("merges", "nope", False)
    for created, birth, mtime in (("2023-05-02T10:11:12.000000Z", None, None), ("2023", None, None),
                                  (None, 1700000000.5, None), (None, None, 1709368200000000000),
                                  ("garbage", None, 5000000000), (None, None, None), ("2023-05-02 10:11:12", None, None),
                                  ("2023/05", None, None), ("2023-13-01", 1.0, None), ("2023:05:02 10:11:12", None, None),
                                  ("", 0.0, 0)):
        call("media_date", created, birth, mtime)
    for t in ("database is locked", "Database Table Is Locked", "SQLITE_BUSY", "disk I/O error", ""):
        call("is_busy", t)
    call("blob_of", [0.1, -2.5, 65504.0, 70000.0, 1e-8, 0.0, -0.0, 0.33333])
    call("vec_of", {"blob": "003c00c0ff7b0000"})
    call("check", False)
    call("check", True)
    call("side_dbs")
    call("check_side")
    for p in ("/Users/a/Library/Mobile Documents/com~apple~CloudDocs/pytts.db", "/home/u/Dropbox/pytts.db",
              "/home/u/dropbox2/pytts.db", "/tmp/pytts-rust-store/pytts.db", "/nonexistent/x/pytts.db"):
        call("risky_place", p)
    for kind, text in (("DatabaseError", "database disk image is malformed"), ("DatabaseError", "file is not a database"),
                       ("OperationalError", "Corrupt"), ("ValueError", "malformed"), ("DatabaseError", "locked")):
        call("is_corrupt", kind, text)
    call("explain")


def console():
    for q, rows, timeout in (("SELECT name FROM voices ORDER BY id", 1000, 5.0), ("SELECT id, name FROM media", 2, 5.0),
                             ("select 1 as one;", 1000, 5.0), ("select 1; select 2", 1000, 5.0), ("", 1000, 5.0),
                             ("  ;  ", 1000, 5.0), ("DELETE FROM media", 1000, 5.0), ("PRAGMA table_info(media)", 1000, 5.0),
                             ("ATTACH DATABASE '/tmp/x.db' AS x", 1000, 5.0), ("SELECT load_extension('x')", 1000, 5.0),
                             ("SELECT nope", 1000, 5.0), ("SELECT centroid FROM voices WHERE id = 1", 1000, 5.0),
                             ("WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT COUNT(*) FROM c",
                              1000, 0.2),
                             ("CREATE TABLE x(a)", 1000, 5.0), ("BEGIN", 1000, 5.0), ("VACUUM", 1000, 5.0),
                             ("WITH v AS (SELECT name FROM voices) SELECT COUNT(*) AS n FROM v", 1000, 5.0),
                             ("SELECT 1.5 AS f, 2 AS i, 'é' AS s, NULL AS n", 1000, 5.0),
                             ("SELECT * FROM segments_fts LIMIT 1", 1000, 5.0)):
        call("sql", q, rows, timeout)
    call("sql_tables")
    call("sql", "SELECT 1", 10, 0.05)
    call("sql", "SELECT 1", 10, 0)
    call("sql", "SELECT COUNT(*) FROM segments s1, segments s2", 10, 0)
    call("sql", "SELECT name FROM voices", 0, 5.0)
    call("sql", "SELECT name FROM voices", 4, 5.0)
    call("sql", "SELECT name FROM voices", 3, 5.0)
    call("sql", "SELECT readfile('/etc/hostname')", 10, 5.0)
    call("sql", "\u00a0SELECT 2;;\u2003", 10, 5.0)


def writes():
    near, far, short = vectors()
    call("begin_run", {"workers": 2, "model": "turbo"})
    call("end_run", 4, {"seconds": 10, "files": 1, "audio_hours": 0.5, "x_realtime": 3.2})
    call("add_vitals", 4, {"cpu": 50.5})
    call("rows", "SELECT id, started, finished, host IS NOT NULL AS host, argv, settings, summary FROM runs "
                 "ORDER BY id", [])
    call("rows", "SELECT * FROM vitals", [])
    call("timings", 2)
    call("set_audio_key", 1, "audio-1")
    call("same_sound", "audio-1", "/other.wav")
    fs = {"size": 10, "mtime_ns": 5000000000, "ctime_ns": 1, "birthtime": None}
    info = {"duration": 3.5, "format_name": "wav", "codec": "pcm_s16le", "sample_rate": 16000, "channels": 1,
            "bit_rate": 256000, "has_video": False, "created": "2024-02-03T04:05:06Z", "tags": {"title": "x", "n": 1}}
    call("upsert_media", NEW, fs, info, "key-new", {"probe": 1}, None, None)
    call("media", NEW)
    call("upsert_media", NEW, {"size": 11}, {"duration": None, "channels": "stereo"}, None, None, {"remote": "r:x"},
         "audio-new")
    call("media", NEW)
    call("upsert_media", "/tmp/pytts-rust-store/rec/LOUD.MP3", {}, {}, None, None, None, None)
    call("media", "/tmp/pytts-rust-store/rec/LOUD.MP3")
    call("save_result", 6, 4, {"kind": "ok", "status": "transcribed (english)", "language": "english",
                               "timings": {"whisper": 1.5, "decode": 0.25}, "outputs": ["txt"], "quality": None,
                               "speech": {"share": 0.9}})
    call("save_result", 6, None, {"nope": 1})
    call("rows", "SELECT media_id, run_id, kind, status, language, timings, outputs, quality, speech, updated "
                 "FROM results WHERE media_id = 6", [])
    call("save_segments", 6, [[0.0, 1.0, "hello there party"], [1.0, 2.5, "second line"], [None, None, "loose"]],
         ["S1"], ["en", "en"], ["hola"])
    call("segments", 6)
    call("search", "hello", None, None, None, 20)
    call("set_outputs", 6, ["txt", "srt"])
    call("rows", "SELECT outputs, outputs_at FROM results WHERE media_id = 6", [])
    call("save_translation", 6, ["uno", "dos"])
    call("segments", 6)
    call("set_speakers", 6, ["S1", "S2"])
    call("set_voice_model", 6, "cam++")
    call("set_voice_model", 6, None)
    call("has_voice", 6)
    speakers = {"S1": {"seconds": 20.0, "turns": 3, "centroid": near}, "S2": {"seconds": 12.0, "turns": 2, "centroid": far},
                "S3": {"seconds": 2.0, "turns": 1, "centroid": short}}
    windows = [[0.0, 1.5, "S1", near], [1.5, 3.0, "S2", far], [3.0, 4.0, "S9", far], [4.0, 4.5, "S3", short]]
    call("save_voice", 6, "cam++", speakers, windows, [[0.0, 1.5, "S1"], [1.5, 3.0, "S2"], [4.0, 4.5, "S3"]])
    call("has_voice", 6)
    call("speakers", NEW, False, None)
    call("rows", "SELECT id, label, seconds, turns, model, voice_id, grouped, length(centroid) AS n FROM speakers "
                 "WHERE media_id = 6 ORDER BY id", [])
    call("windows", 13)
    call("turns", 6, None)
    call("group_speakers", 6, 0.70, 8.0, False)
    call("voices")
    call("rows", "SELECT id, voice_id, grouped FROM speakers WHERE media_id = 6 ORDER BY id", [])
    call("rows", "SELECT id, name, auto, hex(centroid) AS c, model, created, updated FROM voices ORDER BY id", [])
    call("group_speakers", None, 0.70, 8.0, False)
    call("known_voices_in", 6)
    call("name_speakers", "Bilal", [14])
    call("name_speakers", "  Bilal  ", [15])
    call("name_speakers", "", [1])
    call("voices")
    call("voice", "Bilal")
    call("unname_speakers", [15])
    call("speakers", None, True, None)
    call("group_speakers", None, 0.70, 8.0, True)
    call("voices")
    call("rows", "SELECT id, voice_id, grouped FROM speakers ORDER BY id", [])
    call("rename_voice", "Bilal", "Bilal Khan")
    call("rename_voice", "Bilal Khan", "Ali")
    call("rename_voice", "nope", "x")
    call("merges", None, False)
    call("merges", "Ali", False)
    call("unmerge", 1, None)
    call("unmerge", 1, None)
    call("unmerge", 9, None)
    call("merges", None, True)
    call("voices")
    call("rename_voice", "Bilal Khan", "Sara")
    call("unmerge", 2, "Bilal again")
    call("voices")
    call("delete_voice", "Sara")
    call("delete_voice", "Sara")
    call("voices")
    call("reuse_transcription", 1, 6, None)
    call("reuse_transcription", 99, 6, None)
    call("segments", 6)
    call("rows", "SELECT media_id, kind, language, reused_from, transcript IS NOT NULL AS t FROM results "
                 "WHERE media_id = 6", [])
    call("speakers", NEW, False, None)
    call("media", NEW)
    call("stats")
    call("rows", "SELECT key, value FROM meta ORDER BY key", [])
    call("schema")


def care():
    call("damage", "segments_fts")
    call("check", False)
    call("explain")
    call("heal")
    call("explain")
    call("check", False)
    call("search", "party", None, None, None, 20)
    call("damage", "extra_fts")
    call("check", False)
    call("rebuild_indexes", ["extra_fts"])
    call("rebuild_indexes", None)
    call("check", False)
    call("damage", "nope")
    call("salvage", False)
    call("files")
    call("check", False)
    call("media_id", P1)
    call("segments", 2)
    call("check_at", "/nonexistent/x.db", False)


def empty():
    call("reset", "empty")
    call("schema")
    call("columns", "media")
    call("stats")
    call("voices")
    call("search", "x", None, None, None, 20)
    call("group_speakers", None, 0.70, 8.0, False)
    call("group_speakers", None, 0.70, 8.0, True)
    call("merges", None, False)
    call("timings", 5)
    call("check", False)
    call("sql_tables")
    call("rows", "SELECT key, value FROM meta ORDER BY key", [])


def upkeep():
    call("reset", "fixture")
    for scene in ("quick", "slow", "failing", "cancelled", "quick", "nope"):
        call("upkeep_scene", scene)
    call("side_one", "SELECT COUNT(*) AS n FROM voices")
    call("close")
    call("voices")
    call("upkeep_scene", "quick")
    call("close")


def main() -> None:
    reads()
    console()
    writes()
    care()
    empty()
    upkeep()
    OUT.parent.mkdir(parents=True, exist_ok=True)
    with OUT.open("w", encoding="utf-8") as f:
        for c in cases:
            f.write(json.dumps(c, ensure_ascii=False) + "\n")
    print(f"{len(cases)} inputs -> {OUT.relative_to(REPO)}")


if __name__ == "__main__":
    main()
