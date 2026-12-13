"""Your metadata, fields and notes; searching all of it (and earlier versions, AI notes, translations); IIIF
manifests; what lines carry (sentiment, mentions with emoji)."""

import asyncio
import json

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings, with_store  # noqa: F401  (fixtures)


def test_fields_notes_and_search_everything(demo):
    from pytts import catalog as C, metadata as MD, versions as V

    async def go(store):
        # built-in metadata on one recording, fields on two at once (made on the fly, types guessed or given)
        await MD.edit_media(store, [1], {"title": "Planning before the launch", "description": "Hina plans the trip",
                                         "notes": "ask Sara about the zebra card", "date": "2024-03-01"})
        res = await MD.set_values(store, [1, 3], {"Venue": "Lahore Gymkhana", "Guests": 120,
                                                  "Tags": ["launch", "clients"], "Confirmed": True},
                                  types={"Confirmed": "boolean"})
        assert res["recordings"] == 2
        fields = {f["name"]: f for f in await MD.fields(store)}
        assert fields["guests"]["type"] == "number" and fields["tags"]["type"] == "tags"
        assert fields["confirmed"]["type"] == "boolean" and fields["venue"]["used"] == 2
        with pytest.raises(ValueError):
            await MD.set_values(store, [1], {"Guests": "lots"})
        nid = await MD.add_note(store, 1, "the client arrives on the 15th", idx=4)
        notes = await MD.notes(store, 1)
        assert notes[0]["t"] is not None and notes[0]["line"].startswith("party agle")
        # an earlier wording stays findable after an edit
        await C.edit_segment(store, 1, 0, "Tariq sahab aaj raat ko khana jaldi khayenge")
        await V.snapshot(store, 1, "after the edit", "hand")

        async def hits(q):
            r = await C.search(store, C.Query(q))
            return {x["id"]: x for x in r["results"]}
        assert 1 in await hits("zebra")                      # your notes
        assert set(await hits("gymkhana")) == {1, 3}         # a field
        assert 1 in await hits("client arrives")             # a note on a line
        old = await hits("shaam")                            # the wording before the edit
        assert 1 in old and any(e["kind"] == "version" for e in old[1]["elsewhere"])
        assert (await hits("launch"))[1]["elsewhere"]       # title and tags
        assert 1 in await hits("planning before")
        # rules see them too
        from pytts import collect as K
        p = await K.preview(store, None, "field.venue contains gymkhana and field.guests > 100", 10)
        assert p["count"] == 2, p
        p = await K.preview(store, None, "notes contains zebra", 10)
        assert p["count"] == 1
        # the date you set wins over the file's and survives a re-run's upsert
        m = await store._one("SELECT dated, date_set FROM media WHERE id = 1")
        assert m["date_set"] and m["dated"] == m["date_set"]
        await MD.edit_note(store, nid, "the client arrives on the 16th")
        await MD.delete_note(store, nid)
        assert await MD.notes(store, 1) == []
        assert await MD.delete_field(store, fields["venue"]["id"]) == 2
        assert 3 not in await hits("gymkhana")
    asyncio.run(with_store(go))


def test_iiif_manifest_and_collection(demo):
    from pytts import iiif as I, metadata as MD, collect as K

    async def go(store):
        await MD.edit_media(store, [1], {"title": "Launch planning", "description": "Planning the trip"})
        await MD.set_values(store, [1], {"Venue": "Home"})
        await MD.add_note(store, 1, "listen from here", t=12.0)
        m = await I.manifest(store, 1, "https://archive.example")
        assert I.validate(m) == [], I.validate(m)
        assert m["type"] == "Manifest" and m["label"] == {"none": ["Launch planning"]}
        canvas = m["items"][0]
        assert canvas["duration"] > 100 and canvas["items"][0]["items"][0]["body"]["type"] == "Sound"
        pages = {p["label"]["en"][0]: p for p in canvas["annotations"]}
        line = pages["Transcript"]["items"][0]
        assert line["motivation"] == "supplementing" and "#t=" in line["target"]
        assert line["body"]["language"] == "ur-Latn" and line["label"] == {"none": ["Hina"]}
        assert pages["Notes"]["items"][0]["motivation"] == "commenting"
        assert pages["Captions"]["items"][0]["body"]["format"] == "text/vtt"
        labels = {p["label"]["en"][0] for p in m["metadata"]}
        assert {"Recorded", "Length", "Speakers", "Venue", "Description"} <= labels
        assert m["structures"][0]["items"] and m["navDate"].endswith("Z")
        cid = await K.create(store, "Launches", "", None, "transcript has party", [])
        c = await I.collection(store, cid, "https://archive.example")
        assert I.validate(c) == [] and c["type"] == "Collection" and len(c["items"]) == 3
        assert c["items"][0]["id"].endswith("/iiif")
    asyncio.run(with_store(go))


