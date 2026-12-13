"""The catalogue query layer, the web API (aiohttp test client) and the AI features against a stand-in
chat-completions server. Uses the demo catalogue (tests/demo_catalog.py)."""

import asyncio
import dataclasses
import importlib
import json
import os
import shutil
import stat
import subprocess
import sys
from pathlib import Path

import pytest

from conftest import PROJECT, SPEECH  # noqa: F401  (sys.path)

aiohttp = pytest.importorskip("aiohttp")


@pytest.fixture
def demo(tmp_path, monkeypatch):
    """A fresh demo catalogue under its own PYTTS_HOME; settings reloaded so HOME points there."""
    monkeypatch.setenv("PYTTS_HOME", str(tmp_path / "home"))
    monkeypatch.setenv("PYTTS_TEST_SPEECH", str(SPEECH))
    for var in ("PYTTS_AI_API_KEY", "OPENAI_API_KEY", "PYTTS_CONFIG"):
        monkeypatch.delenv(var, raising=False)
    import pytts.settings as S
    importlib.reload(S)
    import demo_catalog
    asyncio.run(demo_catalog.build(tmp_path))
    yield tmp_path
    importlib.reload(S)


def settings(**kw):
    import pytts.settings as S
    kw.setdefault("graph_auto", False)       # the web app's graph keeper only where a test asks for it
    kw.setdefault("graph_dbpedia", "off")    # nothing to the public DBpedia from the tests
    cfg, _ = S.load(kw, None)
    return cfg


async def with_store(fn):
    from pytts.store import Store
    store = await Store(settings().db).open()
    try:
        return await fn(store)
    finally:
        await store.close()


# --------------------------------------------------------------------------- catalogue
def test_search_facets_and_snippets(demo):
    from pytts import catalog as C

    async def go(store):
        r = await C.search(store, C.Query("party"))
        assert r["total"] == 3 and all(x["snippets"] for x in r["results"])
        assert "<mark>party</mark>" in r["results"][0]["snippets"][0]["html"]
        assert r["results"][0]["snippets"][0]["speaker"] in ("Ali", "Sara", "Hina")  # names, not S1
        langs = {v["value"]: v["count"] for v in r["facets"]["language"]["values"]}
        assert langs == {"roman-urdu": 3}
        both = await C.search(store, C.Query.from_params({"f.voice": ["Ali", "Sara"]}))
        assert both["total"] == 3  # files with both of them (AND)
        en = await C.search(store, C.Query.from_params({"f.language": ["english"], "sort": "oldest"}))
        assert [x["name"][:10] for x in en["results"]] == ["2023-11-11", "2024-04-15"]
        # an OR facet keeps its other values visible
        assert {v["value"] for v in en["facets"]["language"]["values"]} == {"english", "roman-urdu"}
        dated = await C.search(store, C.Query("", {}, "2024-04-01", "2024-05-31"))
        assert dated["total"] == 2
        mins = await C.search(store, C.Query("", {}, min_minutes=5.5))
        assert all(x["duration"] >= 330 for x in mins["results"])
        lines = await C.transcript_lines(store, 1)
        assert lines[0].startswith("[00:00:00] Hina: Tariq sahab aaj")
    asyncio.run(with_store(go))


def test_edits_history_and_sidecars(demo):
    from pytts import catalog as C
    media = demo / "media" / "2024-03-02 Launch planning.wav"

    async def go(store):
        await C.edit_segment(store, 1, 0, text="Tariq sahab aaj  shaam ko khana JALDI khayenge nihari")
        txt = Path(str(media) + ".transcription.txt").read_text()
        assert txt.startswith("Tariq sahab aaj shaam ko khana JALDI khayenge nihari\n")
        await C.edit_segment(store, 1, 1, speaker="S3")
        doc = await C.file_doc(store, 1)
        assert doc["segments"][1]["speaker"] == "S3" and doc["edits"] == 2 and doc["edited_lines"] == [0]
        assert doc["media"]["edited"]
        hit = await C.search(store, C.Query("nihari"))
        assert hit["total"] == 1  # the full-text index follows edits
        await C.undo_edit(store, 1)
        await C.undo_edit(store, 1)
        doc = await C.file_doc(store, 1)
        assert doc["edits"] == 0 and doc["media"]["edited"] is None
        from pytts import versions as V
        hist = await V.history(store, 1)  # undone, but kept: nothing in the history is lost
        assert [bool(c["undone"]) for c in hist["changes"]] == [True, True]
        assert [v["label"] for v in hist["versions"]] == ["As transcribed"]
        assert Path(str(media) + ".transcription.txt").read_text().startswith("Tariq sahab aaj shaam ko khana jaldi")
        with pytest.raises(ValueError):
            await C.edit_segment(store, 1, 0, text="   ")
        await C.delete_segment(store, 1, 2)
        assert "card aa gaya hai\n" not in Path(str(media) + ".transcription.txt").read_text()
    asyncio.run(with_store(go))


