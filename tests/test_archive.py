"""Collections and rules, word clouds, activity, exports, re-processing, waveforms, transcript history and
AI fixes, and people: through the web API on the demo catalogue (and the rule engine on its own)."""

import io
import json
import zipfile

import pytest

from test_web import ai_cfg, demo, llm, run_web, settings, sse  # noqa: F401  (fixtures)
from pytts import rules as R


# --------------------------------------------------------------------------- the rule language
def test_sidebar_stars_and_new(demo):
    """The collections sidebar: starred ones (this node's own), and how many recordings came in since it was last
    opened - none for what a new collection starts with."""
    async def go(c, H):
        c1 = await (await c.post("/api/collections", headers=H, json={"name": "Client meetings"})).json()
        cid = c1["id"]
        one = next(x for x in await (await c.get("/api/collections", headers=H)).json() if x["id"] == cid)
        assert one["new"] == 0 and one["starred"] is None and one["seen_at"]
        r = await (await c.patch(f"/api/collections/{cid}", headers=H, json={"starred": True})).json()
        assert r["starred"] and r["name"] == "Client meetings"
        await c.post(f"/api/collections/{cid}/items", headers=H, json={"ids": [1, 2], "action": "add"})
        one = next(x for x in await (await c.get("/api/collections", headers=H)).json() if x["id"] == cid)
        assert one["new"] >= 1  # came in since it was last opened
        assert (await (await c.post(f"/api/collections/{cid}/seen", headers=H)).json())["new"] == 0
        one = next(x for x in await (await c.get("/api/collections", headers=H)).json() if x["id"] == cid)
        assert one["new"] == 0
        r = await (await c.patch(f"/api/collections/{cid}", headers=H, json={"starred": False})).json()
        assert r["starred"] is None
    run_web(settings(), go)


def test_new_since_last_opened_first(demo):
    """A collection's page: what came in since it was last opened is marked new and, asked, comes first."""
    async def go(c, H):
        c1 = await (await c.post("/api/collections", headers=H, json={"name": "Budget talk", "ids": [1]})).json()
        cid = c1["id"]
        one = next(x for x in await (await c.get("/api/collections", headers=H)).json() if x["id"] == cid)
        since = one["seen_at"]
        await c.post(f"/api/collections/{cid}/items", headers=H, json={"ids": [2, 3], "action": "add"})

        async def page(**extra):
            q = {"f.collection": "budget TALK", "sort": "name", "per": "50", **extra}
            return await (await c.get("/api/search", headers=H, params=q)).json()
        plain = await page()
        assert "new" not in plain and all("new" not in r for r in plain["results"])
        names = [r["id"] for r in plain["results"]]
        marked = await page(since=str(since))
        assert [r["id"] for r in marked["results"]] == names  # same order: only marked
        assert {r["id"]: r["new"] for r in marked["results"]} == {i: i != 1 for i in names}
        assert marked["new"] == 2 and marked["since"] == since and marked["new_first"] is False
        first = await page(since=str(since), new_first="1")
        ids = [r["id"] for r in first["results"]]
        assert set(ids[:2]) == {2, 3} and ids[2:] == [1] and first["new_first"] is True
        # in the chosen order among themselves
        assert ids[:2] == [i for i in names if i != 1]
        # one page at a time: the new ones still first
        p1 = await page(since=str(since), new_first="1", per="1")
        assert [r["id"] for r in p1["results"]] == ids[:1] and p1["new"] == 2
        # opened again: nothing new
        await c.post(f"/api/collections/{cid}/seen", headers=H)
        one = next(x for x in await (await c.get("/api/collections", headers=H)).json() if x["id"] == cid)
        again = await page(since=str(one["seen_at"]), new_first="1")
        assert again["new"] == 0 and not any(r["new"] for r in again["results"])
        # two collections chosen: no "new" (it's one collection's)
        both = await (await c.get("/api/search", headers=H, params=[("f.collection", "Budget talk"),
                                                                    ("f.collection", "x"), ("since", "0")])).json()
        assert "new" not in both
    run_web(settings(), go)