def test_lines_sentiment_and_mentions(demo):
    from pytts import lines as L

    found = L.mentions("Khan sahab ne kaha twelve lakh, Lahore mein pandrah tareekh ko shaadi hai, call 0300 1234567")
    kinds = {m["kind"]: m["text"] for m in found}
    assert kinds["money"].lower() == "twelve lakh" and kinds["place"] == "Lahore" and kinds["person"] == "Khan"
    assert kinds["date"] == "pandrah tareekh" and kinds["event"] == "shaadi" and kinds["phone"].startswith("0300")
    assert all(m["emoji"] for m in found)
    assert L.sentiment_emoji(0.7) == "😀" and L.sentiment_emoji(-0.7) == "😞" and L.sentiment_emoji(0) == "😐"

    async def go(store):
        a = await L.analyse(store, 2)
        assert len(a["lines"]) > 10 and all("sentiment_emoji" in l for l in a["lines"])
        kinds = {g["kind"] for g in a["mentioned"]}
        assert "money" in kinds and "person" in kinds     # "twelve lakh", "Khan sahab"
        assert a["listened"] is False
    asyncio.run(with_store(go))


def test_web_meta_api(demo):
    async def go(c, H):
        r = await c.patch("/api/files/2/meta", headers=H, json={"title": "Budget", "fields": {"Contractor": "Khan"}})
        assert r.status == 200, await r.text()
        r = await c.post("/api/meta", headers=H, json={"ids": [2, 5], "fields": {"Project": "House"}})
        assert (await r.json())["count"] == 2
        meta = await (await c.get("/api/files/2/meta", headers=H)).json()
        assert meta["title"] == "Budget" and {f["name"]: f["value"] for f in meta["fields"]}["contractor"] == "Khan"
        r = await c.post("/api/files/2/notes", headers=H, json={"text": "call the contractor", "idx": 3})
        assert (await r.json())["notes"][0]["text"] == "call the contractor"
        d = await (await c.get("/api/search?q=call+the+contractor", headers=H)).json()
        hit = {x["id"]: x for x in d["results"]}[2]
        assert any(e["kind"] == "note" for e in hit["elsewhere"])
        doc = await (await c.get("/api/files/2", headers=H)).json()
        assert doc["notes"] and any(f["name"] == "project" for f in doc["fields"])
        r = await c.get("/api/files/2/iiif", headers=H)
        assert r.status == 200 and r.headers["Content-Type"].startswith("application/ld+json")
        man = json.loads(await r.text())
        assert man["id"].startswith("http://127.0.0.1") and man["type"] == "Manifest"
        f = await (await c.get("/api/rules/fields", headers=H)).json()
        assert any(x["name"] == "field.project" for x in f["fields"])
        lines = await (await c.get("/api/files/2/lines", headers=H)).json()
        assert lines["lines"] and "mentioned" in lines
        r = await c.post("/api/fields", headers=H, json={"label": "Rating", "type": "choice",
                                                         "options": {"choices": ["good", "bad"]}})
        assert (await r.json())["name"] == "rating"
        r = await c.patch("/api/files/2/meta", headers=H, json={"fields": {"rating": "meh"}})
        assert r.status == 400
    run_web(settings(), go)