def test_voices_dashboard_and_docs(demo):
    from pytts import catalog as C

    async def go(store):
        ov = await C.voices_overview(store)
        assert {v["name"] for v in ov["voices"]} == {"Ali", "Hina", "Sara", "Unknown 1"}
        sp = await C.speakers_list(store, voice="Ali")
        sim = await C.similar_speakers(store, sp[0]["id"])
        assert sim[0]["voice"] == "Ali" and sim[0]["similarity"] > 0.9
        d = await C.dashboard(store)
        assert d["totals"]["transcribed"] == 5 and len(d["by_month"]) == 5 and len(d["runs"]) == 3
        out = d["runs"][-1]["outcomes"]  # what each run's files came to
        assert set(out) == {"transcribed", "reused", "skipped", "voices", "deferred", "no_speech", "not_run", "failed"}
        assert sum(out.values()) <= d["runs"][-1]["files"]
        assert d["timings"]["stage_seconds"]["whisper"] == 205.0
        did = await C.save_doc(store, 2, "workflow", "Notes", "## Hi [#2 @ 00:00:05]", "summary")
        assert (await C.doc(store, did))["content"].startswith("## Hi")
        assert len(await C.docs(store, media_id=2)) == 1
        cid = await C.new_chat(store, None, "q?")
        await C.add_message(store, cid, "user", "q?")
        assert (await C.chat_messages(store, cid))[0]["content"] == "q?"
        wid = await C.add_watch(store, str(Path.cwd()))
        await C.set_watch(store, wid, enabled=0, files=3)
        assert (await C.watches(store))[0]["files"] == 3
    asyncio.run(with_store(go))


# --------------------------------------------------------------------------- AI
@pytest.fixture
def llm():
    from fake_llm import FakeLLM
    f = FakeLLM()
    yield f
    f.close()


def ai_cfg(llm, **kw):
    return settings(ai_provider="custom", ai_base_url=llm.url, ai_model="fake-1", **kw)


def test_workflows_chunk_merge_and_follow_up(demo, llm):
    from pytts.ai import Recording, Runner, get_workflow, workflows
    from pytts.llm import Client
    assert {"summary", "minutes", "action_items", "chapters", "english", "qa"} <= set(workflows())
    cfg = ai_cfg(llm, ai_context_tokens=400)  # tiny: forces parts + merge
    client = Client.from_settings(cfg)

    async def go(store):
        return await Recording.load(store, 1)
    rec = asyncio.run(with_store(go))
    events = []
    res = Runner(client, cfg, events.append).run(get_workflow("summary"), rec)
    assert res["chunks"] > 1 and res["content"].startswith("MERGED") and res["calls"] == res["chunks"] + 1
    assert any(e["type"] == "text" for e in events)  # the last step streams
    qa = Runner(client, cfg).run(get_workflow("qa"), rec)
    assert "## What's unresolved" in qa["content"] and "ANSWER to: What is still unresolved" in qa["content"]
    convo = [r["body"]["messages"] for r in llm.requests if "Given all that" in json.dumps(r["body"])][-1]
    assert any("What is still unresolved" in m["content"] for m in convo if m["role"] == "user")  # multi-turn
    custom = Runner(client, settings(ai_provider="custom", ai_base_url=llm.url, ai_model="fake-1")).run(
        get_workflow("List every amount of money mentioned, with who said it"), rec)
    assert custom["calls"] == 1 and "Transcript:" in llm.requests[-1]["body"]["messages"][-1]["content"]
    english = Runner(client, cfg).run(get_workflow("english"), rec)
    assert "Part 1 of" not in english["content"]  # map with join: plain


