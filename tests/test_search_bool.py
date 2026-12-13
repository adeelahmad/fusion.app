"""The search box's language: words anywhere (all of them), AND / OR / NOT, ( ), "phrases", -word, fields and
comparisons, your own fields; forgiving about mistakes; the same in selections, saved collections and the CLI."""

import asyncio

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings, with_store  # noqa: F401  (fixtures)

# the demo: 1 launch planning, 2 budget meeting, 3 call from Lahore, 4 launch planning 2, 5 budget review (2023)


def test_parse_is_forgiving():
    from pytts import rules as R
    node, words = R.parse_search('party AND (lahore OR karachi) -holiday speaker:Ali duration>10m')
    assert words == ["party", "lahore", "karachi"]
    assert node["all"][1] == {"any": [{"field": "search", "op": "has", "value": "lahore"},
                                      {"field": "search", "op": "has", "value": "karachi"}]}
    assert node["all"][2] == {"not": {"field": "search", "op": "has", "value": "holiday"}}
    assert {"field": "voice", "op": "is", "value": "Ali"} in node["all"]
    for q in ['(a OR b', 'a ) b', '"twelve lakh', '&', 'not', 'party or', 'NOT NOT x', 'x AND', 'OR x', '-', '""',
              'speaker!=Ali', 'year>2022', 'is:edited -has:notes', 'budget>=1000', 'http://example.com/a?b=c']:
        n, _ = R.parse_search(q)
        R.compile_rule(n)  # never a syntax error
    assert R.parse_search("not")[0] == {"field": "search", "op": "has", "value": "not"}   # a word where it can't be NOT
    assert R.is_boolean("party") is False and R.is_boolean("party lahore") is True
    assert R.has_operators("a -b") and R.has_operators("speaker:Ali") and not R.has_operators("a b")


def test_boolean_search(demo):
    from pytts import catalog as C

    async def go(store):
        async def ids(q, **kw):
            r = await C.search(store, C.Query(q, **kw), facets=False)
            return {x["id"] for x in r["results"]}, r
        assert (await ids("party lahore"))[0] == {1, 3, 4}                # both, anywhere in the recording
        assert (await ids("party -contractor"))[0] == {1, 3, 4}
        assert (await ids("contractor OR party"))[0] == {1, 2, 3, 4, 5}
        assert (await ids("budget AND (kitchen OR doodh)"))[0] == {2, 3, 5}
        assert (await ids('"twelve lakh"'))[0] == {2, 3, 5}
        assert (await ids("NOT party"))[0] == {2, 5}
        assert (await ids("speaker:Hina"))[0] == {1, 4}
        assert (await ids("speaker:Ali -speaker:Sara"))[0] == {2, 5}
        assert (await ids("year:2023"))[0] == {5}
        assert (await ids("year:2024 budget"))[0] == {2, 3}
        assert (await ids("lang:english"))[0] == {2, 5}
        assert (await ids("-lang:english party"))[0] == {1, 3, 4}
        assert (await ids("after:2024-05 before:2024-07"))[0] == {3, 4}
        # forgiving: an unclosed group, an unclosed quote, a lone operator
        assert (await ids("(party OR contractor"))[0] == {1, 2, 3, 4, 5}
        assert (await ids('"twelve lakh'))[0] == {2, 3, 5}
        found, res = await ids(")")
        assert len(found) == 5 and not res["warning"]
        # the words rank and mark the lines shown; a NOT word never marks
        found, res = await ids("party -contractor")
        top = res["results"][0]
        assert top["hits"] >= 1 and any("<mark>" in s["html"] for s in top["snippets"])
        assert all("contractor" not in s["html"] for r in res["results"] for s in r["snippets"])
        # facets count the same recordings
        res = await C.search(store, C.Query("party -contractor"))
        assert sum(v["count"] for v in res["facets"]["language"]["values"]) == 3
        # a field that doesn't exist: its value is searched as words, and it says so
        found, res = await ids("venue:Lahore")
        assert found == {1, 3, 4} and "venue" in res["warning"]
    asyncio.run(with_store(go))


def test_boolean_search_through_the_web(demo):
    """Selections ('all results') and collections saved from a search hold what the search shows."""
    async def go(c, H):
        r = await (await c.get("/api/search", headers=H, params={"q": "party -contractor"})).json()
        assert r["total"] == 3 and r["words"] == ["party"]
        sel = await (await c.post("/api/selection", headers=H, json={"query": {"q": "party -contractor"}})).json()
        assert sel["count"] == 3
        col = await (await c.post("/api/collections", headers=H,
                                  json={"name": "Party, no contractor",
                                        "from_search": {"q": "party -contractor"}})).json()
        got = await (await c.get(f"/api/collections/{col['id']}", headers=H)).json()
        assert got["members"] == 3, got
    run_web(settings(), go)


def test_cli_search_language(demo, capsys, monkeypatch):
    from pytts import commands
    monkeypatch.setenv("PYTTS_HOME", str(demo / "home"))
    assert commands.search(["party", "-contractor", "--db", str(demo / "home" / "pytts.db")]) == 0
    out = capsys.readouterr().out
    assert "3 recordings" in out and "[party" in out.lower()
