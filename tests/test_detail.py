"""The recording page's data: chapters (worked out, the AI's, yours), how sure speaker names are, recordings
like this one, the archival description and publishing it as IIIF without sign-in."""

import asyncio
import json

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import demo, run_web, settings, with_store  # noqa: F401  (fixtures)


def test_chapters_auto_ai_and_yours(demo):
    from pytts import catalog as C, detail as D

    async def go(store):
        auto = await D.chapters(store, 1)
        assert auto["source"] == "auto" and auto["items"] and auto["items"][0]["t"] == 0
        assert all(c["title"] for c in auto["items"])
        await C.save_doc(store, 1, "chapters", "Chapters", "- **[00:00:00] Launch plans** - who comes when.\n"
                         "- **[00:01:10] The party card** - Sara likes it.", "chapters", "", "test-model", {})
        ai = await D.chapters(store, 1)
        assert ai["source"] == "ai" and [c["title"] for c in ai["items"]] == ["Launch plans", "The party card"]
        assert ai["items"][1] == {"t": 70.0, "title": "The party card", "text": "Sara likes it."}
        mine = await D.save_chapters(store, 1, [{"t": 30, "title": "Tickets"}, {"t": 0, "title": "Start"}])
        assert mine["source"] == "yours" and [c["title"] for c in mine["items"]] == ["Start", "Tickets"]
        # chapter titles are searchable
        r = await C.search(store, C.Query("tickets start"))
        assert 1 in {x["id"] for x in r["results"]}
        assert (await D.save_chapters(store, 1, None))["source"] == "ai"
    asyncio.run(with_store(go))


def test_speaker_matches_and_similar(demo):
    from pytts import detail as D

    async def go(store):
        m = await D.speaker_matches(store, 1)
        assert m, "speakers with voiceprints"
        for label, v in m.items():
            assert v["score"] is None or -1.0 <= v["score"] <= 1.0
            assert all(a["name"] and -1.0 <= a["score"] <= 1.0 for a in v["alternatives"])
        sim = await D.similar(store, 1)
        ids = [r["id"] for r in sim]
        assert 1 not in ids and ids[0] == 4, sim                   # the other launch planning: same people, same words
        assert {"Hina", "Ali"} <= set(sim[0]["people"]) and sim[0]["words"]
    asyncio.run(with_store(go))


def test_description_and_publishing(demo):
    from pytts import iiif as I

    async def go(c, H):
        d = await (await c.get("/api/files/1/description", headers=H)).json()
        assert d["access"] == "private" and d["published"] is None and d["rights"]
        bad = await c.patch("/api/files/1/description", headers=H, json={"rights": "all mine"})
        assert bad.status == 400
        bad = await c.patch("/api/files/1/description", headers=H, json={"languages": ["english!"]})
        assert bad.status == 400
        r = await (await c.patch("/api/files/1/description", headers=H, json={
            "label": {"en": "Launch planning", "ur": "لانچ کی منصوبہ بندی"}, "summary": {"en": "Plans for the launch party."},
            "people": [{"name": "Hina", "role": "creator", "voice": "Hina"}, {"name": "Ali", "role": "contributor"}],
            "subjects": ["Launches", "Lahore"], "rights": "http://creativecommons.org/licenses/by-nc/4.0/",
            "requiredStatement": {"label": "Attribution", "value": "The team archive"},
            "provider": {"label": "Our archive", "homepage": "https://example.org"}, "identifiers": ["FAM-001"],
            "related": [{"label": "Photos", "url": "https://example.org/photos"}],
            "pairs": [{"label": "Occasion", "value": "Launch"}], "dcterms": [{"term": "spatial", "value": "Lahore"}],
            "navDate": "2024-03-02"})).json()
        assert r["description"]["subjects"] == ["Launches", "Lahore"]
        man = await (await c.get("/api/files/1/iiif", headers=H)).json()
        assert man["label"]["ur"] == ["لانچ کی منصوبہ بندی"] and man["rights"].endswith("/by-nc/4.0/")
        assert man["requiredStatement"]["value"]["none"] == ["The team archive"]
        assert man["provider"][0]["label"]["none"] == ["Our archive"]
        labels = [list(p["label"].values())[0][0] for p in man["metadata"]]
        assert {"Creator", "Contributor", "Subject", "Identifier", "Occasion", "dcterms:spatial"} <= set(labels)
        assert man["structures"][0]["id"].endswith("/range/chapters")
        assert not I.validate(man), I.validate(man)
        # private: the published addresses don't answer, even signed in
        assert (await c.get("/iiif/1/manifest")).status == 404
        assert (await c.get("/public/media/1")).status == 404
        r = await (await c.patch("/api/files/1/description", headers=H,
                                 json={"access": "public", "open": {"media": True, "text": False, "index": True}})).json()
        assert r["access"] == "public" and r["published"].endswith("/iiif/1/manifest")
        pub = await c.get("/iiif/1/manifest")                      # no token
        assert pub.status == 200 and pub.headers["Access-Control-Allow-Origin"] == "*"
        pm = json.loads(await pub.text())
        assert pm["id"].endswith("/iiif/1/manifest") and "/public/media/1" in json.dumps(pm["items"])
        assert "annotations" not in pm["items"][0]                 # the words aren't opened
        assert "rendering" not in pm and not I.validate(pm)
        assert (await c.get("/public/media/1", headers={"Range": "bytes=0-99"})).status == 206
        assert (await c.get("/public/media/2")).status == 404      # another recording stays private
        assert (await c.get("/api/files/1")).status == 401         # the app itself still needs signing in
    run_web(settings(), go)