def test_user_workflow_file(demo, llm):
    import pytts.ai as ai
    importlib.reload(ai)
    ai.USER_DIR.mkdir(parents=True, exist_ok=True)
    (ai.USER_DIR / "money.yml").write_text("title: Money\nsteps:\n  - prompt: 'Amounts in {title}: {transcript}'\n"
                                           "  - ask: And who owes whom?\n")
    (ai.USER_DIR / "broken.yml").write_text("steps:\n  - nothing: here\n")
    wfs = ai.workflows()
    assert wfs["money"].source == "yours" and [s["kind"] for s in wfs["money"].steps] == ["prompt", "ask"]
    assert wfs["broken"].description.startswith("BROKEN")
    with pytest.raises(ValueError):
        ai.get_workflow("broken")


def test_agent_tools_limits_fallback_and_report(demo, llm):
    from fake_llm import FakeLLM
    from pytts.ai import Agent
    from pytts.llm import Client
    cfg = ai_cfg(llm)

    async def go(store):
        events = []
        agent = Agent(store, Client.from_settings(cfg), cfg, events.append, max_calls=5)
        res = await agent.run("When did they talk about the launch party card?")
        assert res["tool_calls"] == 2 and res["answer"].startswith("It came up in [#")
        assert [e["name"] for e in events if e["type"] == "tool"] == ["search_transcripts", "read_transcript"]
        assert res["sources"] and "party" in agent.notes[0]
        report = await agent.report("When?", res)
        assert report.startswith("# Report")
        capped = Agent(store, Client.from_settings(cfg), cfg, None, max_calls=1)
        res = await capped.run("Budget for the kitchen?")
        assert res["tool_calls"] == 1 and "You have used all 1 tool calls" in json.dumps(llm.requests[-1]["body"])
        no_tools = FakeLLM(no_tools=True)
        try:
            c2 = dataclasses.replace(cfg, ai_base_url=no_tools.url)
            res = await Agent(store, Client.from_settings(c2), c2, None, 5).run("Lahore tickets?")
            assert res["json_mode"] and res["tool_calls"] == 2 and res["answer"].startswith("It came up")
        finally:
            no_tools.close()
        c3 = dataclasses.replace(cfg, ai_provider="anthropic", ai_api_key="k")
        res = await Agent(store, Client.from_settings(c3), c3, None, 5).run("Lahore tickets?")
        assert res["tool_calls"] == 2 and llm.requests[-1]["path"].endswith("/messages")
        assert {k.lower(): v for k, v in llm.requests[-1]["headers"].items()}.get("x-api-key") == "k"
        # tools on their own
        a = Agent(store, Client.from_settings(cfg), cfg)
        assert "Ali" in await a.tool("list_speakers", {})
        assert "recording(s) in all" in await a.tool("count", {"by": "year"})
        assert "continues at" in await a.tool("read_transcript", {"file_id": 1, "max_chars": 600})
        assert "2023-11-11" in await a.tool("list_files", {"language": "english", "sort": "oldest"})
        # a filter the question didn't need: the words alone still find it, and the model is told why
        out = await a.tool("search_transcripts", {"query": "party card", "language": "mixed"})
        assert out.startswith("Nothing with language=mixed; without that filter") and "#1 " in out
        assert "language: roman-urdu" in out and "speaker: " in out
        out = await a.tool("list_files", {"language": "klingon"})
        assert out.startswith("no recordings with language=klingon. Values in the archive: language:")
        assert "with language=mixed or without it" in await a.tool("search_transcripts", {"query": "zzqx",
                                                                                          "language": "mixed"})
        # many words no single line has together: lines with any of them, best first
        out = await a.tool("search_transcripts", {"query": "money budget cost payment price"})
        assert out.startswith("No line has all of those words; lines with any of them:") and "**budget**" in out
        out = await a.tool("search_transcripts", {"query": "money budget payment", "language": "mixed"})
        assert out.startswith("No line has all of those words, and nothing with language=mixed") and "#2 " in out
    asyncio.run(with_store(go))


