"""2.13: the map's view rules (recordings, your own names, ticked frequent names, type words, days and months, short
names, seen in N recordings) with their counts; the evidence behind one link (for the walk); paths, neighbourhoods
and centrality; a selection as a zip; snapshots and going back to one; possible duplicates in tiers A-C with same,
different and undo; Leiden groups in levels with their stats and membership; CSV and Mermaid exports."""

import asyncio
import io
import json
import zipfile

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings, sse, with_store  # noqa: F401  (fixtures)


def _ids(g):
    return {n["name"]: n["id"] for n in g["nodes"]}


async def _built(store):
    from pytts import graph as G, stopwords as SW
    cfg = settings(graph_dbpedia="off")
    SW.configure(cfg)
    await G.catch_up(store, cfg, None, limit=50)
    return cfg


def test_view_rules_counts_and_recordings(demo):
    from pytts import graph as G

    async def go(store):
        await _built(store)
        full = await G.view(store, "all", min_links=1)
        ids = _ids(full)
        # every node knows the recordings it's in, and their dates
        lahore = next(n for n in full["nodes"] if n["name"] == "Lahore")
        assert lahore["recs"] >= 3 and len(lahore["rec_ids"]) == lahore["recs"] and lahore["first"] <= lahore["last"]
        # rules: what's left out is counted under the first rule that catches it
        r = await G.view(store, "all", rules=True, min_recs=2, owner_names=["Sara"])
        names = set(_ids(r))
        assert "Sara" not in names and r["hidden"]["owner"] == 1              # your own name
        assert r["hidden"]["recordings"] == 5 and not any(n["kind"] == "recording" for n in r["nodes"])
        assert all(n["recs"] >= 2 or (n["kind"] == "voice" and n["named"]) for n in r["nodes"])
        assert r["hidden"]["min_recs"] >= 1 and "Ali" in names                 # named people always show
        total = len(r["nodes"]) + sum(r["hidden"].values())
        assert total == r["stats"]["nodes"]                                     # the counts add up
        # a name ticked as too frequent is left out; untick it and it's back
        freq = await G.frequent(store, share=0.25)
        assert freq["recordings"] == 5 and any(e["name"] == "Lahore" for e in freq["entities"])
        await G.set_hidden_names(store, ["Lahore"])
        r2 = await G.view(store, "all", rules=True, min_recs=1)
        assert "Lahore" not in _ids(r2) and r2["hidden"]["listed"] == 1
        assert (await G.frequent(store))["entities"][0]["hidden"] in (True, False)
        await G.set_hidden_names(store, [])
        assert "Lahore" in _ids(await G.view(store, "all", rules=True, min_recs=1))
        # the recordings the shown nodes come from, newest first, for "what this recording contributed"
        assert {x["id"] for x in r2["recordings"]} <= {1, 2, 3, 4, 5} and r2["recordings"]
        # a type word used as a name, a weekday and a two-letter name
        t = 1.0
        for name, typ in (("Person", "Person"), ("Monday", "Date"), ("Xy", "Other")):
            cur = await store.db.execute("INSERT INTO kg_entities(name, type, key, origin, created, updated) VALUES "
                                         "(?, ?, ?, 'yours', ?, ?)", (name, typ, name.lower(), t, t))
            for mid in (1, 2):
                await store.db.execute("INSERT INTO kg_evidence(media_id, entity_id, idx, quote, speaker, origin, how, "
                                       "created) VALUES (?, ?, 0, ?, 'S1', 'rules', 'mention', 1)", (mid, cur.lastrowid, name))
        await store.db.commit()
        r3 = await G.view(store, "all", rules=True, min_recs=1)
        assert {"Person", "Monday", "Xy"}.isdisjoint(_ids(r3))
        assert r3["hidden"]["type_words"] >= 1 and r3["hidden"]["calendar"] == 1 and r3["hidden"]["short"] == 1
        off = await G.view(store, "all", rules=True, min_recs=1, hide={"type_words": False, "calendar": False,
                                                                      "short": False})
        assert {"Person", "Monday", "Xy"} <= set(_ids(off))
        assert ids  # (the full view had them all)
    asyncio.run(with_store(go))