def test_highlights_comments_iiif_and_sync(demo, tmp_path):
    """Highlights: any words (across lines too), with comments; they stay on their words through an edit; they go
    out in the IIIF manifest (highlighting + commenting, a time fragment and the exact text) and with the
    recording's document to other nodes."""
    from pytts import catalog as C, iiif as I, metadata as MD, replicate as R
    from pytts.store import Store

    async def go(store):
        segs = await store._all("SELECT idx, text FROM segments WHERE media_id = 1 ORDER BY idx")
        t1 = segs[1]["text"]
        word = t1.split()[1]
        a = t1.index(word)
        hid = await MD.add_highlight(store, 1, 1, a, 1, a + len(word), "green", note="who said this?")
        h2 = await MD.add_highlight(store, 1, 2, 3, 4, 5)
        with pytest.raises(ValueError):
            await MD.add_highlight(store, 1, 2, 5, 2, 5)
        with pytest.raises(ValueError):
            await MD.add_highlight(store, 1, 0, 0, 0, 3, "teal")
        hs = {h["id"]: h for h in await MD.highlights(store, 1)}
        assert hs[hid]["quote"] == word and [n["text"] for n in hs[hid]["notes"]] == ["who said this?"]
        assert hs[h2]["quote"].count("\n") == 2 and hs[h2]["color"] == "yellow" and not hs[h2]["stale"]
        assert hs[hid]["t0"] is not None and hs[hid]["t0"] <= hs[hid]["t1"]
        # an edit before it moves it along, it isn't lost; one that removes its words leaves it stale
        await C.edit_segment(store, 1, 1, "so " + t1)
        h = {h["id"]: h for h in await MD.highlights(store, 1)}[hid]
        assert not h["stale"] and h["off0"] == a + 3 and h["quote"] == word
        doc = await C.file_doc(store, 1)
        assert {x["id"] for x in doc["highlights"]} == {hid, h2}
        assert any(n.get("highlight_id") == hid and n["quote"] == word for n in doc["notes"])
        # IIIF: a Highlights page; the comment is its body, not a note of its own
        m = await I.manifest(store, 1, "https://archive.example")
        assert I.validate(m) == [], I.validate(m)
        pages = {p["label"]["en"][0]: p for p in m["items"][0]["annotations"]}
        ann = {x["id"].rsplit("/", 1)[1]: x for x in pages["Highlights"]["items"]}
        x = ann[str(hid)]
        assert x["motivation"] == ["highlighting", "commenting"] and x["body"][0]["purpose"] == "commenting"
        assert x["body"][0]["value"] == "who said this?" and "pytts-green" in x["stylesheet"]["value"]
        assert x["target"][0]["source"]["type"] == "Canvas" and x["target"][0]["selector"]["value"].startswith("t=")
        quote = x["target"][1]
        assert quote["source"].endswith("/annotation/line/1/text") and quote["selector"][0]["exact"] == word
        assert quote["selector"][1] == {"type": "TextPositionSelector", "start": a + 3, "end": a + 3 + len(word)}
        assert ann[str(h2)]["motivation"] == "highlighting" and len(ann[str(h2)]["target"]) == 4  # canvas + 3 lines
        texts = {b["body"]["id"] for b in pages["Transcript"]["items"]}
        assert quote["source"] in texts
        assert not any(n["body"]["value"] == "who said this?" for n in (pages.get("Notes") or {}).get("items", []))
        # to another node with the recording's document, and back the same
        await R.ensure(store)
        _, body = await R._build_rec(store, "self", 1)
        assert len(body["highlights"]) == 2 and not any(n[2] == "who said this?" for n in body["line_notes"])
        B = await Store(str(tmp_path / "b.db")).open()
        try:
            await R.ensure(B)
            await R._apply_rec(B, body["fp"], body, R.PathMap(), "peer")
            await B.db.commit()
            mb = (await B._one("SELECT id FROM media WHERE content_key = ?", (body["fp"],)))["id"]
            got = {h["quote"]: h for h in await MD.highlights(B, mb)}
            assert set(got) == {word, hs[h2]["quote"]} and got[word]["color"] == "green"
            assert [n["text"] for n in got[word]["notes"]] == ["who said this?"] and not got[word]["stale"]
            assert (await B._one("SELECT COUNT(*) AS n FROM notes WHERE highlight_id IS NULL"))["n"] == 0
            assert (await R._build_rec(B, "b", mb))[1]["highlights"] == body["highlights"]
        finally:
            await B.close()
        # its words gone: stale, kept with the text it had
        await C.edit_segment(store, 1, 1, "something else entirely")
        h = {h["id"]: h for h in await MD.highlights(store, 1)}[hid]
        assert h["stale"] and h["quote"] == word
        # taking it away takes its comments
        assert await MD.delete_highlight(store, hid) == 1
        assert not await store._one("SELECT 1 FROM notes WHERE highlight_id = ?", (hid,))
    asyncio.run(with_store(go))


def test_web_highlights_api(demo):
    async def go(c, H):
        r = await c.post("/api/files/2/highlights", headers=H,
                         json={"idx0": 0, "off0": 0, "idx1": 0, "off1": 5, "color": "blue", "note": "first"})
        assert r.status == 200, await r.text()
        d = await r.json()
        hid = d["id"]
        assert d["highlights"][0]["color"] == "blue" and d["highlights"][0]["notes"][0]["text"] == "first"
        r = await c.post("/api/files/2/notes", headers=H, json={"text": "second", "highlight_id": hid})
        assert r.status == 200
        assert (await c.patch(f"/api/highlights/{hid}", headers=H, json={"color": "pink"})).status == 200
        assert (await c.patch(f"/api/highlights/{hid}", headers=H, json={"color": "teal"})).status == 400
        assert (await c.post("/api/files/2/highlights", headers=H,
                             json={"idx0": 0, "off0": 5, "idx1": 0, "off1": 5})).status == 400
        hs = await (await c.get("/api/files/2/highlights", headers=H)).json()
        assert hs[0]["color"] == "pink" and [n["text"] for n in hs[0]["notes"]] == ["first", "second"]
        r = await c.get("/api/files/2/iiif", headers=H)
        man = json.loads(await r.text())
        assert any(p["label"]["en"][0] == "Highlights" for p in man["items"][0]["annotations"])
        assert (await c.delete(f"/api/highlights/{hid}", headers=H)).status == 200
        doc = await (await c.get("/api/files/2", headers=H)).json()
        assert doc["highlights"] == [] and not [n for n in doc["notes"] if n.get("highlight_id")]
    run_web(settings(), go)
