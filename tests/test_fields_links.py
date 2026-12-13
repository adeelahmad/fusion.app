"""2.14: fields on every kind (recordings, collections, people, names, links), a set per kind and sub-type, fields a
collection gives its members (with a default they inherit), several-of-a-list and links to other things; links'
dates and confidence; two-way kinds and reverse pairs (kept one way, read from either side)."""

import asyncio

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_graph_ops import _built, _ids
from test_web import demo, run_web, settings, with_store  # noqa: F401  (fixtures)


def test_recording_fields_new_types_and_collection_inheritance(demo):
    from pytts import collect as K, fieldsets as FS, metadata as MD

    async def go(store):
        c = await K.create(store, "Clients")
        await K.set_items(store, c["id"] if isinstance(c, dict) else c, add=[1, 2])
        cid = c["id"] if isinstance(c, dict) else c
        await K.ensure_fresh(store, cid)
        # several of a list, and links to other things
        f = await MD.add_field(store, "Topics", "multichoice", {"choices": ["money", "clients", "travel"]})
        await MD.add_field(store, "Related", "ref", {"kinds": ["recording", "person"]})
        await MD.set_values(store, [1], {"Topics": ["money", "clients", "money"], "Related": "m2, v1"})
        vals = {v["name"]: v for v in await MD.values(store, 1)}
        assert vals["topics"]["value"] == ["money", "clients"]
        assert [r["kind"] for r in vals["related"]["refs"]] == ["recording", "person"] and vals["related"]["refs"][0]["href"]
        for bad in ({"Topics": "sports"}, {"Related": "e5"}, {"Related": "x9"}):
            try:
                await MD.set_values(store, [1], bad)
                raise AssertionError(f"took {bad}")
            except ValueError:
                pass
        assert f["type"] == "multichoice"
        # a field the collection gives its members, with a default they inherit until they have their own
        g = await MD.add_field(store, "Stage", "choice", {"choices": ["new", "done"], "default": "new"}, collection_id=cid)
        assert g["collection_id"] == cid and g["options"]["default"] == "new"
        member = {v["name"]: v for v in await MD.values(store, 1)}
        assert member["stage"]["value"] == "new" and member["stage"]["inherited"] and member["stage"]["collection"] == "Clients"
        assert "stage" not in {v["name"] for v in await MD.values(store, 3)}          # not a member: hasn't got it
        await FS.put(store, "m1", {"Stage": "done"})
        member = {v["name"]: v for v in await MD.values(store, 1)}
        assert member["stage"]["value"] == "done" and not member["stage"]["inherited"]
        try:
            await FS.put(store, "m3", {"Stage": "done"})                              # its collection's, not its own
            raise AssertionError("set a field it hasn't got")
        except LookupError:
            pass
        try:
            await MD.add_field(store, "Stage")                                         # names stay one per recording
            raise AssertionError("two fields called stage")
        except ValueError as e:
            assert "Clients" in str(e)
        assert [x["name"] for x in await MD.fields(store, collection=cid)] == ["stage"]
        # the collection goes: so do the fields it gave and their values
        await K.delete(store, cid)
        assert "stage" not in {v["name"] for v in await MD.values(store, 1)}
        assert not await store._one("SELECT 1 FROM fields WHERE name = 'stage'")
    asyncio.run(with_store(go))


