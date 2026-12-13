"""The knowledge graph: people (named and unknown voices) and what they mention, from words, rules and metadata;
DBpedia (a stand-in server) with its cache; refining with AI (the stand-in model); views at every scope; edits,
merges and undo; duplicates; groups; asking; stop words."""

import asyncio
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings, with_store  # noqa: F401  (fixtures)


def _ids(g):
    return {n["name"]: n["id"] for n in g["nodes"]}


def test_graph_of_people_and_what_they_mention(demo):
    from pytts import catalog as C, collect as K, graph as G, metadata as MD, stopwords as SW

    async def go(store):
        cfg = settings(graph_dbpedia="off")
        SW.configure(cfg)
        await MD.set_values(store, [3], {"Venue": "Lahore Gymkhana"})
        r = await G.catch_up(store, cfg, None, limit=50)
        assert r["built"] == 5 and r["failed"] == 0, r
        g = await G.view(store, "all", min_links=1)
        ids = _ids(g)
        assert {"Hina", "Ali", "Sara", "Unknown 1", "Lahore", "Khan", "Party", "Rashid"} <= set(ids), sorted(ids)
        kinds = {n["name"]: n for n in g["nodes"]}
        assert kinds["Unknown 1"]["kind"] == "voice" and not kinds["Unknown 1"]["named"]   # Bilal: not named yet
        assert kinds["Ali"]["named"] and kinds["Lahore"]["type"] == "Location" and kinds["Khan"]["type"] == "Person"
        edges = {(e["source"], e["target"], e["kind"]) for e in g["edges"]}
        a, b = sorted([ids["Ali"], ids["Hina"]])
        assert (a, b, "talk") in edges                                   # they talk
        assert (ids["Hina"], ids["Sara"], "mention") in edges            # a person mentions a person (a voice)
        assert (ids["Ali"], ids["Hina"], "mention") in edges             # "theek hai hina"
        assert (ids["Unknown 1"], ids["Khan"], "mention") in edges       # the unknown voice mentions Khan sahab
        assert (ids["Sara"], ids["Lahore"], "mention") in edges
        # dates: each recording's own, and what's said against it ("pandrah tareekh", "Friday")
        import datetime as dt
        values = {n.get("value") for n in g["nodes"] if n["type"] == "Date"}
        day1 = dt.datetime.fromtimestamp((await store._one("SELECT dated FROM media WHERE id = 1"))["dated"]).date().isoformat()
        assert {day1, "2024-03-15", "2024-04-19", "2024-04-16"} <= values, values
        # the place field is where the recording was: its speakers were there
        venue = ids["Lahore Gymkhana"]
        assert (ids["Sara"], venue, "meta") in edges
        # one recording: its people, the recording itself, what it's about
        f = await G.view(store, "file", 1)
        fn = {n["name"]: n for n in f["nodes"]}
        assert any(n["kind"] == "recording" for n in f["nodes"]) and "Khan" not in fn and "Lahore" in fn
        assert any(e["kind"] == "meta" and e["label"] == "recorded on" for e in f["edges"])
        # a person: who they talk with and what they (and others about them) say
        p = await G.view(store, "voice", "Sara")
        pn = _ids(p)
        assert p["focus"] == ids["Sara"] and {"Ali", "Hina", "Lahore", "Khan"} <= set(pn)
        assert "Unknown 1" not in pn                                      # Bilal never talks with Sara
        # a collection
        cid = await K.create(store, "Work", "", None, "transcript has budget", [])
        c = await G.view(store, "collection", cid)
        assert "Unknown 1" in _ids(c) and "Sara" in _ids(c)
        # by default the whole graph shows what has two connections or more (named people always)
        g2 = await G.view(store, "all")
        assert "Ali" in _ids(g2) and all(n["links"] >= 2 or n["kind"] == "voice" for n in g2["nodes"])
        # built: nothing to do until something changes
        assert await G.stale(store) == []
        assert (await G.catch_up(store, cfg, None))["built"] == 0
        await C.edit_segment(store, 2, 0, "let's go through the budget for the house in Karachi before Friday")
        assert await G.stale(store) == [2]
        await G.catch_up(store, cfg, None)
        assert "Karachi" in _ids(await G.view(store, "file", 2))
        # an entity in full: where it's said, by whom
        e = await G.entity(store, int(ids["Lahore"][1:]))
        assert e["recordings"] >= 3 and {x["name"] for x in e["said_by"]} >= {"Sara", "Hina"}
        assert any(i["line"] and "Lahore" in i["line"] for f_ in e["files"] for i in f_["items"])
        v = await G.node(store, ids["Sara"])
        assert v["kind"] == "voice" and any(t["name"] == "Ali" for t in v["talks_with"])
        # export
        assert "<graphml" in G.graphml(g)
    asyncio.run(with_store(go))