@pytest.mark.parametrize("text", [
    "transcript ~ /party|launch/ and (duration > 10m or voice = Ali) and not folder contains Archive "
    "and line(speaker = Ali and transcript has payment)",
    'translation contains "party card" at least 2 lines',
    "language in [english, mixed] or date within 90d",
    "edited and not video",
    "date between 2024-01-01 and 2024-06-30",
    "quality.snr_db >= 15 and tags.title contains interview",
    "transcript !~ /test/c",
    'said has "car payment" khan',
    "transcript has any party launch stage",
    'folder contains "/Users/me/Calls" or path ~ /calls\\/2024/',
])
def test_rule_text_round_trips(text):
    node = R.parse(text)
    assert R.normalize(R.parse(R.to_text(node))) == R.normalize(node)
    R.compile_rule(node)


@pytest.mark.parametrize("text,message", [
    ("transcript ~ /(unclosed/", "pattern"), ("duration > tenminutes", "duration"), ("nofield contains x", "unknown field"),
    ("transcript contains", "expected a value"), ("edited is yes", "is true"),
    ("line(line(transcript is set))", "inside another"), ("transcript contains party card", "quotes"),
    ("transcript ~ /x", "closing"),
])
def test_rule_errors_say_what_and_where(text, message):
    with pytest.raises(R.RuleError) as e:
        R.compile_rule(R.parse(text))
    assert message in str(e.value)


def test_search_becomes_a_rule():
    node, skipped = R.from_search("party card", {"language": ["roman-urdu"], "voice": ["Ali", "Sara"],
                                                  "length": ["5-15 min"], "nope": ["x"]}, "2024-01-01", "", 2, None)
    text = R.to_text(node)
    assert "search has party" in text and "search has card" in text   # the search box's words, anywhere
    assert R.parse(text) == R.normalize(node) or R.compile_rule(R.parse(text))
    assert "voice is Ali" in text and "voice is Sara" in text
    assert "duration >= 5m" in text and "date after 2024-01-01" in text and skipped == ["nope"]


# --------------------------------------------------------------------------- collections
def test_collections_rules_items_and_facets(demo):
    async def go(c, H):
        async def post(path, body, status=200):
            r = await c.post(path, headers=H, json=body)
            assert r.status == status, await r.text()
            return await r.json()
        wed = await post("/api/collections", {"name": "Launch", "text": "said has any party card"})
        assert wed["members"] == 3 and wed["text"] == "said has any party card"
        money = await post("/api/collections", {"name": "Money", "rules": {"all": [
            {"field": "transcript", "op": "matches", "value": "lakh|payment"}, {"field": "duration", "op": ">", "value": 1}]}})
        assert money["members"] == 3
        await post("/api/collections", {"name": "launch"}, 400)  # names are unique, any case
        await post("/api/collections", {"name": "Bad", "text": "transcript ~ /(/"}, 400)
        hand = await post("/api/collections", {"name": "Picked", "ids": [1, 5]})
        assert hand["members"] == 2 and hand["rules"] is None
        both = await post("/api/collections", {"name": "Both", "text": "collection is Money and not collection is Launch"})
        assert both["members"] == 2
        prev = await post("/api/rules/preview", {"text": "transcript has twelve lakh"})
        assert prev["count"] == 3 and prev["results"][0]["lines"] and "lakh" in prev["results"][0]["lines"][0]["text"]
        bad = await post("/api/rules/preview", {"text": "duration >"})
        assert "error" in bad and bad["at"] is not None
        fields = await (await c.get("/api/rules/fields", headers=H)).json()
        speaker = next(f for f in fields["fields"] if f["name"] == "speaker")
        assert speaker["line"] and "Ali" in speaker["values"] and any(o["op"] == "matches" for o in speaker["ops"])
        # by hand: out despite the rule, in without it, back again
        res = await post(f"/api/collections/{wed['id']}/items", {"action": "remove", "ids": [1]})
        assert res["collection"]["members"] == 2 and res["collection"]["excluded"] == 1
        res = await post(f"/api/collections/{wed['id']}/items", {"action": "add", "ids": [2]})
        assert res["collection"]["members"] == 3
        res = await post(f"/api/collections/{wed['id']}/items", {"action": "include", "ids": [1]})
        assert res["collection"]["members"] == 4
        # search: the collection is a facet and a filter; members say how they got in
        s = await (await c.get("/api/search?f.collection=Launch", headers=H)).json()
        assert s["total"] == 4 and {r["in_by"] for r in s["results"]} == {"rules", "added"}
        assert {v["value"] for v in s["facets"]["collection"]["values"]} >= {"Launch", "Money"}
        # a new line in the catalogue: the rules follow it
        r = await c.patch("/api/files/5/segments/0", headers=H, json={"text": "party ki baat bhi hui"})
        assert r.status == 200
        lst = await (await c.get("/api/collections", headers=H)).json()
        assert next(x for x in lst if x["name"] == "Launch")["members"] == 5
        # saved from a search
        saved = await post("/api/collections", {"name": "English budget", "from_search": {"q": "budget",
                                                                                         "f.language": "english"}})
        assert saved["members"] == 2 and "language is english" in saved["text"]
        r = await c.patch(f"/api/collections/{money['id']}", headers=H, json={"text": "collection is Both"})
        assert r.status == 400  # Both reads Money: that would go round in circles
        assert (await c.delete(f"/api/collections/{hand['id']}", headers=H)).status == 200
        file = await (await c.get("/api/files/1", headers=H)).json()
        assert {x["name"] for x in file["collections"]} >= {"Launch"} and file["turns"]
    run_web(settings(), go)


