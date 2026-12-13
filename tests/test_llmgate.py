"""The gate every AI call goes through: how many at once and a minute, their turn (someone waiting first),
trying again with a growing wait when trying again can mend it (as long as the server asks; without end when
set), failing at once when it can't, cancelled while waiting, cut short from the System page, held by a pause;
and the client through it against a server that's busy, rate-limiting, cut off or too slow."""

import contextvars
import threading
import time
from types import SimpleNamespace

import pytest

from conftest import PROJECT  # noqa: F401  (sys.path)
from fake_llm import FakeLLM
from pytts import llm as L
from pytts.llmgate import CALLER, GATE, Caller, Gate
from test_web import demo  # noqa: F401  (fixture)


def limits(**kw):
    d = dict(ai_concurrent=1, ai_per_minute=0, ai_retries=5, ai_retry_forever=False, ai_backoff_max=0.05,
             ai_call_timeout=900)
    d.update(kw)
    return SimpleNamespace(**d)


def call_in_thread(g, fn, caller=None, out=None, key=None):
    def go():
        if caller is not None:
            CALLER.set(caller)
        try:
            out[key] = g.run(fn)
        except Exception as e:
            out[key] = e
    t = threading.Thread(target=go)
    t.start()
    return t


def test_one_at_a_time_in_turn_someone_waiting_first():
    g = Gate()
    g.configure(limits(ai_concurrent=1))
    order, out = [], {}

    def work(name, secs):
        def fn(t):
            order.append(name)
            time.sleep(secs)
            return name
        return fn
    first = call_in_thread(g, work("first", 0.4), Caller(priority="normal"), out, "first")
    time.sleep(0.1)
    ts = [call_in_thread(g, work("indexing", 0.05), Caller(priority="background"), out, "indexing"),
          call_in_thread(g, work("summary", 0.05), Caller(priority="normal"), out, "summary")]
    time.sleep(0.1)
    ts.append(call_in_thread(g, work("chat", 0.05), Caller(priority="interactive"), out, "chat"))
    time.sleep(0.1)
    v = g.view()
    assert len(v["running"]) == 1 and [w["what"] for w in v["waiting"]][0] == "an answer"
    assert [w["priority"] for w in v["waiting"]] == ["someone's waiting", "started from a page", "in the background"]
    for t in [first, *ts]:
        t.join(5)
    assert order == ["first", "chat", "summary", "indexing"]
    assert g.view()["done"] == 4


def test_at_once_and_a_minute():
    g = Gate()
    g.configure(limits(ai_concurrent=2))
    busy, most, lock, out = [0], [0], threading.Lock(), {}

    def fn(t):
        with lock:
            busy[0] += 1
            most[0] = max(most[0], busy[0])
        time.sleep(0.2)
        with lock:
            busy[0] -= 1
    ts = [call_in_thread(g, fn, None, out, i) for i in range(5)]
    for t in ts:
        t.join(5)
    assert most[0] == 2
    g.configure(limits(ai_concurrent=0, ai_per_minute=2))
    now = time.monotonic()
    g.starts.clear()
    g.starts.extend([now - 59.6, now - 59.5])  # two started this last minute: the next waits for one to age out
    t0 = time.monotonic()
    g.run(lambda t: None)
    assert 0.3 < time.monotonic() - t0 < 2.0