def test_graph_edits_merges_undo_and_duplicates(demo):
    from pytts import graph as G, stopwords as SW

    async def go(store):
        cfg = settings(graph_dbpedia="off")
        SW.configure(cfg)
        await G.catch_up(store, cfg, None, limit=50)
        ids = _ids(await G.view(store, "all", min_links=1))
        khan, lahore = int(ids["Khan"][1:]), int(ids["Lahore"][1:])
        # a spelling variant to find
        t = 1.0
        cur = await store.db.execute("INSERT INTO kg_entities(name, type, key, origin, created, updated) VALUES "
                                     "('Lahor', 'Location', 'lahor', 'yours', ?, ?)", (t, t))
        lahor = cur.lastrowid
        await store.db.execute("INSERT INTO kg_evidence(media_id, entity_id, idx, a, b, quote, speaker, origin, how, created) "
                               "VALUES (3, ?, 0, 0, 5, 'Lahor', 'S1', 'rules', 'mention', 1)", (lahor,))
        await store.db.commit()
        assert await G.find_pairs(store) >= 1
        pr = await G.pairs(store)
        pair = next(p for p in pr if {p["a"], p["b"]} == {lahore, lahor})
        assert pair["label"] in ("Strong match", "Possible match") and "Both in" in pair["why"]
        # merge, then undo: back as it was
        before = await G.entity(store, lahore)
        await G.settle_pair(store, lahore, lahor, "merge", keep=lahore)
        merged = await G.entity(store, lahore)
        assert merged["mentions"] == before["mentions"] + 1 and any(a["alias"] == "Lahor" for a in merged["aliases"])
        assert not await store._one("SELECT 1 FROM kg_entities WHERE id = ?", (lahor,))
        last = (await G.merges(store))[0]
        back = await G.undo_merge(store, last["id"])
        assert (await G.entity(store, back))["mentions"] == 1 and (await G.entity(store, lahore))["mentions"] == before["mentions"]
        assert not any(a["alias"] == "Lahor" for a in (await G.entity(store, lahore))["aliases"])
        # rename keeps the old name; a type; notes keep it
        await G.edit(store, khan, {"name": "Khan Sahab", "type": "Person", "notes": "the contractor"})
        e = await G.entity(store, khan)
        assert e["entity"]["name"] == "Khan Sahab" and any(a["alias"] == "Khan" for a in e["aliases"])
        with pytest.raises(ValueError):
            await G.edit(store, khan, {"type": "Spaceship"})
        # a relation of yours; one found by rules is hidden, not deleted (it would come back)
        rid = await G.add_relation(store, khan, lahore, "works in")
        g = await G.view(store, "all", min_links=1)
        assert any(x["kind"] == "relation" and x["label"] == "works in" for x in g["edges"])
        auto = (await store._one("SELECT id FROM kg_relations WHERE origin = 'rules' LIMIT 1"))["id"]
        await G.delete_relation(store, auto)
        assert (await store._one("SELECT hidden FROM kg_relations WHERE id = ?", (auto,)))["hidden"] == 1
        await G.delete_relation(store, rid)
        assert not await store._one("SELECT 1 FROM kg_relations WHERE id = ?", (rid,))
        # removing a name bans it: a rebuild doesn't bring it back; unbanned, it does
        rashid = int(ids["Rashid"][1:])
        await G.forget(store, rashid)
        await store.db.execute("UPDATE kg_files SET dirty = 1")
        await G.catch_up(store, cfg, None, limit=50)
        assert "Rashid" not in _ids(await G.view(store, "all", min_links=1))
        await G.unban(store, "rashid")
        await G.catch_up(store, cfg, None, limit=50)
        assert "Rashid" in _ids(await G.view(store, "all", min_links=1))
        # a person entity said to be a voice becomes that voice's node
        await G.edit(store, khan, {"voice": "Unknown 1"})
        g = await G.view(store, "all", min_links=1)
        node = next(n for n in g["nodes"] if n["name"] == "Unknown 1")
        assert node.get("entity_id") == khan and "Khan Sahab" not in _ids(g)
    asyncio.run(with_store(go))