def test_fields_on_every_kind(demo):
    from pytts import collect as K, fieldsets as FS, graph as G

    async def go(store):
        await _built(store)
        ids = _ids(await G.view(store, "all", min_links=1))
        lahore, sara = int(ids["Lahore"][1:]), ids["Sara"]
        c = await K.create(store, "Trips")
        cid = c["id"] if isinstance(c, dict) else c
        await FS.add_def(store, "collection", "Owner", "ref", {"kinds": ["person"], "multiple": False})
        await FS.add_def(store, "person", "Role", "choice", {"choices": ["client", "colleague"]})
        await FS.add_def(store, "entity", "Population", "number", subtype="Location")
        await FS.add_def(store, "entity", "Source", "url")
        await FS.add_def(store, "link", "Since", "date", subtype="works in")
        voice = await store._one("SELECT id FROM voices ORDER BY id LIMIT 1")
        await FS.put(store, f"c{cid}", {"Owner": f"v{voice['id']}"})
        got = await FS.get(store, f"c{cid}")
        assert got["fields"][0]["refs"][0]["kind"] == "person"
        await FS.put(store, f"v{voice['id']}", {"Role": "client"})
        assert (await FS.get(store, f"v{voice['id']}"))["fields"][0]["value"] == "client"
        # a name's set: the kind's fields and its type's own
        place = await FS.get(store, f"e{lahore}")
        assert place["subtype"] == "Location" and {f["name"] for f in place["fields"]} == {"population", "source"}
        await FS.put(store, f"e{lahore}", {"Population": "13,000,000", "Source": "en.wikipedia.org/wiki/Lahore"})
        place = {f["name"]: f["value"] for f in (await FS.get(store, f"e{lahore}"))["fields"]}
        assert place == {"population": 13000000, "source": "https://en.wikipedia.org/wiki/Lahore"}
        person = await store._one("SELECT id FROM kg_entities WHERE type = 'Person' ORDER BY id LIMIT 1")
        assert {f["name"] for f in (await FS.get(store, f"e{person['id']}"))["fields"]} == {"source"}
        try:
            await FS.put(store, f"e{person['id']}", {"Population": 5})
            raise AssertionError("a person took a place's field")
        except LookupError:
            pass
        for bad in ("x1", "e0", "m-3"):
            try:
                await FS.get(store, bad)
                raise AssertionError(bad)
            except ValueError:
                pass
        # merging two names: the gone one's values move where the kept one has none
        other = await store._one("SELECT id FROM kg_entities WHERE type = 'Location' AND id != ? LIMIT 1", (lahore,))
        if other:
            await FS.put(store, f"e{other['id']}", {"Population": 7, "Source": "x.org"})
            await G.merge(store, lahore, [other["id"]])
            kept = {f["name"]: f["value"] for f in (await FS.get(store, f"e{lahore}"))["fields"]}
            assert kept["population"] == 13000000
        # the sets, by kind and sub-type
        assert [d["name"] for d in await FS.defs(store, "entity", "Location")] == ["source", "population"]
        assert [d["name"] for d in await FS.defs(store, "entity", "Person")] == ["source"]
        try:
            await FS.add_def(store, "entity", "Source", subtype="Location")             # the kind has it already
            raise AssertionError("two fields called source")
        except ValueError:
            pass
        assert sara
    asyncio.run(with_store(go))


def test_two_way_and_reverse_kinds(demo):
    from pytts import graph as G, graph_links as GLK

    async def go(store):
        await _built(store)
        ids = _ids(await G.view(store, "all", min_links=1))
        a, b = int(ids["Lahore"][1:]), int(ids["Khan"][1:])
        # said both ways, then the kind made two-way: one link, no arrow
        r1 = await G.relation(store, a, b, "is twinned with", "yours")
        r2 = await G.relation(store, b, a, "is twinned with", "yours")
        assert r1 != r2
        out = await GLK.set_kind(store, "is twinned with", two_way=True)
        assert out["brought_in_line"] == 1
        assert (await store._one("SELECT COUNT(*) AS n FROM kg_relations WHERE type = 'is twinned with'"))["n"] == 1
        assert await G.relation(store, b, a, "is twinned with", "yours") in (r1, r2)   # the other way: the same link
        e = next(x for x in (await G.view(store, "all", min_links=1))["edges"] if x["label"] == "is twinned with")
        assert e.get("both")
        # a reverse pair: "reports to" kept as "is the manager of", the other way round
        child = await G.relation(store, a, b, "reports to", "yours")
        await GLK.set_kind(store, "is the manager of", reverse="reports to")
        row = await store._one("SELECT src, dst, type FROM kg_relations WHERE id = ?", (child,))
        assert (row["src"], row["dst"], row["type"]) == (b, a, "is the manager of")
        again = await G.relation(store, a, b, "reports to", "yours")              # said again: the same link
        assert again == child
        new = await G.relation(store, a, b, "is the manager of", "yours")
        rows = (await G.entity(store, b))["relations"]
        mine = {r["id"]: r for r in rows}
        assert mine[child]["seen_as"] == "is the manager of" and mine[child]["outgoing"]
        assert (await G.entity(store, a))["relations"] and next(
            r for r in (await G.entity(store, a))["relations"] if r["id"] == child)["seen_as"] == "reports to"
        assert new != child
        # the reverse can't be set up twice, nor be two-way at once
        for kw in ({"typ": "reports to", "two_way": True}, {"typ": "is the parent of", "reverse": "reports to"},
                   {"typ": "is the manager of", "two_way": True, "reverse": "reports to"},
                   {"typ": "mentioned with", "two_way": False}):
            try:
                await GLK.set_kind(store, **kw)
                raise AssertionError(kw)
            except ValueError:
                pass
        kinds = await GLK.kinds(store)
        assert kinds["reports to"]["reverse"] == "is the manager of" and not kinds["reports to"]["canonical"]
        await GLK.clear_kind(store, "is the manager of")
        assert "reports to" not in await GLK.kinds(store)
    asyncio.run(with_store(go))


