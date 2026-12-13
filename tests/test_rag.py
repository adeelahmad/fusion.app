"""A collection's semantic index (LanceDB): build it (only what changed), search it, and answer from it."""

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from test_web import ai_cfg, demo, llm, run_web, sse  # noqa: F401  (fixtures)

pytest.importorskip("lancedb")


def test_index_search_and_answer(demo, llm, monkeypatch):
    monkeypatch.setenv("PYTTS_HOME", str(demo / "home"))
    cfg = ai_cfg(llm, embed_provider="ai", embed_model="fake-embed")

    async def go(c, H):
        col = await (await c.post("/api/collections", headers=H, json={"name": "Clients", "ids": [1, 3, 4]})).json()
        cid = col["id"]
        st = await (await c.get(f"/api/collections/{cid}/rag", headers=H)).json()
        assert st["recordings"] == 3 and st["indexed"] == 0 and st["model"] == "ai:custom:fake-embed" and not st["ready"]
        job = (await (await c.post(f"/api/collections/{cid}/rag/build", headers=H, json={})).json())["job"]
        evs = await sse(c, H, job)
        end = evs[-1]["job"]
        assert end["status"] == "done", end
        assert end["result"]["indexed"] == 3 and end["result"]["passages"] >= 3
        assert any(e.get("type") == "progress" for e in evs)
        st = await (await c.get(f"/api/collections/{cid}/rag", headers=H)).json()
        assert st["ready"] and st["passages"] == end["result"]["passages"]
        hits = await (await c.post(f"/api/collections/{cid}/rag/search", headers=H,
                                   json={"q": "party ka card Lahore", "k": 5})).json()
        assert hits and {h["media_id"] for h in hits} <= {1, 3, 4} and hits[0]["text"] and hits[0]["score"] > 0
        assert hits == sorted(hits, key=lambda h: -h["score"])
        # an answer from the index cites the passages it read
        job = (await (await c.post("/api/ai/ask", headers=H, json={"question": "When is the party?", "collection_id": cid,
                                                                    "rag": True})).json())["job"]
        evs = await sse(c, H, job)
        res = evs[-1]["job"]["result"]
        assert res["answer"].startswith("ANSWER to") and res["sources"] and res["passages"]
        assert {s["file_id"] for s in res["sources"]} <= {1, 3, 4}
        assert [e["name"] for e in evs if e["type"] == "tool"] == ["semantic_search"]
        chat = await (await c.get(f"/api/chats/{res['chat_id']}", headers=H)).json()
        assert chat["messages"][-1]["meta"]["rag"]
        # nothing changed: nothing re-indexed; an edit re-indexes that recording only
        job = (await (await c.post(f"/api/collections/{cid}/rag/build", headers=H, json={})).json())["job"]
        res = (await sse(c, H, job))[-1]["job"]["result"]
        assert res["indexed"] == 0 and res["unchanged"] == 3
        r = await c.patch("/api/files/1/segments/0", headers=H, json={"text": "Tariq sahab aaj raat ko khana jaldi khayenge"})
        assert r.status == 200
        st = await (await c.get(f"/api/collections/{cid}/rag", headers=H)).json()
        assert st["stale"] == 1 and not st["ready"]
        job = (await (await c.post(f"/api/collections/{cid}/rag/build", headers=H, json={})).json())["job"]
        res = (await sse(c, H, job))[-1]["job"]["result"]
        assert res["indexed"] == 1 and res["unchanged"] == 2
    run_web(cfg, go)