def test_client_problems_and_models(llm, monkeypatch):
    from pytts.llm import Client, LLMError
    monkeypatch.delenv("OPENAI_API_KEY", raising=False)
    monkeypatch.delenv("PYTTS_AI_API_KEY", raising=False)
    assert "ai_model" in Client("openai").problem()
    assert "API key" in Client("openai", model="m").problem()
    assert "ai_base_url" in Client("azure").problem()
    assert Client("custom", llm.url, "fake-1").models() == ["fake-1", "fake-2"]
    with pytest.raises(LLMError):
        Client("custom", "http://127.0.0.1:9", "m", timeout=2).chat([{"role": "user", "content": "x"}])
    az = Client("azure", "https://r.openai.azure.com/openai/deployments/d", key="k")
    assert az._url("chat/completions").endswith("?api-version=2024-10-21") and az._headers()["api-key"] == "k"


# --------------------------------------------------------------------------- web API
def run_web(cfg, fn, token="tok"):
    from aiohttp.test_utils import TestClient, TestServer
    from pytts.web.server import Server

    async def go():
        srv = Server(cfg, access_token=token)
        client = TestClient(TestServer(srv.app, host="127.0.0.1"))
        await client.start_server()
        try:
            return await fn(client, {"Authorization": f"Bearer {token}", "X-Pytts": "1"})
        finally:
            await client.close()
    return asyncio.run(go())


async def sse(client, headers, job):
    r = await client.get(f"/api/jobs/{job}/events", headers=headers)
    return [json.loads(line[6:]) for line in (await r.text()).splitlines() if line.startswith("data: ")]


def test_web_guard_and_catalogue(demo):
    async def go(c, H):
        assert (await c.get("/api/search")).status == 401
        assert (await c.get("/api/search", headers={**H, "Host": "attacker.example"})).status == 403
        assert (await c.patch("/api/files/1/segments/0", headers={"Authorization": H["Authorization"]},
                              json={"text": "x"})).status == 403
        r = await c.post("/api/login", headers={"X-Pytts": "1"}, json={"token": "tok"})
        assert r.status == 200 and "pytts_token=tok" in r.headers["Set-Cookie"] and "HttpOnly" in r.headers["Set-Cookie"]
        assert (await c.post("/api/login", headers={"X-Pytts": "1"}, json={"token": "wrong"})).status == 401
        assert (await c.post("/api/login", json={"token": "tok"})).status == 403  # no X-Pytts: not from a form
        d = await (await c.get("/api/search?q=budget&f.language=english", headers=H)).json()
        assert d["total"] == 2 and d["results"][0]["snippets"]
        doc = await (await c.get("/api/files/2", headers=H)).json()
        assert doc["media"]["playable"] and doc["media"]["exists"] and len(doc["speakers"]) == 2
        r = await c.patch("/api/files/2/segments/0", headers=H, json={"text": "let's go through the BUDGET"})
        assert (await r.json())["changed"] == ["text"]
        assert (await (await c.post("/api/files/2/undo", headers=H)).json())["undone"]["lines"] == 1
        r = await c.get("/media/2", headers={**H, "Range": "bytes=0-99"})
        assert r.status == 206 and r.headers["Content-Range"].startswith("bytes 0-99/")
        assert (await c.get("/media/999", headers=H)).status == 404
        r = await c.get("/api/sample?voice=Ali&n=1", headers=H)
        assert r.status == 200 and r.headers["Content-Type"] == "audio/wav" and len(await r.read()) > 10000
        r = await c.get("/api/files/2/export?format=srt", headers=H)
        assert "00:00:00,000 -->" in await r.text() and "attachment" in r.headers["Content-Disposition"]
        v = await (await c.get("/api/voices", headers=H)).json()
        assert {x["name"] for x in v["voices"]} == {"Ali", "Hina", "Sara", "Unknown 1"}
        r = await c.post("/api/voices/Unknown 1/rename", headers=H, json={"to": "Bilal"})
        assert (await r.json())["result"] == "renamed"
        dialog = Path(str(demo / "media" / "2024-04-15 Budget meeting.wav") + ".transcription.dialog.txt")
        assert "Bilal:" in dialog.read_text()  # naming rewrites the files next to the recording
        assert (await (await c.get("/api/dashboard", headers=H)).json())["totals"]["transcribed"] == 5
        assert (await c.get("/", headers=H)).status == 404  # the API serves no pages: that's pytts ui
    run_web(settings(), go)