def test_link_evidence_paths_and_centrality(demo):
    from pytts import graph as G, graph_ops as GO

    async def go(store):
        await _built(store)
        g = await G.view(store, "all", min_links=1)
        ids = _ids(g)
        # a mention: the lines where that person said it
        ev = await GO.link_evidence(store, ids["Sara"], ids["Lahore"], "mention")
        assert ev["total"] >= 1 and all("Lahore" in (i["line"] or i["quote"] or "") for i in ev["items"])
        assert ev["items"][0]["said_by"] == "Sara" and ev["items"][0]["title"]
        # talked with: the recordings both were in
        tk = await GO.link_evidence(store, ids["Ali"], ids["Hina"], "talk")
        assert tk["total"] >= 1 and tk["items"][0]["media_id"]
        # a relation of yours, with the lines that say it
        a, b = int(ids["Lahore"][1:]), int(ids["Khan"][1:])
        rid = await G.add_relation(store, b, a, "lives in")
        await store.db.execute("INSERT INTO kg_evidence(media_id, relation_id, idx, quote, speaker, origin, created) "
                               "VALUES (3, ?, 0, 'Khan sahab Lahore mein', 'S1', 'yours', 1)", (rid,))
        await store.db.commit()
        rel = await GO.link_evidence(store, ids["Khan"], ids["Lahore"], "relation", "lives in", rid)
        assert rel["total"] == 1 and rel["about"]["type"] == "lives in"
        # the shortest chain between two, each hop with its evidence
        p = await GO.path_between(store, ids["Unknown 1"], ids["Sara"])
        assert p["found"] and p["nodes"][0]["id"] == ids["Unknown 1"] and p["nodes"][-1]["id"] == ids["Sara"]
        assert len(p["edges"]) == len(p["nodes"]) - 1
        hops = GO.neighbourhood(g["edges"], ids["Sara"], 1)
        assert hops[ids["Sara"]] == 0 and all(v <= 1 for v in hops.values()) and len(hops) > 2
        c = await GO.centrality(store)
        assert c["nodes"] == len(g["nodes"]) and c["components"] >= 1 and c["pagerank"][0]["score"] > 0
        assert abs(sum(GO.pagerank([n["id"] for n in g["nodes"]], g["edges"]).values()) - 1) < 1e-6
    asyncio.run(with_store(go))


def test_selection_zip_and_snapshots(demo):
    from pytts import graph as G, graph_ops as GO

    async def go(store):
        await _built(store)
        ids = _ids(await G.view(store, "all", min_links=1))
        name, data = await GO.export_selection(store, [ids["Lahore"], ids["Sara"], "m1"])
        z = zipfile.ZipFile(io.BytesIO(data))
        assert set(z.namelist()) == {"entities.json", "evidence.csv", "selection.md", "manifest.json"}
        ents = json.loads(z.read("entities.json"))
        assert {e.get("name") for e in ents} >= {"Lahore", "Sara"} and "Lahore" in z.read("evidence.csv").decode()
        assert name.endswith(".zip") and json.loads(z.read("manifest.json"))["evidence_rows"] > 0
        # a snapshot, then changes, then back
        s = await GO.snapshot(store, "before tidying")
        assert s["kg_entities"] > 0 and (await GO.snapshots(store))[0]["name"] == "before tidying"
        lahore = int(ids["Lahore"][1:])
        await G.edit(store, lahore, {"name": "Lahore City"})
        await G.forget(store, int(ids["Khan"][1:]))
        assert not await store._one("SELECT 1 FROM kg_entities WHERE name = 'Khan'")
        out = await GO.revert(store, s["id"])
        assert out["kept"] and out["restored"]["kg_entities"] == s["kg_entities"]
        assert (await store._one("SELECT name FROM kg_entities WHERE id = ?", (lahore,)))["name"] == "Lahore"
        assert await store._one("SELECT 1 FROM kg_entities WHERE name = 'Khan'")
        assert len(await GO.snapshots(store)) == 2   # the one kept before going back
        # and forward again to how it was before going back
        await GO.revert(store, out["kept"]["id"], keep_current=False)
        assert (await store._one("SELECT name FROM kg_entities WHERE id = ?", (lahore,)))["name"] == "Lahore City"
        await GO.delete_snapshot(store, s["id"])
        assert len(await GO.snapshots(store)) == 1
    asyncio.run(with_store(go))