def test_link_dates_confidence_and_fields(demo):
    from pytts import fieldsets as FS, graph as G
    from pytts.web.graph_api import compact

    async def go(store):
        await _built(store)
        ids = _ids(await G.view(store, "all", min_links=1))
        rid = await G.relation(store, int(ids["Khan"][1:]), int(ids["Lahore"][1:]), "works in", "yours")
        await store.db.commit()
        await G.edit_relation(store, rid, {"valid_from": "2021-03", "valid_to": "2024", "confidence": "80%"})
        row = await store._one("SELECT valid_from, valid_to, confidence FROM kg_relations WHERE id = ?", (rid,))
        assert dict(row) == {"valid_from": "2021-03", "valid_to": "2024", "confidence": 0.8}
        for bad in ({"valid_to": "2019"}, {"valid_from": "March"}, {"confidence": 250}, {"confidence": "sure"}):
            try:
                await G.edit_relation(store, rid, bad)
                raise AssertionError(bad)
            except ValueError:
                pass
        await G.edit_relation(store, rid, {"confidence": ""})
        assert (await store._one("SELECT confidence FROM kg_relations WHERE id = ?", (rid,)))["confidence"] is None
        g = await G.view(store, "all", min_links=1)
        e = next(x for x in g["edges"] if x.get("relation_id") == rid)
        assert e["valid_from"] == "2021-03" and "confidence" not in e
        c = compact(g)
        assert any(v[0] == "2021-03" for v in c["edges"]["x"].values()) and len(c["edges"]["b"]) == len(c["edges"]["s"])
        # a kind's own fields, on its links only
        await FS.add_def(store, "link", "Role", "text", subtype="works in")
        await FS.put(store, f"r{rid}", {"Role": "contractor"})
        assert (await FS.get(store, f"r{rid}"))["fields"][0]["value"] == "contractor"
        await G.delete_relation(store, rid)
        assert not await store._one("SELECT 1 FROM field_data WHERE target = ?", (f"r{rid}",))
    asyncio.run(with_store(go))


def test_fields_and_link_kinds_api(demo):
    async def go(c, H):
        r = await c.post("/api/fields", headers=H, json={"scope": "person", "label": "Relation", "type": "choice",
                                                          "options": {"choices": ["aunt", "uncle"]}})
        assert r.status == 200
        fid = (await r.json())["id"]
        lst = await (await c.get("/api/fields?scope=person", headers=H)).json()
        assert [f["name"] for f in lst["fields"]] == ["relation"] and any(t["type"] == "ref" for t in lst["types"])
        v = await (await c.get("/api/voices", headers=H)).json()
        vid = (await (await c.get("/api/refs?q=&kinds=person", headers=H)).json())["refs"][0]["ref"]
        assert v
        r = await c.put("/api/field-values", headers=H, json={"target": vid, "changes": {"Relation": "aunt"}})
        assert r.status == 200
        got = await (await c.get(f"/api/field-values?target={vid}", headers=H)).json()
        assert got["fields"][0]["value"] == "aunt"
        r = await c.put("/api/field-values", headers=H, json={"target": vid, "changes": {"Relation": "cousin"}})
        assert r.status == 400
        assert (await c.patch(f"/api/field-defs/{fid}", headers=H, json={"label": "Client role"})).status == 200
        assert (await (await c.delete(f"/api/field-defs/{fid}", headers=H)).json())["removed_values"] == 1
        r = await c.post("/api/fields", headers=H, json={"label": "Mood", "type": "multichoice",
                                                          "options": {"choices": ["calm", "tense"]}})
        assert r.status == 200
        r = await c.put("/api/field-values", headers=H, json={"target": "m1", "changes": {"Mood": ["calm"]}})
        assert r.status == 200
        assert (await (await c.get("/api/refs?ids=m1,m999", headers=H)).json())["refs"][0]["kind"] == "recording"
        r = await c.post("/api/graph/build", headers=H, json={"all": True})
        assert r.status == 200
        await asyncio.sleep(1.0)
        r = await c.put("/api/graph/link-types", headers=H, json={"type": "works with", "two_way": True})
        assert r.status == 200 and (await r.json())["two_way"]
        kinds = await (await c.get("/api/graph/link-types", headers=H)).json()
        assert any(k["type"] == "works with" and k["two_way"] for k in kinds["kinds"])
        assert any(k["type"] == "mentioned with" for k in kinds["kinds"])
        assert (await c.put("/api/graph/link-types", headers=H, json={"type": "mentioned with", "two_way": False})).status == 400
        assert (await c.delete("/api/graph/link-types?type=works%20with", headers=H)).status == 200
    run_web(settings(graph_dbpedia="off"), go)