def test_web_settings_secrets_and_watch(demo):
    import pytts.settings as S

    async def go(c, H):
        r = await c.post("/api/settings", headers=H, json={"ai_model": "gpt-x", "watch_settle": 30, "bogus": 1})
        assert set((await r.json())["saved"]) == {"ai_model", "watch_settle"}
        text = S.CONFIG_FILE.read_text()
        assert "ai_model: gpt-x" in text and "watch_settle: 30" in text
        r = await c.post("/api/settings/secret", headers=H, json={"ai_api_key": "sk-secret"})
        assert r.status == 200
        assert stat.S_IMODE(S.SECRETS_FILE.stat().st_mode) == 0o600 and "sk-secret" not in S.CONFIG_FILE.read_text()
        got = await (await c.get("/api/settings", headers=H)).json()
        assert got["settings"]["ai_api_key"] == "set" and got["settings"]["ai_model"] == "gpt-x"
        assert "sk-secret" not in json.dumps(got)
        assert S.load({}, None)[0].ai_api_key == "sk-secret"
        assert S.as_dict(S.load({}, None)[0])["ai_api_key"] == "***"
        r = await c.post("/api/watch", headers=H, json={"path": str(demo / "media"), "start": False})
        assert r.status == 200
        w = await (await c.get("/api/watch", headers=H)).json()
        assert w["folders"][0]["path"] == str((demo / "media").resolve()) and not w["active"]
        assert (await c.post("/api/watch", headers=H, json={"path": "/no/such/dir"})).status == 400
    run_web(settings(), go)


def test_web_ai_jobs(demo, llm):
    async def go(c, H):
        assert (await (await c.get("/api/ai/status", headers=H)).json())["ready"]
        job = (await (await c.post("/api/ai/run", headers=H, json={"file_id": 1, "workflow": "summary"})).json())["job"]
        evs = await sse(c, H, job)
        end = evs[-1]["job"]
        assert end["status"] == "done" and end["result"]["doc_id"] and any(e["type"] == "text" for e in evs)
        docs = await (await c.get("/api/docs?file=1", headers=H)).json()
        assert any(d["workflow"] == "summary" for d in docs)
        job = (await (await c.post("/api/ai/ask", headers=H, json={"question": "party card?", "report": True})).json())["job"]
        evs = await sse(c, H, job)
        res = evs[-1]["job"]["result"]
        assert [e["type"] for e in evs if e["type"] in ("tool", "answer")] == ["tool", "tool", "answer"]
        assert res["report_id"] and res["chat_id"]
        md = await (await c.get(f"/api/docs/{res['report_id']}/download", headers=H)).text()
        assert "/file/12?t=4" in md  # citations become links into the app
        follow = (await (await c.post("/api/ai/ask", headers=H, json={"question": "and Lahore?", "chat_id": res["chat_id"]})).json())["job"]
        await sse(c, H, follow)
        chat = await (await c.get(f"/api/chats/{res['chat_id']}", headers=H)).json()
        assert [m["role"] for m in chat["messages"]] == ["user", "assistant", "user", "assistant"]
        job = (await (await c.post("/api/ai/chat", headers=H, json={"file_id": 2, "message": "budget?"})).json())["job"]
        evs = await sse(c, H, job)
        assert evs[-1]["job"]["result"]["answer"].startswith("ANSWER to: budget?")
        r = await c.post("/api/ai/run", headers=H, json={"file_id": 1, "workflow": "nope"})
        assert r.status == 400
    run_web(ai_cfg(llm), go)