def test_duplicates_tiers_decisions_and_undo(demo):
    from pytts import graph as G, graph_dupes as GD

    async def go(store):
        await _built(store)
        t = 1.0

        async def add(name, typ, mids):
            cur = await store.db.execute("INSERT INTO kg_entities(name, type, key, origin, created, updated) VALUES "
                                         "(?, ?, ?, 'yours', ?, ?)", (name, typ, G.key(name), t, t))
            for mid in mids:
                await store.db.execute("INSERT INTO kg_evidence(media_id, entity_id, idx, quote, speaker, origin, how, "
                                       "created) VALUES (?, ?, 0, ?, 'S1', 'rules', 'mention', 1)", (mid, cur.lastrowid, name))
            return cur.lastrowid
        lahor = await add("Lahor", "Location", [3])          # alike, and in a recording with Lahore
        lah2 = await add("LAHORE", "Location", [5])          # the same letters
        v2 = await add("Version 2", "Product", [1])
        v3 = await add("Version 3", "Product", [1])          # numbers differ: never a pair
        await store.db.commit()
        assert GD.jaro_winkler("martha", "marhta") > 0.96 and GD.jaro_winkler("abc", "xyz") == 0
        out = await GD.compute(store)
        assert out["found"] >= 2
        other = await GD.listing(store, "other")
        by = {frozenset((p["a"], p["b"])): p for p in other["pairs"]}
        lahore = (await store._one("SELECT id FROM kg_entities WHERE name = 'Lahore'"))["id"]
        assert by[frozenset((lahore, lah2))]["tier"] == "A" and "B1" in by[frozenset((lahore, lah2))]["rules"]
        assert by[frozenset((lahore, lahor))]["tier"] in ("B", "C") and by[frozenset((lahore, lahor))]["sim"] > 0.9
        assert frozenset((v2, v3)) not in by
        assert other["tiers"]["A"] >= 1 and other["pairs"][0]["tier"] == "A"   # A first
        # different: not asked again; undo: asked again
        await GD.decide(store, lahore, lahor, "different")
        assert frozenset((lahore, lahor)) not in {frozenset((p["a"], p["b"])) for p in (await GD.listing(store, "other"))["pairs"]}
        back = await GD.undo_last(store)
        assert back["was"] == "dismissed"
        # same: merged (the other name stays as another name); undo un-merges
        await GD.decide(store, lahore, lah2, "same", keep=lahore)
        assert not await store._one("SELECT 1 FROM kg_entities WHERE id = ?", (lah2,))
        undone = await GD.undo_last(store)
        assert undone["was"] == "same" and await store._one("SELECT 1 FROM kg_entities WHERE id = ?", (lah2,))
        # recomputing keeps decisions
        await GD.decide(store, lahore, lahor, "different")
        await GD.compute(store)
        assert (await store._one("SELECT state FROM kg_pairs WHERE a = ? AND b = ?",
                                 (min(lahore, lahor), max(lahore, lahor))))["state"] == "dismissed"
    asyncio.run(with_store(go))


def test_leiden_groups_levels_and_membership(demo):
    from pytts import graph as G, graph_groups as GG

    async def go(store):
        await _built(store)
        # Leiden finds planted groups and is deterministic
        w = {}
        for c in range(4):
            for i in range(6):
                for j in range(i + 1, 6):
                    w[(c * 6 + i, c * 6 + j)] = 1.0
            w[(c * 6, ((c + 1) % 4) * 6 + 1)] = 1.0
        comm = GG.leiden(24, w)
        assert len(set(comm)) == 4 and comm == GG.leiden(24, w) and all(len(set(comm[c * 6:c * 6 + 6])) == 1 for c in range(4))
        assert GG.modularity(24, w, comm) > 0.6
        out = await GG.build(store, min_size=2, max_size=4, max_levels=3)
        assert out["groups"] >= 1 and "0" in out["levels"]
        st = await GG.stats(store)
        assert st["levels"]["0"]["count"] >= 1 and st["modularity"] == out["modularity"] and st["nodes"] > 0
        top = await GG.listing(store, 0)
        g0 = top[0]
        info = await GG.members(store, g0["id"])
        assert any(m["id"].startswith("v") or m["id"].startswith("e") for m in info["members"])
        row = await store._one("SELECT recs, entities, period_from, period_to FROM kg_groups WHERE id = ?", (g0["id"],))
        assert row["entities"] >= 1 and (row["period_from"] is None or row["period_from"] <= row["period_to"])
        m0 = await GG.membership(store, 0)
        deeper = await GG.membership(store, 2)
        assert set(m0) <= set(deeper) and m0
        # one group's own map
        gv = await G.view(store, "group", g0["id"])
        mem = {r["node"] for r in await store._all("SELECT node FROM kg_group_members WHERE group_id = ?", (g0["id"],))}
        assert gv["nodes"] and {n["id"] for n in gv["nodes"]} <= mem
    asyncio.run(with_store(go))