class FakeDBpedia:
    """Lookup, Spotlight and SPARQL, as DBpedia answers them, for a few names."""

    def __init__(self):
        self.calls = []
        outer = self

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def _send(self, body, status=200):
                data = json.dumps(body).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                u = urlsplit(self.path)
                q = parse_qs(u.query)
                outer.calls.append((u.path, q))
                if u.path == "/lookup":
                    name = q["query"][0].lower()
                    docs = []
                    if name == "lahore":
                        docs = [{"resource": ["http://dbpedia.org/resource/Lahore"], "label": ["<B>Lahore</B>"],
                                 "type": ["http://dbpedia.org/ontology/City", "http://dbpedia.org/ontology/Place"],
                                 "comment": ["Lahore is the capital of Punjab."], "refCount": ["2000"]}]
                    if name == "lahore gymkhana":
                        docs = [{"resource": ["http://dbpedia.org/resource/Lahore_Gymkhana"], "label": ["Lahore Gymkhana"],
                                 "typeName": ["Sports Team"], "refCount": ["40"]}]
                    return self._send({"docs": docs})
                if u.path == "/sparql":
                    return self._send({"results": {"bindings": [
                        {"s": {"value": "http://dbpedia.org/resource/Lahore"}, "label": {"value": "لاہور"}},
                        {"s": {"value": "http://dbpedia.org/resource/Lahore"},
                         "same": {"value": "http://www.wikidata.org/entity/Q11739"}},
                        {"abstract": {"value": "Lahore is a city."}}]}})
                self._send({}, 404)

            def do_POST(self):
                n = int(self.headers.get("Content-Length") or 0)
                q = parse_qs(self.rfile.read(n).decode())
                outer.calls.append((self.path, q))
                text = q.get("text", [""])[0]
                res = []
                at = text.find("Karachi")
                if at >= 0:
                    res.append({"@URI": "http://dbpedia.org/resource/Karachi", "@support": "900",
                                "@types": "DBpedia:City,DBpedia:Place", "@surfaceForm": "Karachi", "@offset": str(at),
                                "@similarityScore": "0.99"})
                at = text.find("budget")
                if at >= 0:  # a common word, untyped: not a name
                    res.append({"@URI": "http://dbpedia.org/resource/Budget", "@support": "50", "@types": "",
                                "@surfaceForm": "budget", "@offset": str(at), "@similarityScore": "0.9"})
                self._send({"Resources": res} if res else {})

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()


def test_graph_dbpedia_names_text_and_cache(demo, tmp_path):
    from pytts import catalog as C, graph as G, metadata as MD, stopwords as SW
    from pytts.dbpedia import DBpedia
    fake = FakeDBpedia()

    async def go(store):
        cfg = settings(graph_dbpedia="names", dbpedia_lookup_url=fake.url + "/lookup",
                       dbpedia_spotlight_url=fake.url + "/annotate", dbpedia_sparql_url=fake.url + "/sparql")
        SW.configure(cfg)
        dbp = DBpedia(cfg, str(tmp_path / "dbpedia.db"), gap=0)
        try:
            await MD.set_values(store, [3], {"Venue": "Lahore Gymkhana"})
            await G.catch_up(store, cfg, dbp, limit=50)
            ids = _ids(await G.view(store, "all", min_links=1))
            lahore = (await G.entity(store, int(ids["Lahore"][1:])))["entity"]
            assert lahore["uri"] == "http://dbpedia.org/resource/Lahore" and lahore["link_state"] == "linked"
            assert "capital" in (lahore["description"] or "")
            gym = (await G.entity(store, int(ids["Lahore Gymkhana"][1:])))["entity"]
            assert gym["type"] == "Location"   # a place field: the hint keeps a sports team out
            khan = (await G.entity(store, int(ids["Khan"][1:])))["entity"]
            assert khan["uri"] is None and khan["link_state"] == "personal"   # one name of someone you know
            # every answer is kept: asking again sends nothing
            n = len(fake.calls)
            assert dbp.best("Lahore")["uri"].endswith("/Lahore") and len(fake.calls) == n
            assert dbp.details(["http://dbpedia.org/resource/Lahore"])["http://dbpedia.org/resource/Lahore"] == \
                {"wikidata": "Q11739", "labels": ["لاہور"]}
            # text: Spotlight finds names the rules don't; an untyped common word isn't one
            cfg2 = settings(graph_dbpedia="text", dbpedia_lookup_url=fake.url + "/lookup",
                            dbpedia_spotlight_url=fake.url + "/annotate", dbpedia_sparql_url=fake.url + "/sparql")
            dbp.cfg = cfg2
            await C.edit_segment(store, 2, 0, "let's go through the budget for the house in karachi before Friday")
            await store.db.execute("UPDATE segments SET text = replace(text, 'karachi', 'Karachi') WHERE media_id = 2")
            await store.db.commit()
            await G.catch_up(store, cfg2, dbp, ids=[2], force=True)
            f = await G.view(store, "file", 2)
            names = {n["name"]: n for n in f["nodes"]}
            assert names["Karachi"].get("uri") == "http://dbpedia.org/resource/Karachi"
            assert "budget" not in {k.lower() for k in names}
            # a local copy of DBpedia's labels answers with nothing sent
            ttl = tmp_path / "labels.ttl"
            ttl.write_text('<http://dbpedia.org/resource/Multan> <http://www.w3.org/2000/01/rdf-schema#label> "Multan"@en .\n')
            types = tmp_path / "types.ttl"
            types.write_text('<http://dbpedia.org/resource/Multan> <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> '
                             '<http://dbpedia.org/ontology/City> .\n')
            assert dbp.import_labels(str(ttl), str(types)) == 1
            n = len(fake.calls)
            hit = dbp.best("multan", "Location")
            assert hit["uri"].endswith("/Multan") and hit["type"] == "Location" and len(fake.calls) == n
        finally:
            dbp.close()
    try:
        asyncio.run(with_store(go))
    finally:
        fake.close()


