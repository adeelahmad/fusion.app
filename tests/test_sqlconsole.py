"""2.13: the read-only SQL console: SELECTs run, nothing writes (read-only file, authorizer, one statement), long
queries stop, at most 1000 rows; off unless sql_console is on (403)."""

import sqlite3

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings  # noqa: F401  (fixtures)


def _db(tmp_path):
    p = tmp_path / "c.db"
    c = sqlite3.connect(p)
    c.execute("CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT, data BLOB)")
    c.executemany("INSERT INTO t (name, data) VALUES (?, ?)", [(f"n{i}", b"xy") for i in range(1500)])
    c.commit()
    c.close()
    return str(p)


def test_reads_and_refuses_writes(tmp_path):
    from pytts import sqlconsole as SQ
    db = _db(tmp_path)
    r = SQ.run(db, "SELECT id, name, data FROM t WHERE id <= 3")
    assert r["columns"] == ["id", "name", "data"] and r["rows"][0] == [1, "n0", "<2 bytes>"] and not r["truncated"]
    r = SQ.run(db, "WITH x AS (SELECT id FROM t) SELECT COUNT(*) FROM x;")
    assert r["rows"] == [[1500]]
    big = SQ.run(db, "SELECT * FROM t")
    assert len(big["rows"]) == 1000 and big["truncated"]
    for bad in ("DELETE FROM t", "UPDATE t SET name = 'x'", "INSERT INTO t (name) VALUES ('x')", "DROP TABLE t",
                "CREATE TABLE u (a)", "PRAGMA journal_mode=DELETE", "ATTACH DATABASE ':memory:' AS m",
                "SELECT load_extension('x')", "SELECT 1; DELETE FROM t", "BEGIN", ""):
        try:
            SQ.run(db, bad)
            raise AssertionError(f"ran: {bad}")
        except ValueError:
            pass
    assert SQ.run(db, "SELECT COUNT(*) FROM t")["rows"] == [[1500]]          # nothing changed
    try:
        SQ.run(db, "WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM r) SELECT COUNT(*) FROM r", timeout=0.3)
        raise AssertionError("never stopped")
    except ValueError as e:
        assert "stopped after" in str(e)
    assert any(x["name"] == "t" and "name" in x["columns"] for x in SQ.tables(db))


def test_console_is_off_unless_turned_on(demo):
    async def off(c, H):
        r = await c.post("/api/sql", headers=H, json={"query": "SELECT 1"})
        assert r.status == 403 and "off" in (await r.json())["error"]
    run_web(settings(), off)

    async def on(c, H):
        r = await c.post("/api/sql", headers=H, json={"query": "SELECT COUNT(*) AS n FROM media"})
        assert r.status == 200 and (await r.json())["rows"][0][0] >= 1
        r = await c.post("/api/sql", headers=H, json={"query": "DELETE FROM media"})
        assert r.status == 400
        t = await (await c.get("/api/sql/tables", headers=H)).json()
        assert any(x["name"] == "media" for x in t["tables"])
        f = await (await c.get("/api/find?q=wed", headers=H)).json()
        assert set(f) >= {"recordings", "people", "graph", "collections", "claims"}
    run_web(settings(sql_console=True), on)