def test_pages_and_attachments(demo):
    """A page of notes on anything: kept as the browser sends it, found by its words (a recording's in search too),
    what it links to shown on the other side; attachments by key; links have no pages; sizes are capped."""
    import base64

    async def go(c, H):
        r = await (await c.get("/api/pages/m1", headers=H)).json()
        assert r["state"] is None and r["doc_id"] and r["linked_from"] == []
        state = base64.b64encode(b"\x01\x02yjs").decode()
        r = await c.put("/api/pages/m1", headers=H, json={"state": state, "text": "the zebra budget plan", "title": "Plans",
                                                          "mode": "edgeless", "links": ["c1", "v1", "m1", "bogus"]})
        assert r.status == 200
        again = await (await c.get("/api/pages/m1", headers=H)).json()
        assert again["state"] == state and again["mode"] == "edgeless" and again["title"] == "Plans"
        back = await (await c.get("/api/pages/v1", headers=H)).json()
        assert [x["ref"] for x in back["linked_from"]] == ["m1"]                      # linked from the recording's page
        found = await (await c.get("/api/find?q=zebra", headers=H)).json()
        assert found["pages"] and found["pages"][0]["target"] == "m1"
        await asyncio.sleep(0.2)
        s = await (await c.get("/api/search?q=zebra", headers=H)).json()
        assert s["total"] >= 1                                                          # in the recording's words
        assert (await c.put("/api/pages/r1", headers=H, json={"text": "x"})).status == 400
        assert (await c.put("/api/pages/m1", headers=H, json={"mode": "canvas"})).status == 400
        # attachments: raw bytes by key
        r = await c.put("/api/page-blobs/abc_123=", headers={**H, "Content-Type": "image/png"}, data=b"\x89PNG....")
        assert r.status == 200
        b = await c.get("/api/page-blobs/abc_123=", headers=H)
        assert b.status == 200 and b.headers["Content-Type"] == "image/png" and await b.read() == b"\x89PNG...."
        assert "abc_123=" in (await (await c.get("/api/page-blobs", headers=H)).json())["keys"]
        assert (await c.put("/api/page-blobs/bad%20key", headers=H, data=b"x")).status == 400
        assert (await c.delete("/api/page-blobs/abc_123=", headers=H)).status == 200
        assert (await c.get("/api/page-blobs/abc_123=", headers=H)).status == 404
    run_web(settings(), go)


def test_catalogue_check_and_what_the_graph_is_reading(demo):
    """System › Catalogue: the check (file, indexes, side databases) and the rebuild; the graph's reading panel."""
    async def go(c, H):
        h = await (await c.get("/api/catalogue/check", headers=H)).json()
        assert h["ok"] and h["file"] == "ok" and set(h["indexes"]) >= {"segments_fts"} and "side" in h
        r = await c.post("/api/catalogue/repair", headers=H)
        assert r.status == 200 and (await r.json())["job"]
        rd = await (await c.get("/api/graph/reading", headers=H)).json()
        assert {"running", "waiting", "failed", "done", "waiting_n", "failed_n"} <= set(rd)
        assert isinstance(rd["waiting"], list) and isinstance(rd["waiting_n"], int)
    run_web(settings(), go)
