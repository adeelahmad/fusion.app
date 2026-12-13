"""Copy the collection indexes' vectors from the Python app's LanceDB tables into the Rust app's store.

The Python app kept each embedding model's passages in a LanceDB table (<home>/lancedb/chunks_<model>);
the Rust app keeps them in SQLite (<home>/lancedb/vectors.db, table `chunks`, one row per passage, the
vector as little-endian float32). Both share the catalogue's `rag_index` (which recordings are indexed, by
which model). Run this once with the Python that ran the app (it needs lancedb and pyarrow), and the Rust
app answers from the vectors you already have instead of embedding every recording again (which, with an AI
provider's embeddings, costs money and time).

    python3 rust/tools/migrate_rag_vectors.py [--home ~/.config/pytts] [--db <catalogue>] [--dry-run]

Safe to run again: a (model, recording) already in vectors.db is left as it is. Nothing is deleted from
LanceDB. Exit status 0 when every table it found was read.
"""

import argparse
import os
import re
import sqlite3
import struct
import sys
from pathlib import Path

SCHEMA = ("CREATE TABLE IF NOT EXISTS chunks (model TEXT NOT NULL, media_id INTEGER NOT NULL, t0 REAL, t1 REAL, "
          "first INTEGER, last INTEGER, speakers TEXT, text TEXT, vector BLOB NOT NULL); "
          "CREATE INDEX IF NOT EXISTS chunks_by ON chunks(model, media_id);")


def table_name(model_id: str) -> str:
    """rag.py's `_table_name`."""
    return "chunks_" + re.sub(r"[^A-Za-z0-9]+", "_", model_id).strip("_").lower()[:80]


def table_names(db) -> list:
    if hasattr(db, "list_tables"):  # newer LanceDB: a listing (with .tables), older: a list
        got = db.list_tables()
        got = getattr(got, "tables", got)
        return [getattr(t, "name", t) for t in got]
    return list(db.table_names())


def main(argv=None) -> int:
    home_default = os.environ.get("PYTTS_HOME") or str(Path.home() / ".config" / "pytts")
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--home", default=home_default, help="pytts's home (default: PYTTS_HOME or ~/.config/pytts)")
    p.add_argument("--db", default=None, help="the catalogue (default: <home>/pytts.db)")
    p.add_argument("--dry-run", action="store_true", help="say what would be copied, copy nothing")
    a = p.parse_args(argv)
    home = Path(a.home).expanduser()
    catalogue = Path(a.db).expanduser() if a.db else home / "pytts.db"
    lance_dir = home / "lancedb"
    if not lance_dir.is_dir():
        print(f"no LanceDB folder at {lance_dir}: nothing to copy")
        return 0
    try:
        import lancedb  # noqa: F401
    except ImportError as e:
        print(f"this needs the Python that ran pytts (lancedb isn't importable here: {e})", file=sys.stderr)
        return 2
    import lancedb
    db = lancedb.connect(str(lance_dir))
    tables = set(table_names(db))
    # which model ids the catalogue knows (rag_index), so each table maps back to its model id
    models = set()
    if catalogue.is_file():
        con = sqlite3.connect(f"file:{catalogue}?mode=ro", uri=True)
        try:
            models = {r[0] for r in con.execute("SELECT DISTINCT model FROM rag_index")}
        except sqlite3.OperationalError:
            models = set()
        con.close()
    by_table = {table_name(m): m for m in models}
    unknown = sorted(t for t in tables if t.startswith("chunks_") and t not in by_table)
    out = sqlite3.connect(str(lance_dir / "vectors.db"))
    out.executescript(SCHEMA)
    have = {(m, mid) for m, mid in out.execute("SELECT DISTINCT model, media_id FROM chunks")}
    copied = skipped = 0
    for name, model in sorted(by_table.items()):
        if name not in tables:
            continue
        rows = db.open_table(name).to_arrow().to_pylist()
        new = [r for r in rows if (model, int(r["media_id"])) not in have]
        skipped += len(rows) - len(new)
        if a.dry_run:
            print(f"{name}: {len(new)} passages to copy as {model!r} ({len(rows) - len(new)} already there)")
            continue
        batch = []
        for r in new:
            vec = r["vector"] or []
            batch.append((model, int(r["media_id"]), r.get("t0"), r.get("t1"), r.get("first"), r.get("last"),
                          r.get("speakers"), r.get("text"), struct.pack(f"<{len(vec)}f", *vec)))
        with out:
            out.executemany("INSERT INTO chunks(model, media_id, t0, t1, first, last, speakers, text, vector) "
                            "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)", batch)
        copied += len(batch)
        print(f"{name}: {len(batch)} passages copied as {model!r}")
    out.close()
    for t in unknown:
        print(f"{t}: no model in the catalogue's rag_index names this table: left as it is")
    print(f"done: {copied} copied, {skipped} already there" + (" (dry run)" if a.dry_run else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