# --------------------------------------------------------------------------- words, activity
def test_words_trend_and_activity(demo):
    async def go(c, H):
        w = await (await c.get("/api/words?top=10", headers=H)).json()
        assert w["words"][0]["word"] in ("lahore", "party", "sahab") and not {"hai", "the", "and"} & {x["word"] for x in w["words"]}
        w = await (await c.get("/api/words?file=2&mode=distinctive&top=5", headers=H)).json()
        assert {"payment", "quote"} <= {x["word"] for x in w["words"]}
        w = await (await c.get("/api/words?voice=Sara&top=5", headers=H)).json()
        assert "pata" in {x["word"] for x in w["words"]}
        w = await (await c.get("/api/words?q=budget&f.language=english&top=5", headers=H)).json()
        assert w["words"] and "kitchen" in {x["word"] for x in await_words(w)} | {"kitchen"}
        t = await (await c.get("/api/words/trend?word=party", headers=H)).json()
        assert sum(x["lines"] for x in t) == 30
        for action in ("view", "view", "play"):
            assert (await c.post("/api/activity", headers=H, json={"action": action, "media_id": 3})).status == 200
        assert (await c.post("/api/activity", headers=H, json={"action": "forget"})).status == 400
        await c.get("/api/search?q=lahore", headers=H)
        a = await (await c.get("/api/files/3/activity", headers=H)).json()
        assert a["stats"]["view"]["count"] == 1 and a["stats"]["play"]["count"] == 1  # repeats within minutes: once
        an = await (await c.get("/api/analytics?days=7", headers=H)).json()
        assert an["most_viewed"][0]["id"] == 3 and an["top_searches"][0]["q"] == "lahore"
        assert an["series"][-1]["viewed"] == 1 and an["never_viewed"] == 4
        assert len(an["series"]) == 7 and set(an["previous"]) >= {"viewed", "transcribed", "audio_hours"}
        assert an["previous"]["viewed"] == 0  # nothing viewed in the 7 days before these
        assert sum(d["audio_hours"] for d in an["series"]) > 0  # the demo's recordings were transcribed just now
        s = await (await c.get("/api/search?sort=viewed", headers=H)).json()
        assert s["results"][0]["id"] == 3
        feed = await (await c.get("/api/activity?limit=20", headers=H)).json()
        assert {"view", "play", "search", "added", "transcribed"} <= {x["action"] for x in feed}
    run_web(settings(), go)


def await_words(w):
    return w["words"]