def test_graph_refined_with_ai_groups_and_ask(demo):
    from fake_llm import FakeLLM
    from pytts import graph as G, graph_ask as GA, graph_groups as GG, graph_llm as GL, stopwords as SW
    from pytts.llm import Client
    llm = FakeLLM()

    async def go(store):
        cfg = settings(graph_dbpedia="off", ai_provider="openai", ai_base_url=llm.url, ai_model="fake", ai_api_key="k")
        SW.configure(cfg)
        client = Client.from_settings(cfg)
        r = await GL.refine(store, cfg, client, [3], dbp=None)
        assert r["recordings"] == 1 and r["dropped"] >= 2 and not r["failed"], r   # Atlantis, its relation: not in the lines
        rels = await store._all("SELECT r.type, a.name AS a, b.name AS b, r.origin FROM kg_relations r JOIN kg_entities a "
                                "ON a.id = r.src JOIN kg_entities b ON b.id = r.dst WHERE r.origin = 'llm'")
        assert any(x["type"] == "talks about" and x["a"] == "Sara" and x["b"] == "Lahore" for x in rels), rels
        assert not await store._one("SELECT 1 FROM kg_entities WHERE name = 'Atlantis'")
        ev = await store._all("SELECT quote, a, b, idx FROM kg_evidence WHERE origin = 'llm' AND relation_id IS NOT NULL")
        lines = {r["idx"]: r["text"] for r in await store._all("SELECT idx, text FROM segments WHERE media_id = 3")}
        assert ev and all(lines[e["idx"]][e["a"]:e["b"]] == e["quote"] for e in ev)   # every quote is really there
        assert (await store._one("SELECT refined FROM kg_files WHERE media_id = 3"))["refined"]
        # again: what AI found before in that recording is replaced, not doubled
        n = (await store._one("SELECT COUNT(*) AS n FROM kg_evidence WHERE origin = 'llm'"))["n"]
        await GL.refine(store, cfg, client, [3], dbp=None)
        assert (await store._one("SELECT COUNT(*) AS n FROM kg_evidence WHERE origin = 'llm'"))["n"] == n
        # the rest built with rules; groups; a group described
        await G.catch_up(store, cfg, None, limit=50)
        made = await GG.build(store)
        assert made["groups"] >= 1
        gs = await GG.listing(store)
        assert gs and gs[0]["title"]
        assert await GG.summarize(store, cfg, client, gs[0]["id"]) == "A group about launch plans."
        g = await G.view(store, "all", min_links=1)
        assert any(n["group"] for n in g["nodes"])
        # asking: local (names Sara), passages, global; citations are real lines, made-up tags counted
        a = await GA.ask(store, cfg, client, "What did Sara say about Lahore?")
        assert a["mode"] == "local" and a["citations"] and a["unverified_citations"] == 1
        c = a["citations"][0]
        assert c["source"] == "S1" and c["quote"] in lines.values() or c["quote"]
        assert (await GA.ask(store, cfg, client, "renovation kitchen", mode="auto"))["mode"] == "passages"
        gl = await GA.ask(store, cfg, client, "What are the main themes overall?")
        assert gl["mode"] == "global" and gl["groups"]
        dr = await GA.ask(store, cfg, client, "What is planned?", mode="drift")
        assert dr["followups"] == ["Who is Khan?", "What is happening in Lahore?"]
    try:
        asyncio.run(with_store(go))
    finally:
        llm.close()