def test_graph_ops_over_the_api(demo):
    async def go(c, H):
        from pytts import graph as G
        await c.post("/api/graph/build", headers=H, json={"all": True})
        for _ in range(100):
            st = await (await c.get("/api/graph/status", headers=H)).json()
            if st["built"] >= 5:
                break
            await asyncio.sleep(0.1)
        r = await (await c.get("/api/graph?rules=1&min_recs=1&hide_short=0", headers=H)).json()
        assert "hidden" in r and r["view"]["min_recs"] == 1 and r["nodes"]
        ids = {n["name"]: n["id"] for n in r["nodes"]}
        f = await (await c.get("/api/graph/frequent", headers=H)).json()
        assert f["recordings"] >= 5
        assert (await (await c.put("/api/graph/hidden-names", headers=H, json={"names": ["Lahore"]})).json())["hidden_names"] == ["Lahore"]
        ev = await (await c.get(f"/api/graph/link-evidence?source={ids['Sara']}&target={ids['Lahore']}&kind=mention",
                                headers=H)).json()
        assert ev["total"] >= 1
        p = await (await c.get(f"/api/graph/path?from={ids['Ali']}&to={ids['Sara']}", headers=H)).json()
        assert p["found"]
        z = await c.post("/api/graph/export-selection", headers=H, json={"nodes": [ids["Sara"]]})
        assert z.status == 200 and z.headers["Content-Type"] == "application/zip"
        for fmt, head in (("nodes.csv", "id,name,type"), ("edges.csv", "source,source_name"), ("mermaid", "graph LR")):
            t = await (await c.get(f"/api/graph/export?format={fmt}", headers=H)).text()
            assert t.startswith(head), (fmt, t[:40])
        s = await (await c.post("/api/graph/snapshots", headers=H, json={"name": "one"})).json()
        assert (await (await c.get("/api/graph/snapshots", headers=H)).json())[0]["id"] == s["id"]
        assert (await c.post(f"/api/graph/snapshots/{s['id']}/revert", headers=H, json={})).status == 200
        d = await (await c.post("/api/graph/duplicates/compute", headers=H, json={})).json()
        assert "tiers" in d
        lst = await (await c.get("/api/graph/duplicates?section=other", headers=H)).json()
        assert "pairs" in lst and "rules" in lst and lst["rules"]["B1"]
        assert (await c.post("/api/graph/duplicates/undo", headers=H, json={})).status == 404
        job = (await (await c.post("/api/graph/groups", headers=H, json={"min_size": 2})).json())["job"]
        await sse(c, H, job)
        st = await (await c.get("/api/graph/groups/stats", headers=H)).json()
        assert st["groups"] >= 1
        mem = await (await c.get("/api/graph/groups/membership?level=0", headers=H)).json()
        assert mem
        cen = await (await c.get("/api/graph/centrality", headers=H)).json()
        assert cen["most_connected"]
        assert G  # (imported for the reader)
    run_web(settings(), go)