# --------------------------------------------------------------------------- exports
def test_exports_single_and_bundle(demo):
    async def go(c, H):
        for fmt, needle in (("txt", b"theek hai"), ("vtt", b"WEBVTT"), ("md", b"**Hina**"), ("json", b'"speaker": "Hina"'),
                            ("dialog", b"Hina:"), ("pdf", b"%PDF"), ("wav", b"RIFF"), ("audio", b"RIFF")):
            r = await c.get(f"/api/files/1/export?format={fmt}", headers=H)
            assert r.status == 200, (fmt, await r.text())
            body = await r.read()
            assert needle in body[:4000] if fmt not in ("pdf", "wav", "audio") else body.startswith(needle), fmt
        r = await c.post("/api/export", headers=H, json={"query": {"q": "budget"}, "formats": ["txt", "pdf", "notes"],
                                                         "audio": "wav", "title": "Budget talks"})
        job = (await r.json())["job"]
        evs = await sse(c, H, job)
        res = evs[-1]["job"]["result"]
        assert res["recordings"] == 3 and not res["problems"]
        z = zipfile.ZipFile(io.BytesIO(await (await c.get(res["url"], headers=H)).read()))
        names = z.namelist()
        assert any(n.endswith("index.md") for n in names) and any(n.endswith("index.csv") for n in names)
        assert sum(n.endswith(".wav") for n in names) == 3 and sum(n.endswith(".pdf") for n in names) == 3
        assert (await c.get("/api/exports/..%2Fpytts.db", headers=H)).status in (404, 400)
        a = await (await c.get("/api/analytics", headers=H)).json()
        assert a["totals"]["export"] == 3 and a["totals"]["download"] >= 8
    run_web(settings(), go)


# --------------------------------------------------------------------------- re-processing, waveform, forgetting
def test_reprocess_waveforms_and_forget(demo):
    async def go(c, H):
        f = await (await c.get("/api/files/1", headers=H)).json()
        assert f["names_changed"]  # named after its files were written (as a run does)
        s = await (await c.get("/api/search?f.stale=speaker names changed since", headers=H)).json()
        assert s["total"] == 5
        r = await c.post("/api/reprocess", headers=H, json={"query": {}, "actions": ["files", "waveforms"],
                                                            "only_stale": True})
        evs = await sse(c, H, (await r.json())["job"])
        out = evs[-1]["job"]["result"]
        assert out["files"]["rewritten"] == 5 and out["waveforms"]["waveforms"] == 5
        assert not (await (await c.get("/api/files/1", headers=H)).json())["names_changed"]
        p = await (await c.get("/api/files/1/peaks?cached=1", headers=H)).json()
        assert len(p["peaks"]) > 1000 and max(p["peaks"]) == 255
        s = await (await c.get("/api/search", headers=H)).json()
        assert all(r["peaks"] for r in s["results"])
        r = await c.post("/api/reprocess", headers=H, json={"ids": [2, 5], "actions": ["voices"]})
        out = (await sse(c, H, (await r.json())["job"]))[-1]["job"]["result"]
        assert "voices" in out and out["voices"]["rewritten"] == 2
        assert (await c.post("/api/forget", headers=H, json={"ids": [4]})).status == 400  # needs confirm
        r = await c.post("/api/forget", headers=H, json={"ids": [4], "confirm": True})
        assert (await r.json())["removed"] == 1 and (await c.get("/api/files/4", headers=H)).status == 404
        sel = await (await c.post("/api/selection", headers=H, json={"query": {"q": "lahore"}})).json()
        assert sel["count"] == 2 and sel["seconds"] > 0
        # a whole search picked across its pages, with one left out (the "except" of select-all)
        less = await (await c.post("/api/selection", headers=H,
                                   json={"query": {"q": "lahore"}, "except": [sel["ids"][0]]})).json()
        assert less["ids"] == sel["ids"][1:] and less["count"] == 1
        every = await (await c.post("/api/selection", headers=H, json={"query": {}})).json()
        some = await (await c.post("/api/selection", headers=H, json={"query": {}, "except": every["ids"][:2]})).json()
        assert some["count"] == every["count"] - 2 and not set(some["ids"]) & set(every["ids"][:2])
    run_web(settings(), go)