def test_tried_again_with_growing_waits_or_not_at_all():
    g = Gate()
    g.configure(limits(ai_retries=3, ai_backoff_max=0.05))
    n = {"calls": 0}

    def flaky(t):
        n["calls"] += 1
        if n["calls"] < 3:
            raise L.LLMError("busy (503)", 503, retryable=True)
        return "ok"
    assert g.run(flaky) == "ok" and n["calls"] == 3 and g.view()["retried"] == 2

    def refused(t):
        n["calls"] += 1
        raise L.LLMError("answered 401: bad key", 401)
    n["calls"] = 0
    with pytest.raises(L.LLMError, match="401"):
        g.run(refused)
    assert n["calls"] == 1  # it can't succeed: no trying again

    def down(t):
        n["calls"] += 1
        raise L.LLMError("can't reach the server", retryable=True)
    n["calls"] = 0
    with pytest.raises(L.LLMError, match="gave up after 4 tries"):
        g.run(down)
    assert n["calls"] == 4

    g.configure(limits(ai_retries=0, ai_retry_forever=True, ai_backoff_max=0.01))
    n["calls"] = 0

    def stubborn(t):
        n["calls"] += 1
        if n["calls"] < 12:
            raise L.LLMError("rate-limiting (429)", 429, retryable=True)
        return "through"
    assert g.run(stubborn) == "through" and n["calls"] == 12  # without end, until it goes through

    g.configure(limits(ai_backoff_max=0.01))
    n["calls"] = 0

    def asks(t):
        n["calls"] += 1
        if n["calls"] == 1:
            raise L.LLMError("rate-limiting (429)", 429, retryable=True, retry_after=0.4)
        return "ok"
    t0 = time.monotonic()
    assert g.run(asks) == "ok" and time.monotonic() - t0 >= 0.35  # as long as the server asked


def test_cancelled_cut_short_and_paused():
    g = Gate()
    g.configure(limits(ai_concurrent=1, ai_backoff_max=30))
    out = {}
    hold = threading.Event()
    blocker = call_in_thread(g, lambda t: hold.wait(5), None, out, "blocker")
    time.sleep(0.1)
    c = Caller(priority="normal")
    waiting = call_in_thread(g, lambda t: "never", c, out, "waiting")
    time.sleep(0.2)
    c.cancelled.set()  # its job was cancelled: it stops waiting its turn
    waiting.join(3)
    assert isinstance(out["waiting"], L.LLMError) and "cancelled" in str(out["waiting"])
    hold.set()
    blocker.join(3)

    n = {"calls": 0}

    def once_busy(t):
        n["calls"] += 1
        if n["calls"] == 1:
            raise L.LLMError("busy", 503, retryable=True, retry_after=30)
        return "ok"
    t = call_in_thread(g, once_busy, None, out, "retry")
    time.sleep(0.3)
    v = g.view()
    assert v["retrying"] and v["retrying"][0]["next_try"] > time.time() + 20
    assert g.try_now() == 1  # from the System page: don't wait the 30 s
    t.join(3)
    assert out["retry"] == "ok"

    g.pause(True)  # this node paused: only calls someone's waiting on go
    t1 = call_in_thread(g, lambda t: "summary", Caller(priority="normal"), out, "summary")
    t2 = call_in_thread(g, lambda t: "chat", Caller(priority="interactive"), out, "chat")
    t2.join(3)
    time.sleep(0.3)
    assert out.get("chat") == "chat" and "summary" not in out
    g.pause(False)
    t1.join(3)
    assert out["summary"] == "summary"
    sid = None
    g.pause(True)
    t3 = call_in_thread(g, lambda t: "x", None, out, "x")
    time.sleep(0.2)
    sid = g.view()["waiting"][0]["id"]
    assert g.cancel(sid) and not g.cancel(99999)
    t3.join(3)
    assert isinstance(out["x"], L.LLMError)
    g.pause(False)


@pytest.fixture
def gate():
    GATE.configure(limits(ai_concurrent=2, ai_retries=4, ai_backoff_max=0.05))
    yield GATE
    GATE.configure(SimpleNamespace())  # the defaults again


