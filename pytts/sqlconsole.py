"""Read-only SQL over the catalogue, for the System page (off unless sql_console is on).

Three locks, each enough on its own: the database is opened read-only (SQLite refuses any write), an authorizer lets
through only reading (no INSERT, UPDATE, DELETE, CREATE, DROP, ALTER, ATTACH, DETACH, PRAGMA, transactions or
loading extensions), and a progress handler stops a query that runs too long. At most `max_rows` rows come back."""

import sqlite3
import time
from pathlib import Path
from typing import Any, Dict, List

MAX_ROWS = 1000
TIMEOUT = 5.0

_READ = {sqlite3.SQLITE_SELECT, sqlite3.SQLITE_READ, sqlite3.SQLITE_FUNCTION, sqlite3.SQLITE_RECURSIVE}
# functions that write, sleep or reach outside the database
_DENY_FUNCTIONS = {"load_extension", "readfile", "writefile", "edit", "fts3_tokenizer", "zipfile", "sqlar_compress",
                   "sqlar_uncompress"}


def _authorizer(action: int, arg1: Any, arg2: Any, db: Any, source: Any) -> int:
    if action not in _READ:
        return sqlite3.SQLITE_DENY
    if action == sqlite3.SQLITE_FUNCTION and str(arg2 or "").lower() in _DENY_FUNCTIONS:
        return sqlite3.SQLITE_DENY
    return sqlite3.SQLITE_OK


def run(db_path: str, query: str, max_rows: int = MAX_ROWS, timeout: float = TIMEOUT) -> Dict[str, Any]:
    """{columns, rows, truncated, ms}; raises ValueError with SQLite's words when the query is refused or fails."""
    q = (query or "").strip().rstrip(";").strip()
    if not q:
        raise ValueError("write a query, e.g. SELECT name, type FROM kg_entities LIMIT 20")
    if ";" in q:
        raise ValueError("one statement at a time")
    path = Path(db_path).expanduser().resolve()
    conn = sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=2.0, check_same_thread=False)
    try:
        conn.set_authorizer(_authorizer)
        start = time.monotonic()
        conn.set_progress_handler(lambda: 1 if time.monotonic() - start > timeout else 0, 20000)
        try:
            cur = conn.execute(q)
            rows: List[List[Any]] = []
            for row in cur:
                if len(rows) >= max_rows:
                    return {"columns": [d[0] for d in cur.description or ()], "rows": rows, "truncated": True,
                            "ms": round((time.monotonic() - start) * 1000)}
                rows.append([v if not isinstance(v, bytes) else f"<{len(v)} bytes>" for v in row])
        except sqlite3.OperationalError as e:
            if "interrupted" in str(e):
                raise ValueError(f"stopped after {timeout:g} seconds: narrow it down or add a LIMIT") from None
            raise ValueError(str(e)) from None
        except sqlite3.DatabaseError as e:
            msg = str(e)
            if "not authorized" in msg or "prohibited" in msg:
                raise ValueError("read-only: only SELECT (and WITH ... SELECT) runs here") from None
            raise ValueError(msg) from None
        return {"columns": [d[0] for d in cur.description or ()], "rows": rows, "truncated": False,
                "ms": round((time.monotonic() - start) * 1000)}
    finally:
        conn.close()


def tables(db_path: str) -> List[Dict[str, Any]]:
    """The tables and their columns, for the console's list."""
    path = Path(db_path).expanduser().resolve()
    conn = sqlite3.connect(f"file:{path}?mode=ro", uri=True, timeout=2.0)
    try:
        out = []
        for (name,) in conn.execute("SELECT name FROM sqlite_master WHERE type IN ('table', 'view') AND name NOT LIKE "
                                    "'sqlite_%' AND name NOT LIKE '%_fts%' ORDER BY name").fetchall():
            cols = [r[1] for r in conn.execute(f"PRAGMA table_info(\"{name}\")").fetchall()]
            out.append({"name": name, "columns": cols})
        return out
    finally:
        conn.close()