def test_claims_grounded_matched_and_kept(demo):
    """Claims read by AI: only the ones whose words are in the lines stay, matched to the graph's names; a status you
    set is kept when the recording is read again; listed, filtered, deleted."""
    from fake_llm import FakeLLM
    from pytts import graph_claims as GC
    from pytts.llm import Client
    llm = FakeLLM()

    async def go(store):
        cfg = await _built(store)
        cfg = settings(graph_dbpedia="off", ai_provider="openai", ai_base_url=llm.url, ai_model="fake", ai_api_key="k")
        client = Client.from_settings(cfg)
        r = await GC.extract(store, cfg, client, [3])
        assert r["recordings"] == 1 and r["claims"] >= 1 and r["dropped"] >= 1 and not r["failed"], r   # Atlantis: not said
        rows = await store._all("SELECT * FROM kg_claims WHERE media_id = 3")
        lines = {x["idx"]: x["text"] for x in await store._all("SELECT idx, text FROM segments WHERE media_id = 3")}
        assert rows and all(x["quote"] in lines[x["idx"]] for x in rows)          # every quote is really in its line
        assert not any("Atlantis" in x["claim"] for x in rows)
        assert any(x["subject_id"] or x["object_id"] for x in rows)               # matched to the graph's names
        # your say is kept when it's read again; the rest is replaced, not doubled
        mine = rows[0]
        await GC.set_status(store, mine["id"], "false")
        n = len(rows)
        await GC.extract(store, cfg, client, [3])
        again = await store._all("SELECT * FROM kg_claims WHERE media_id = 3")
        assert len(again) == n
        kept = next(x for x in again if x["claim"] == mine["claim"])
        assert kept["status"] == "false" and kept["model"] == "you"
        # listing: words, recording, entity, status
        page = await GC.listing(store, media_id=3)
        assert page["total"] == n and page["recordings"] >= 1 and page["claims"][0]["title"]
        assert (await GC.listing(store, status="false"))["total"] == 1
        word = kept["quote"].split()[0]
        assert (await GC.listing(store, q=word))["total"] >= 1
        ent = next(x for x in again if x["subject_id"])
        assert (await GC.listing(store, entity=ent["subject_id"]))["total"] >= 1
        await GC.delete(store, kept["id"])
        assert (await GC.listing(store, media_id=3))["total"] == n - 1
        try:
            await GC.set_status(store, 99999, "true")
            raise AssertionError("no such claim")
        except LookupError:
            pass
    try:
        asyncio.run(with_store(go))
    finally:
        llm.close()


def test_profile_cites_only_real_lines_and_context(demo):
    """A profile by AI keeps only citations that point at a line it was given; the lines around a mention."""
    from fake_llm import FakeLLM
    from pytts import graph as G, graph_profile as GP
    from pytts.llm import Client
    llm = FakeLLM()

    async def go(store):
        await _built(store)
        cfg = settings(graph_dbpedia="off", ai_provider="openai", ai_base_url=llm.url, ai_model="fake", ai_api_key="k")
        lahore = int(_ids(await G.view(store, "all", min_links=1))["Lahore"][1:])
        out = await GP.profile(store, cfg, Client.from_settings(cfg), lahore)
        assert "[99]" not in out["text"] and "[1]" in out["text"] and out["dropped_citations"] == 1
        assert {s["n"] for s in out["sources"]} <= {1, 2} and out["sources"][0]["media_id"]
        e = (await G.entity(store, lahore))["entity"]
        assert GP.read_profile(e)["text"] == out["text"] and e["profiled"]
        ev = (await G.entity(store, lahore))["files"][0]
        ctx = await GP.context(store, ev["media_id"], ev["items"][0]["idx"], around=1)
        assert ctx["lines"] and any(x["idx"] == ev["items"][0]["idx"] for x in ctx["lines"]) and len(ctx["lines"]) <= 3
        try:
            await GP.context(store, 999999, 0)
            raise AssertionError("no such recording")
        except LookupError:
            pass
    try:
        asyncio.run(with_store(go))
    finally:
        llm.close()


def test_agent_graph_tools(demo):
    """The chat agent's graph tools: find a name, one node in full (with lines to cite), its neighbours, a path."""
    from pytts.ai import TOOLS, Agent

    async def go(store):
        cfg = await _built(store)
        names = {t["function"]["name"] for t in TOOLS}
        assert {"graph_search", "graph_node", "graph_neighbours", "graph_path"} <= names
        agent = Agent(store, None, cfg)
        found = await agent.tool("graph_search", {"name": "laho"})
        assert "Lahore" in found
        lahore = found.split()[0]
        node = await agent.tool("graph_node", {"id": lahore})
        assert "Lahore" in node and "[#" in node and agent.cited            # lines to cite, recordings noted
        near = await agent.tool("graph_neighbours", {"id": lahore, "hops": 1})
        assert near and "isn't on" not in near
        other = near.splitlines()[0].split()[0]
        path = await agent.tool("graph_path", {"from": lahore, "to": other})
        assert "-->" in path and "Lahore" in path
        assert "no node" in await agent.tool("graph_node", {"id": "e999999"})
        assert "nothing in the graph" in await agent.tool("graph_search", {"name": "zzqqxx"})
    asyncio.run(with_store(go))