def test_stop_words_for_search_clouds_and_graph(demo, tmp_path, monkeypatch):
    from pytts import catalog as C, stopwords as SW, words as W

    async def go(store):
        cfg = settings()
        SW.configure(cfg)
        r = await C.search(store, C.Query("what about the budget"))   # stop words aren't required
        assert {x["id"] for x in r["results"]} >= {2, 5}
        q = C.Query("what about the budget")
        assert q.dropped == ["what", "about", "the"]
        assert C.Query("the").words == ["the"]                     # a stop word alone is still looked for
        # yours: "budget" left out of clouds and searches; "acha" counted after all
        vals = SW.changes(cfg, leave_out="budget", count="acha")
        assert vals["stopwords_add"] == "budget" and vals["stopwords_keep"] == "acha"
        cfg2 = settings(**vals)
        SW.configure(cfg2)
        words = {w["word"] for w in (await W.counts(store, None, stop=SW.words("clouds")))["words"]}
        assert "budget" not in words and "acha" in words
        assert SW.drop_from_query(["budget", "kitchen"]) == ["kitchen"]
        cfg3 = settings(stopwords_use="clouds")                    # only clouds: searches need every word
        SW.configure(cfg3)
        assert C.Query("what about the budget").dropped == []
        SW.configure(settings())
    asyncio.run(with_store(go))


def test_web_graph_api(demo):
    async def go(c, H):
        r = await c.post("/api/graph/build", headers=H, json={"all": True})
        assert r.status == 200, await r.text()
        job = (await r.json())["job"]
        for _ in range(200):
            j = await (await c.get(f"/api/jobs/{job}", headers=H)).json()
            if j["status"] != "running":
                break
            await asyncio.sleep(0.05)
        assert j["status"] == "done", j
        g = await (await c.get("/api/graph?scope=all&min=1", headers=H)).json()
        ids = _ids(g)
        assert "Sara" in ids and g["stats"]["built"] == 5
        assert (await c.get("/api/graph?scope=file", headers=H)).status == 400
        f = await (await c.get("/api/graph?scope=file&ref=1", headers=H)).json()
        assert any(n["kind"] == "recording" for n in f["nodes"])
        p = await (await c.get("/api/graph?scope=voice&ref=Sara", headers=H)).json()
        assert p["focus"] == ids["Sara"]
        node = await (await c.get(f"/api/graph/node/{ids['Lahore']}", headers=H)).json()
        assert node["kind"] == "entity" and node["files"]
        hits = await (await c.get("/api/graph/search?q=laho", headers=H)).json()
        assert hits[0]["name"] == "Lahore"
        eid = int(ids["Khan"][1:])
        assert (await c.patch(f"/api/graph/entities/{eid}", headers=H, json={"notes": "contractor"})).status == 200
        r = await c.post("/api/graph/relations", headers=H, json={"src": eid, "dst": int(ids["Lahore"][1:]), "type": "works in"})
        assert r.status == 200
        st = await (await c.get("/api/graph/status", headers=H)).json()
        assert st["entities"] > 5 and st["waiting"] == 0
        r = await c.get("/api/graph/export?format=graphml", headers=H)
        assert r.status == 200 and "<graphml" in await r.text()
        sw = await (await c.get("/api/stopwords", headers=H)).json()
        assert "hai" in sw["roman_urdu"] and sw["use"] == ["search", "clouds", "graph"]
        r = await c.put("/api/stopwords", headers=H, json={"leave_out": "budget"})
        assert r.status == 200 and "budget" in (await r.json())["add"]
        words = await (await c.get("/api/words", headers=H)).json()
        assert "budget" not in {w["word"] for w in words["words"]}
        r = await c.post("/api/graph/refine", headers=H, json={"ids": [1]})
        assert r.status == 400 and "AI" in (await r.json())["error"]       # no AI set up here
    run_web(settings(graph_dbpedia="off"), go)
