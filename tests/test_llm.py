"""The chat client against servers that behave like real ones: thinking models, fields a server
refuses, servers that don't stream, tool calls in fragments, an Ollama server's own context size."""

import os
import subprocess
from types import SimpleNamespace

import pytest

from conftest import PROJECT, PY
from fake_llm import FakeLLM
from pytts import llm as L
from pytts.ai import CHARS_PER_TOKEN, TOOLS, Agent, Runner


@pytest.fixture
def fake():
    servers = []

    def make(**kw):
        servers.append(FakeLLM(**kw))
        return servers[-1]
    yield make
    for f in servers:
        f.close()


def client(f, provider="custom", **kw):
    return L.Client(provider, f.url, "fake-1", **kw)


def ask(c, text="Reply with the single word: ready", **kw):
    return c.chat([{"role": "user", "content": text}], **kw)


def test_addresses_and_defaults():
    assert L.normalize_url("ollama", "https://ai.example.com") == "https://ai.example.com/v1"
    assert L.normalize_url("ollama", "ai.example.com/") == "https://ai.example.com/v1"
    assert L.normalize_url("lmstudio", "localhost:1234") == "http://localhost:1234/v1"
    assert L.normalize_url("custom", "http://10.0.0.5:8000/api/v1") == "http://10.0.0.5:8000/api/v1"
    azure = "https://r.openai.azure.com/openai/deployments/d"
    assert L.normalize_url("azure", azure) == azure
    assert L.Client("ollama", "x.example.com", "m").base_url == "https://x.example.com/v1"
    assert L.Client("ollama", "", "m").effort() == "none"  # local: no thinking unless asked
    assert L.Client("lmstudio", "", "m", reasoning="high").effort() == "high"
    assert L.Client("openai", "", "m").effort() is None  # the provider's own default
    assert L.Client("openai", "", "m", reasoning="off").effort() == "none"
    assert L.Client("openai", "", "m").token_field == "max_completion_tokens"
    assert L.Client("ollama", "", "m").token_field == "max_tokens"
    assert L.strip_think("<think>hmm</think>\n\nready") == "ready"
    assert L.strip_think("<think>never finished") == "" and L.strip_think("plain") == "plain"


def test_thinking_models(fake):
    f = fake(think=True)
    c = client(f, "ollama")
    assert ask(c).content == "ready" and f.requests[-1]["body"]["reasoning_effort"] == "none"
    c = client(f, "ollama", reasoning="high")
    shown = []
    assert ask(c, on_text=shown.append).content == "ready" and "".join(shown) == "ready"
    with pytest.raises(L.LLMError, match="tokens thinking"):
        ask(c, max_tokens=5)
    c = client(fake(think="inline"), "custom", reasoning="high")
    shown = []
    r = ask(c, "hello there", on_text=shown.append)
    assert r.content == "ANSWER to: hello there" and "".join(shown) == r.content  # the <think> block never shows


def test_learns_what_a_server_refuses(fake):
    f = fake(reject={"temperature", "reasoning_effort"})
    c = client(f, "custom", reasoning="low")
    assert ask(c).content == "ready" and c.dropped == {"temperature", "reasoning_effort"}
    n = len(f.requests)
    assert ask(c).content == "ready" and len(f.requests) == n + 1  # learned once, for the client's life
    f = fake(reject={"max_tokens"})
    c = client(f, "custom")
    assert ask(c).content == "ready" and c.token_field == "max_completion_tokens"
    assert "max_completion_tokens" in f.requests[-1]["body"] and "max_tokens" not in f.requests[-1]["body"]
    f = fake(no_tools=True)  # a refusal it can't fix is still an error (the agent falls back to JSON)
    with pytest.raises(L.LLMError) as e:
        client(f).chat([{"role": "user", "content": "x"}], TOOLS)
    assert e.value.tools_unsupported


def test_streams_and_one_piece_replies(fake):
    f = fake()
    r = client(f).chat([{"role": "user", "content": "When was the party card?"}], TOOLS)
    assert r.tool_calls == [{"id": "call_search_transcripts", "name": "search_transcripts",
                             "arguments": {"query": "party"}}] and r.finish == "tool_calls"
    assert f.requests[-1]["body"]["stream"] is True  # always: long replies never trip the read timeout
    shown = []
    r = ask(client(fake(no_stream=True)), "hello", on_text=shown.append)
    assert r.content == "ANSWER to: hello" and shown == [r.content]


def test_ollama_context_size(fake, tmp_path):
    f = fake(num_ctx=4096)
    c = client(f, "ollama")
    assert c.server_context() == 4096 and c.context_tokens(32000) == 4096 and c.context_tokens(2000) == 2000
    assert client(fake(), "ollama").server_context() is None
    assert client(f, "custom").server_context() is None  # only an Ollama server is asked
    cfg = SimpleNamespace(ai_context_tokens=32000, ai_output_language="English")
    assert Runner(client(f, "ollama"), cfg).budget == int(4096 * CHARS_PER_TOKEN * 0.55)
    # the agent's conversation shrinks its oldest tool results to fit
    agent = Agent(None, client(fake(num_ctx=1000), "ollama"), cfg)
    msgs = ([{"role": "system", "content": "s"}, {"role": "user", "content": "q"}]
            + [{"role": "tool", "tool_call_id": str(i), "content": "x" * 2000} for i in range(5)]
            + [{"role": "assistant", "content": ""}, {"role": "user", "content": "go"}])
    agent._fit(msgs)
    assert all(m["content"].endswith("you have seen this result)") for m in msgs if m["role"] == "tool")
    assert sum(len(m["content"]) for m in msgs) < 4000
    env = {k: v for k, v in os.environ.items() if not k.startswith("PYTTS_")}
    env.update(PYTTS_HOME=str(tmp_path), PYTTS_NO_INSTALL="1", PYTHONPATH=str(PROJECT), PYTTS_AI_PROVIDER="ollama",
               PYTTS_AI_BASE_URL=f.url.rsplit("/v1", 1)[0], PYTTS_AI_MODEL="fake-1")
    r = subprocess.run([PY, "-m", "pytts", "ai", "status"], env=env, capture_output=True, text=True, timeout=60)
    assert r.returncode == 0, r.stderr
    assert "context: 4096 tokens (the server runs it with 4096; ai_context_tokens is 32000)" in r.stdout
    assert "thinking: none" in r.stdout and f"{f.url}" in r.stdout


def test_short_recording_is_one_call(fake):
    from pytts.ai import Recording, get_workflow
    f = fake()
    cfg = SimpleNamespace(ai_context_tokens=32000, ai_output_language="English")
    rec = Recording(1, "Launch planning", "2024-03-02", "00:05:52", "roman-urdu", "Hina, Ali",
                    ["[00:00:00] Hina: Tariq sahab aaj shaam ko khana jaldi khayenge", "[00:00:04] Ali: theek hai hina"])
    events = []
    res = Runner(client(f), cfg, events.append).run(get_workflow("summary"), rec)
    assert res["calls"] == 1 and len([r for r in f.requests if r["path"].endswith("/chat/completions")]) == 1
    sent = f.requests[-1]["body"]["messages"][-1]["content"]
    assert "here is its transcript" in sent and "theek hai hina" in sent
    res = Runner(client(f), cfg).run(get_workflow("english"), rec)  # a map that is the output itself still runs
    assert res["calls"] == 1 and "Translate these transcript lines" in f.requests[-1]["body"]["messages"][-1]["content"]