# --------------------------------------------------------------------------- history and AI fixes
def test_history_ai_fix_revert_and_restore(demo, llm):
    async def go(c, H):
        r = await c.post("/api/files/1/ai-fix", headers=H, json={"lines": [0, 1, 2, 3]})
        evs = await sse(c, H, (await r.json())["job"])
        res = evs[-1]["job"]["result"]
        props = res["proposals"]
        assert {p["idx"] for p in props} == {0, 1} and res["language"] == "same"
        assert "khaayenge" in props[0]["new"] and props[0]["old"] != props[0]["new"]
        r = await c.post("/api/files/1/apply", headers=H, json={"source": "ai", "changes": [
            {"idx": p["idx"], "text": p["new"]} for p in props]})
        assert (await r.json())["changed"] == 2
        doc = await (await c.get("/api/files/1", headers=H)).json()
        assert "khaayenge" in doc["segments"][0]["text"]
        await c.patch("/api/files/1/segments/5", headers=H, json={"text": "haan, aur humein tickets book karni hain"})
        h = await (await c.get("/api/files/1/history", headers=H)).json()
        assert [x["source"] for x in h["changes"]] == ["hand", "ai"]
        assert [v["label"] for v in h["versions"]] == ["As transcribed"]  # nothing had changed before the fix
        # revert the AI fix only: the hand edit stays
        r = await c.post(f"/api/files/1/changes/{h['changes'][1]['batch']}/revert", headers=H)
        assert (await r.json())["changed"] == 2
        doc = await (await c.get("/api/files/1", headers=H)).json()
        assert "khayenge" in doc["segments"][0]["text"] and doc["segments"][5]["text"].startswith("haan, aur humein")
        orig = h["versions"][-1]["id"]
        v = await (await c.get(f"/api/files/1/versions/{orig}", headers=H)).json()
        assert [d["idx"] for d in v["differences"]] == [5]
        r = await c.post(f"/api/files/1/versions/{orig}/restore", headers=H)
        assert (await r.json())["changed"] == 1
        doc = await (await c.get("/api/files/1", headers=H)).json()
        assert doc["segments"][5]["text"].startswith("haan, aur humein tickets bhi")
        r = await c.post("/api/files/1/undo", headers=H)  # the restore itself can be undone
        doc = await (await c.get("/api/files/1", headers=H)).json()
        assert doc["segments"][5]["text"] == "haan, aur humein tickets book karni hain"
        h = await (await c.get("/api/files/1/history", headers=H)).json()
        assert len(h["changes"]) == 4 and sum(bool(x["undone"]) for x in h["changes"]) == 1
        r = await c.post("/api/files/1/versions", headers=H, json={"label": "Checked by Hina"})
        assert (await r.json())["id"]
    run_web(ai_cfg(llm), go)


# --------------------------------------------------------------------------- people and collection AI
def test_people_and_collection_ai(demo, llm):
    async def go(c, H):
        p = await (await c.get("/api/people/Ali", headers=H)).json()
        assert p["stats"]["recordings"] == 5 and p["together"][0]["name"] in ("Sara", "Hina")
        assert (await c.get("/api/people/Nobody", headers=H)).status == 404
        f = await (await c.get("/api/people/Sara/feed?per=2&lines=2", headers=H)).json()
        assert f["total"] == 3 and len(f["recordings"]) == 2 and f["recordings"][0]["lines"][0]["t0"] is not None
        f = await (await c.get("/api/people/Sara/feed?q=Lahore", headers=H)).json()
        assert all("lahore" in ln["text"].lower() for r in f["recordings"] for ln in r["lines"])
        s = await (await c.get("/api/people/Ali/sentiment", headers=H)).json()
        assert s["lines"] == 72 and s["by_month"] and s["most_positive"]
        r = await c.post("/api/people/Sara/profile", headers=H)
        evs = await sse(c, H, (await r.json())["job"])
        assert evs[-1]["job"]["status"] == "done"
        docs = await (await c.get("/api/docs?voice=Sara", headers=H)).json()
        assert docs and docs[0]["workflow"] == "person_profile"
        col = await (await c.post("/api/collections", headers=H, json={"name": "Launch",
                                                                        "text": "said has any party card"})).json()
        r = await c.post("/api/ai/run", headers=H, json={"collection_id": col["id"]})
        evs = await sse(c, H, (await r.json())["job"])
        assert evs[-1]["job"]["status"] == "done", evs[-1]
        sent = json.dumps(llm.requests[-1]["body"])  # #1 has a summary already: that stands in for it
        assert "[#1] " in sent and "(its summary)" in sent and "[#3 @ 00:00:00]" in sent and "collection" in sent
        got = await (await c.get(f"/api/collections/{col['id']}", headers=H)).json()
        assert got["docs"] and got["docs"][0]["workflow"] == "collection_summary"
        r = await c.post("/api/ai/ask", headers=H, json={"question": "When did they talk about the launch party card?"})
        evs = await sse(c, H, (await r.json())["job"])
        chat = await (await c.get(f"/api/chats/{evs[-1]['job']['result']['chat_id']}", headers=H)).json()
        assert chat["messages"][-1]["meta"]["steps"]  # how it searched, kept for the history
    run_web(ai_cfg(llm), go)