def test_the_client_through_the_gate(gate):
    f = FakeLLM(fail=[(429, 0), 503])
    try:
        c = L.Client("custom", f.url, "fake-1")
        r = c.chat([{"role": "user", "content": "Reply with the single word: ready"}])
        assert r.content == "ready" and gate.view()["retried"] >= 2
        assert "slow down" in gate.view()["recent"][0]["error"] or gate.view()["recent"][0]["tries"] == 3

        # cut off mid-answer: tried again, and the job hears the shown text is to go
        f.drop = 1
        events, text = [], []
        CALLER.set(Caller(what="a test", note=events.append))
        r = c.chat([{"role": "user", "content": "Say something long enough to cut off in the middle"}],
                   on_text=text.append)
        assert r.content.startswith("ANSWER to:") and {"type": "restart"} in events
        assert any(e["type"] == "ai.retry" for e in events)

        # no complete answer in time: given up, and tried again; then given up for good
        gate.configure(limits(ai_concurrent=2, ai_retries=1, ai_backoff_max=0.01, ai_call_timeout=0.2))
        f.slow = 0.1
        with pytest.raises(L.LLMError, match="no complete answer in 0 s.*gave up after 2 tries"):
            c.chat([{"role": "user", "content": "Something that takes a while to answer, piece by piece"}])
        f.slow = 0

        # four at once through a gate of two
        gate.configure(limits(ai_concurrent=2))
        end = time.monotonic() + 10
        while f.busy and time.monotonic() < end:  # (the answer given up on above is still being written)
            time.sleep(0.05)
        f.slow, f.most_busy = 0.05, 0
        ts = [threading.Thread(target=lambda: c.chat([{"role": "user", "content": "A reply, slowly"}])) for _ in range(4)]
        [t.start() for t in ts]
        [t.join(10) for t in ts]
        assert f.most_busy == 2
    finally:
        f.close()
        CALLER.set(None)


def test_a_job_hears_the_waits_and_system_shows_the_calls(demo):
    """A summary meeting a busy server: its job says so and goes on; a summary cut off mid-answer starts its
    text again; the System page shows the AI calls and their limits, and they're settings."""
    import asyncio
    from test_web import run_web, settings, sse
    f = FakeLLM(fail=[(503, 0)])
    try:
        cfg = settings(ai_provider="custom", ai_base_url=f.url, ai_model="fake-1", ai_backoff_max=0.05)

        async def go(c, H):
            job = (await (await c.post("/api/ai/run", headers=H, json={"file_id": 1, "workflow": "summary"})).json())["job"]
            evs = await sse(c, H, job)
            assert evs[-1]["job"]["status"] == "done", evs[-1]
            assert any(e["type"] == "ai.retry" and e["try"] == 2 for e in evs)
            f.drop = 1
            job = (await (await c.post("/api/ai/run", headers=H, json={"file_id": 1, "workflow": "summary"})).json())["job"]
            evs = await sse(c, H, job)
            assert evs[-1]["job"]["status"] == "done"
            j = await (await c.get(f"/api/jobs/{job}", headers=H)).json()
            kinds = [e["type"] for e in j["events"]]
            assert "restart" in kinds and kinds.index("restart") < len(kinds) - 1
            texts = [e for e in j["events"] if e["type"] == "text"]
            assert len(texts) == 1 and not texts[0]["text"].startswith(texts[0]["text"][:20] * 2)  # written once
            ov = await (await c.get("/api/system", headers=H)).json()
            ai = ov["ai"]
            assert ai["concurrent"] == 2 and ai["done"] >= 2 and ai["retried"] >= 2 and ai["provider"] == "custom"
            assert "ai_concurrent" in ov["settings"]["ai"] and "ai_retry_forever" in ov["settings"]["ai"]
            r = await c.post("/api/system/ai/cancel", headers=H, json={"id": 12345})
            assert r.status == 404
            r = await c.post("/api/system/ai/now", headers=H)
            assert r.status == 200 and (await r.json())["tried"] == 0
        run_web(cfg, go)
    finally:
        f.close()
        GATE.configure(SimpleNamespace())


def test_a_connection_test_answers_at_once(demo):
    """Settings > AI > Test, and pytts ai test: no trying again for a minute when the server isn't there."""
    import socket
    from test_web import run_web, settings
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()  # nothing listens there
    cfg = settings(ai_provider="custom", ai_base_url=f"http://127.0.0.1:{port}/v1", ai_model="fake-1",
                   ai_retry_forever=True)

    async def go(c, H):
        t0 = time.monotonic()
        r = await c.post("/api/ai/test", headers=H)
        assert r.status == 502 and "can't reach" in (await r.json())["error"]
        assert time.monotonic() - t0 < 5
    try:
        run_web(cfg, go)
    finally:
        GATE.configure(SimpleNamespace())
