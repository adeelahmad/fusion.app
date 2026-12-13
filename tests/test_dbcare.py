"""The catalogue's check and repair: a damaged search index is found and rebuilt (nothing lost, pytts running);
a damaged file is salvaged row by row into a new catalogue, the damaged one kept aside."""
import asyncio
import sqlite3
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from pytts import dbcare as DC  # noqa: E402
from pytts.store import Store  # noqa: E402


def _make(db: Path, lines: int = 400) -> None:
    async def go():
        st = await Store(str(db)).open()
        await st.db.execute("INSERT INTO media(id, path, name, size, mtime_ns) VALUES (1, '/x/a.wav', 'a.wav', 1, 1)")
        await st.db.executemany(
            "INSERT INTO segments(media_id, idx, t0, t1, speaker, language, text, translation) VALUES (1, ?, ?, ?, 'S1', 'en', ?, NULL)",
            [(i, i * 2.0, i * 2.0 + 1.5, f"line {i} about the budget and the garden club number{i}") for i in range(lines)])
        await st.db.commit()
        await st.close()
    asyncio.run(go())


def test_a_damaged_search_index_is_found_and_rebuilt(tmp_path):
    db = tmp_path / "pytts.db"
    _make(db)
    assert DC.check(db)["ok"]
    con = sqlite3.connect(str(db))
    # take words out of the index that a line never had: the index no longer matches the lines
    con.execute("INSERT INTO segments_fts(segments_fts, rowid, text, translation) VALUES ('delete', 3, 'words it never had', NULL)")
    con.commit()
    con.close()
    found = DC.check(db)
    assert not found["ok"] and found["file"] == "ok" and found["only_indexes"]
    assert found["indexes"]["segments_fts"] != "ok"
    done = DC.rebuild_indexes(db)
    assert done["segments_fts"] == "rebuilt"
    after = DC.check(db, thorough=True)
    assert after["ok"], after
    con = sqlite3.connect(str(db))
    assert con.execute("SELECT COUNT(*) FROM segments_fts WHERE segments_fts MATCH 'garden'").fetchone()[0] == 400
    con.close()


def test_a_damaged_file_is_salvaged_and_the_damaged_one_kept(tmp_path):
    db = tmp_path / "pytts.db"
    _make(db, 3000)
    con = sqlite3.connect(str(db))
    con.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    pages = con.execute("PRAGMA page_count").fetchone()[0]
    size = con.execute("PRAGMA page_size").fetchone()[0]
    con.close()
    assert pages > 20
    # scribble over a page in the middle (a crash mid-write, a sync tool copying under SQLite)
    with open(db, "r+b") as f:
        f.seek(size * (pages // 2))
        f.write(b"\xde\xad\xbe\xef" * (size // 4))
    found = DC.check(db)
    assert not found["ok"]
    out = DC.salvage(db, log=lambda *_: None)
    assert Path(out["damaged_kept_as"]).exists()
    after = DC.check(db, thorough=True)
    assert after["file"] == "ok" and after["ok"], after
    con = sqlite3.connect(str(db))
    kept = con.execute("SELECT COUNT(*) FROM segments").fetchone()[0]
    assert 0 < kept <= 3000
    assert con.execute("SELECT COUNT(*) FROM media").fetchone()[0] == 1
    con.close()


def test_synced_folders_are_named(tmp_path):
    assert DC.risky_place(Path("/Users/x/Library/Mobile Documents/com~apple~CloudDocs/pytts/pytts.db"))
    assert DC.risky_place(Path("/Users/x/SynologyDrive/pytts.db"))
    assert DC.risky_place(tmp_path / "pytts.db") is None


def test_the_api_heals_an_index_after_a_malformed_error(tmp_path):
    db = tmp_path / "pytts.db"
    _make(db)
    con = sqlite3.connect(str(db))
    con.execute("INSERT INTO segments_fts(segments_fts, rowid, text, translation) VALUES ('delete', 5, 'not these words', NULL)")
    con.commit()
    con.close()
    DC._HEAL.update(task=None, last=None, at=0.0)

    async def go():
        assert DC.heal_soon(db)
        await DC._HEAL["task"]
    asyncio.run(go())
    last = DC.last_heal()
    assert last["rebuilt"].get("segments_fts") == "rebuilt" and last["after"]["ok"]
    assert "rebuilt" in DC.explain(db)
