"""The Rust AI client (rust/reads/src/llm.rs) against the Python one (pytts/llm.py), both talking to the test
suite's fake server in its several moods: streamed text, thinking first (reasoning pieces, an inline
<think> block), one JSON piece instead of a stream, fields it refuses, a 429 first, Anthropic's API.

    python3.11 -I rust/tools/llm_parity.py
"""
import json
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
sys.path.insert(0, os.path.join(ROOT, "tests"))
from fake_llm import FakeLLM  # noqa: E402
from pytts.llm import Client  # noqa: E402

TOOLS = [{"type": "function", "function": {"name": "search_transcripts", "description": "search",
                                           "parameters": {"type": "object", "properties": {}}}}]


def python(url, provider):
    c = Client(provider, url, "fake-1", "k", "2024-10-21", 30.0, 0.2, 500, "auto")
    out = []
    pieces = []
    for msgs, tools, stream in ([{"role": "user", "content": "Reply with the single word ready"}], None, True), \
                               ([{"role": "user", "content": "When is the launch in Lahore?"}], TOOLS, False):
        try:
            r = c.chat(msgs, tools, pieces.append if stream else None, what="test")
            out.append({"content": r.content, "streamed": "".join(pieces) if stream else "",
                        "calls": [{"name": x["name"], "arguments": x["arguments"]} for x in r.tool_calls],
                        "finish": r.finish})
        except Exception as e:
            out.append({"error": str(e)})
    try:
        out.append(c.models())
    except Exception as e:
        out.append({"error": str(e)})
    return out


def rust(url, provider):
    env = dict(os.environ, FAKE_LLM=f"{url},{provider}")
    p = subprocess.run(["cargo", "test", "--release", "--lib", "against_the_fake_server", "--", "--ignored",
                        "--nocapture"], cwd=os.path.join(ROOT, "rust/reads"), env=env, capture_output=True, text=True)
    lines = [l for l in p.stdout.splitlines() if l.startswith(("{", "["))]
    return [json.loads(l) for l in lines] or [p.stdout[-1500:] + p.stderr[-1500:]]


bad = 0
for name, kw, provider in [("plain", {}, "custom"), ("thinks", {"think": True}, "custom"),
                           ("inline think", {"think": "inline"}, "custom"), ("no stream", {"no_stream": True}, "custom"),
                           ("refuses temperature", {"reject": ("temperature",)}, "custom"),
                           ("busy first", {"fail": [(429, 1)]}, "custom"), ("anthropic", {"anthropic": True}, "anthropic")]:
    results = []
    for side in (python, rust):
        fake = FakeLLM(**kw)
        url = fake.url if provider != "anthropic" else fake.url
        try:
            results.append(side(url, provider))
        finally:
            fake.close()
    same = results[0] == results[1]
    bad += not same
    print(f"{name}: {'same' if same else 'DIFFERENT'}")
    if not same:
        print("  python:", results[0])
        print("  rust:  ", results[1])
sys.exit(1 if bad else 0)