def test_ui_service_forwards_to_the_api(demo, tmp_path):
    """pytts ui: the app's pages (any route), and /api + /media forwarded with cookies, ranges and streams."""
    from aiohttp.test_utils import TestClient, TestServer
    from pytts.web.server import Server
    from pytts import webapp

    async def go():
        api = TestServer(Server(settings(), access_token="tok").app, host="127.0.0.1")
        await api.start_server()
        ui = webapp.UI(f"http://127.0.0.1:{api.port}", "127.0.0.1")
        c = TestClient(TestServer(ui.app, host="127.0.0.1"))
        await c.start_server()
        try:
            r = await c.get("/people/Ali")
            assert r.status in (200, 503) and "pytts" in await r.text()   # the app (or how to build it)
            assert (await c.get("/api/info")).status == 401
            r = await c.post("/api/login", headers={"X-Pytts": "1"}, json={"token": "tok"})
            assert r.status == 200 and "pytts_token" in r.headers.get("Set-Cookie", "")
            H = {"Cookie": "pytts_token=tok"}
            assert (await (await c.get("/api/info", headers=H)).json())["version"]
            r = await c.get("/media/2", headers={**H, "Range": "bytes=0-99"})
            assert r.status == 206 and len(await r.read()) == 100
            assert (await c.get("/api/info", headers={**H, "Host": "evil.example"})).status == 403
            r = await c.get("/api/events", headers=H)
            first = await r.content.readline()
            assert first.startswith(b"data:") and b"hello" in first
            r.close()
        finally:
            await c.close()
            await api.close()
    asyncio.run(go())
    if webapp.built():
        assert (webapp.DIST / "index.html").read_text().count("<script") >= 1


def test_ui_service_is_quiet_when_the_browser_goes_away(caplog, monkeypatch):
    """A player seeking (it drops its old range request) or a closed tab: 'Connection lost' while forwarding is
    not an error. On macOS it arrives as a plain ConnectionError (BrokenPipeError underneath)."""
    import logging
    from aiohttp import web
    from aiohttp.test_utils import TestClient, TestServer
    from pytts import webapp

    async def go():
        api = web.Application()

        async def big(request):
            return web.Response(body=b"x" * 300_000, content_type="audio/wav")
        api.router.add_get("/media/{x}", big)
        up = TestServer(api, host="127.0.0.1")
        await up.start_server()
        ui = webapp.UI(f"http://127.0.0.1:{up.port}", "127.0.0.1")
        c = TestClient(TestServer(ui.app, host="127.0.0.1"))
        await c.start_server()
        real = web.StreamResponse.write

        async def lost(self, data):  # what the browser closing its end looks like from here
            if self._req is not None and self._req.transport is not None:
                self._req.transport.close()
            raise ConnectionError("Connection lost")
        try:
            monkeypatch.setattr(web.StreamResponse, "write", lost)
            r = await asyncio.wait_for(c.get("/media/1"), 10)
            await asyncio.wait_for(r.read(), 10)
        except Exception:
            pass  # the client may see a cut-off body: that's the point
        finally:
            monkeypatch.setattr(web.StreamResponse, "write", real)
            await c.close()
            await up.close()
    with caplog.at_level(logging.ERROR):
        asyncio.run(go())
    assert not [r for r in caplog.records if "Error handling request" in r.getMessage()]


def test_voices_unmerge(demo):
    """Merging a voice into another can be undone: the name comes back with the speakers it brought."""
    async def go(c, H):
        before = {v["name"]: v for v in (await (await c.get("/api/voices", headers=H)).json())["voices"]}
        assert {"Sara", "Hina"} <= set(before)
        r = await (await c.post("/api/voices/Sara/rename", headers=H, json={"to": "Hina"})).json()
        assert r["result"] == "merged" and r["merge"]
        mid = r["merge"]
        names = {v["name"] for v in (await (await c.get("/api/voices", headers=H)).json())["voices"]}
        assert "Sara" not in names
        merges = await (await c.get("/api/voices/Hina/merges", headers=H)).json()
        assert merges[0]["id"] == mid and merges[0]["name"] == "Sara" and merges[0]["still"] >= 1
        u = await (await c.post(f"/api/merges/{mid}/undo", headers=H, json={})).json()
        assert u["name"] == "Sara" and u["into"] == "Hina" and u["speakers"] == merges[0]["still"]
        after = {v["name"]: v for v in (await (await c.get("/api/voices", headers=H)).json())["voices"]}
        assert after["Sara"]["files"] == before["Sara"]["files"] and after["Sara"]["speakers"] == before["Sara"]["speakers"]
        assert after["Hina"]["files"] == before["Hina"]["files"] and after["Hina"]["speakers"] == before["Hina"]["speakers"]
        again = await c.post(f"/api/merges/{mid}/undo", headers=H, json={})
        assert again.status == 400
        assert await (await c.get("/api/voices/Hina/merges", headers=H)).json() == []
    run_web(settings(), go)
