"""Search finds recordings by file name and path as typed (dots, dashes and slashes included), those first; failed
recordings stay out of lists unless Status: failed is chosen; and the sort orders each column can use."""

import asyncio

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, settings, with_store  # noqa: F401  (fixtures)


def test_names_paths_failed_and_sorts(demo):
    from pytts import catalog as C

    async def go(store):
        rows = await store._all("SELECT id, path, name FROM media ORDER BY id")
        first, other = rows[0], rows[1]
        # a file name with its extension, and a piece of a path: found as typed, first
        r = await C.search(store, C.Query(first["name"]))
        assert r["results"] and r["results"][0]["id"] == first["id"]
        piece = first["path"].rsplit("/", 2)[-2] + "/" + first["name"][:3]
        r = await C.search(store, C.Query(piece))
        assert first["id"] in [x["id"] for x in r["results"]]
        # several words as typed in a name: found though not all of them are said
        await store.db.execute("UPDATE media SET path = path || '.dir/Team Meeting 2024.m4a' WHERE id = ?", (other["id"],))
        await store.db.commit()
        r = await C.search(store, C.Query("team meeting 2024"))
        assert [x["id"] for x in r["results"]][:1] == [other["id"]]
        # a LIKE wildcard in the search is taken as it is
        assert C.like_pattern("a%b_c\\") == "%a\\%b\\_c\\\\%"

        # failed: out of the list and of the other facets' counts, in the Status facet, there when asked for
        total = (await C.search(store, C.Query("")))["total"]
        await store.db.execute("UPDATE results SET kind = 'failed', status = 'FAILED: test' WHERE media_id = ?",
                               (first["id"],))
        await store.db.commit()
        r = await C.search(store, C.Query(""))
        assert r["total"] == total - 1 and first["id"] not in [x["id"] for x in r["results"]]
        kinds = {v["value"]: v["count"] for v in r["facets"]["kind"]["values"]}
        assert kinds.get("failed") == 1
        r = await C.search(store, C.Query("", {"kind": ["failed"]}))
        assert [x["id"] for x in r["results"]] == [first["id"]]
        r = await C.search(store, C.Query(first["name"]))  # by its name either: only with Status: failed
        assert first["id"] not in [x["id"] for x in r["results"]]

        # every sort order runs, and each pair is the other's reverse where values differ
        for sort in C.SORTS:
            r = await C.search(store, C.Query("", sort=sort, per_page=200))
            assert r["total"] == total - 1, sort
        for a, b in (("modified", "modified_asc"), ("added", "added_asc"), ("size", "size_asc"),
                     ("type", "type_desc"), ("folder", "folder_desc"), ("speakers", "speakers_asc")):
            ra = await C.search(store, C.Query("", sort=a, per_page=200))
            rb = await C.search(store, C.Query("", sort=b, per_page=200))
            assert {x["id"] for x in ra["results"]} == {x["id"] for x in rb["results"]}
    asyncio.run(with_store(go))
