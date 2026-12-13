"""A stand-in chat-completions server (OpenAI shape, plus Anthropic's /messages) for the AI tests.

Plain requests get a deterministic reply that says what it was asked to do (part notes, a merge, a
chat answer); requests with tools play a small agent script: search for a word from the question,
read the first file it finds, then answer citing it. `no_tools=True` answers tool requests with
400 "tools are not supported" (the JSON fallback then takes over: replies are JSON objects).

Streamed replies come the way real servers send them: text in small pieces, tool calls as an id
and name first and their arguments in fragments. Like an Ollama server it can also think first
(`think=True`: "reasoning" pieces, unless reasoning_effort is "none"; "inline": a <think> block in
the text), refuse fields it doesn't take (`reject`), answer stream requests in one JSON piece
(`no_stream`), and say the context it runs a model with (`num_ctx`, from /api/show)."""

import json
import hashlib
import re as _re
import re
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class FakeLLM:
    def __init__(self, no_tools: bool = False, anthropic: bool = False, think=False, reject=(),
                 no_stream: bool = False, num_ctx: int = 0, fail=(), drop: int = 0, slow: float = 0.0):
        self.no_tools, self.anthropic = no_tools, anthropic
        self.think, self.reject, self.no_stream, self.num_ctx = think, set(reject), no_stream, num_ctx
        # trouble, for the gate's tests: the next chat requests answered with these statuses ((code, retry-after)
        # or code), `drop` streamed replies cut off after their first pieces, `slow` seconds between pieces
        self.fail, self.drop, self.slow = list(fail), drop, slow
        self.busy = 0        # chat requests being answered now
        self.most_busy = 0   # ... the most at once
        self.requests = []
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), self.handler())
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}/v1"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self) -> None:
        self.server.shutdown()

    # ------------------------------------------------------------------ replies
    def reply(self, body):
        msgs = body.get("messages", [])
        text = "\n".join(_content(m) for m in msgs if m.get("role") in ("user", "system"))
        last = _content(msgs[-1]) if msgs else ""
        if body.get("tools") is not None or "Tools (reply with ONE JSON object" in text:
            return self.agent(msgs, json_mode=body.get("tools") is None)
        if "build a knowledge graph" in text:  # the graph's refinement: names in the lines, and two that aren't
            lines = re.findall(r"^\[(\d+)\] ([^:]+): (.*)$", last, re.M)
            ents, rels = [], []
            for idx, who, said in lines:
                for w in re.findall(r"\b[A-Z][a-z]{2,}\b", said):
                    if w not in [e["name"] for e in ents]:
                        ents.append({"name": w, "type": "Location" if w == "Lahore" else "Person",
                                     "description": f"{w}, as the lines say", "quotes": [w]})
                    rels.append({"source": who, "target": w, "type": "talks about", "quote": said[:30], "stated": True})
            ents.append({"name": "Atlantis", "type": "Location", "quotes": ["the lost city"]})
            rels.append({"source": "Atlantis", "target": "Lahore", "type": "is near", "quote": "nowhere said", "stated": False})
            return {"content": json.dumps({"entities": ents, "relations": rels})}
        if "You write a short profile of one person or thing" in text:  # cites a line that's there and one that isn't
            return {"content": "Lahore is a city the team talks about [1]. It has a fort [99].\n\n## Plans\nA trip [1][2]."}
        if "and list its claims" in text:  # claims: one per line (its first words), and one that isn't said
            lines = re.findall(r"^\[(\d+)\] ([^:]+): (.*)$", last, re.M)
            claims = [{"subject": who, "object": (re.findall(r"\b[A-Z][a-z]{2,}\b", said) or [""])[0], "type": "fact",
                       "claim": f"{who} said: {said[:40]}", "status": "suspected" if "?" in said else "true",
                       "quote": said[:25], "line": int(idx)} for idx, who, said in lines]
            claims.append({"subject": "Atlantis", "object": "", "type": "fact", "claim": "Atlantis is real",
                           "status": "true", "quote": "never said anywhere", "line": 0})
            return {"content": json.dumps({"claims": claims})}
        if "You describe a group in a knowledge graph" in text:
            return {"content": "A group about launch plans."}
        if "You answer from summaries of groups" in text:
            return {"content": "Overall: launch plans and a party."}
        if "Write up to two short follow-up questions" in text:
            return {"content": "Who is Khan?\nWhat is happening in Lahore?"}
        if "You answer questions about an archive of recorded conversations" in text:
            return {"content": "Sara is in Lahore [S1]; the launch is planned [S2]. Also [S99]."}
        if "You correct mistakes that automatic speech recognition made" in text:
            import json as _json
            lines = [x for x in _json.loads(last) if not x.get("context")]
            fixed = [{"i": x["i"], "text": x["text"].replace("khayenge", "khaayenge").replace("anday", "anday,")
                      .replace("anday", "anday")} for x in lines]  # a few real fixes, the rest unchanged
            return {"content": "```json\n" + _json.dumps({"lines": fixed}) + "\n```"}
        if "Write a report in Markdown" in last:
            ids = re.findall(r"#(\d+)", last)
            return {"content": f"# Report\n\n**Summary**\nFound in [#{ids[0] if ids else 1} @ 00:00:04].\n\n**Sources**\n- #{ids[0] if ids else 1}"}
        m = re.search(r"[Pp]art (\d+) of (\d+)", last)
        if "Merge" in last or "Combine" in last or "Below are notes" in last or "Below are results" in last:
            return {"content": f"MERGED({last.count('Part ')} parts)"}
        if m:
            return {"content": f"NOTES part {m.group(1)}/{m.group(2)} [00:00:01]"}
        if "Reply with the single word" in last:
            return {"content": "ready"}
        return {"content": f"ANSWER to: {last[:60]}"}

    def agent(self, msgs, json_mode=False):
        tool_results = [m for m in msgs if m.get("role") == "tool" or str(_content(m)).startswith("Result of ")]
        question = next((_content(m) for m in reversed(msgs) if m.get("role") == "user"
                         and not str(_content(m)).startswith("Result of ")), "")
        if "You have used all" in question or "Write your final answer now" in question:
            return self.final(msgs, json_mode)
        if not tool_results:
            words = sorted(re.findall(r"[A-Za-z]{4,}", question), key=len, reverse=True)
            word = words[0] if words else "party"  # the longest word: the topic, not "when"/"they"
            return self.call("search_transcripts", {"query": word.lower()}, json_mode)
        if len(tool_results) == 1:
            ids = re.findall(r"#(\d+)", _content(tool_results[0]))
            return self.call("read_transcript", {"file_id": int(ids[0]) if ids else 1}, json_mode)
        return self.final(msgs, json_mode)

    def final(self, msgs, json_mode):
        ids = re.findall(r"#(\d+)", " ".join(_content(m) for m in msgs if m.get("role") in ("tool", "user")))
        answer = f"It came up in [#{ids[0] if ids else 1} @ 00:00:04]."
        return {"content": json.dumps({"answer": answer}) if json_mode else answer}

    @staticmethod
    def call(name, args, json_mode):
        if json_mode:
            return {"content": "Let me look. " + json.dumps({"tool": name, "args": args})}
        return {"content": "", "tool_calls": [{"id": f"call_{name}", "type": "function",
                                               "function": {"name": name, "arguments": json.dumps(args)}}]}

    # ------------------------------------------------------------------ http
    def handler(self):
        fake = self

        class H(BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def send(self, code, doc):
                data = json.dumps(doc).encode()
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                if self.path.endswith("/models"):
                    self.send(200, {"data": [{"id": "fake-1"}, {"id": "fake-2"}]})
                elif self.path == "/api/ps":
                    self.send(200, {"models": []})
                else:
                    self.send(404, {"error": {"message": "nope"}})

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
                fake.requests.append({"path": self.path, "body": body, "headers": dict(self.headers)})
                if self.path == "/api/show":
                    return self.send(200, {"parameters": f"num_ctx                        {fake.num_ctx}"
                                           if fake.num_ctx else "temperature 1"})
                if self.path.endswith("/messages"):
                    return self.anthropic(body)
                if self.path.endswith("/embeddings"):
                    return self.send(200, {"data": [{"index": i, "embedding": fake_embedding(t)}
                                                    for i, t in enumerate(body.get("input") or [])],
                                           "model": body.get("model")})
                for name in sorted(fake.reject):
                    if name in body:
                        hint = " Use 'max_completion_tokens' instead." if name == "max_tokens" else ""
                        return self.send(400, {"error": {"message": f"Unsupported parameter: '{name}' is not "
                                                                    f"supported with this model.{hint}"}})
                if body.get("tools") and fake.no_tools:
                    return self.send(400, {"error": {"message": "tools are not supported by this model"}})
                if fake.fail and not self.path.endswith("/embeddings"):
                    code, after = (fake.fail.pop(0), None) if isinstance(fake.fail[0], int) else fake.fail.pop(0)
                    data = json.dumps({"error": {"message": "slow down" if code == 429 else "overloaded"}}).encode()
                    self.send_response(code)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(data)))
                    if after is not None:
                        self.send_header("Retry-After", str(after))
                    self.end_headers()
                    self.wfile.write(data)
                    return
                fake.busy += 1
                fake.most_busy = max(fake.most_busy, fake.busy)
                try:
                    return self.answer(body)
                except (BrokenPipeError, ConnectionResetError):
                    pass  # the client gave up on this answer
                finally:
                    fake.busy -= 1

            def answer(self, body):
                r = fake.reply(body)
                thinking = fake.think and body.get("reasoning_effort") != "none"
                limit = body.get("max_tokens") or body.get("max_completion_tokens") or 1000
                if thinking and fake.think == "inline":
                    r = {**r, "content": "<think>Hmm, what do they want?</think>\n\n" + r["content"]}
                if body.get("stream") and not fake.no_stream:
                    self.send_response(200)
                    self.send_header("Content-Type", "text/event-stream")
                    self.end_headers()

                    def put(delta, finish=None):
                        ev = {"model": "fake-1", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}
                        self.wfile.write(f"data: {json.dumps(ev)}\n\n".encode())
                    if thinking and fake.think is True:
                        for piece in ("Let me ", "think ", "about ", "this."):
                            put({"reasoning": piece})
                        if limit <= 5:  # it used every token thinking
                            put({}, "length")
                            self.wfile.write(b"data: [DONE]\n\n")
                            return
                    text = r["content"]
                    cut = fake.drop > 0
                    if cut:
                        fake.drop -= 1
                    import time as _time
                    for n, i in enumerate(range(0, len(text), 7)):
                        if fake.slow:
                            _time.sleep(fake.slow)
                        put({"content": text[i:i + 7]})
                        if cut and n == 1:  # the connection goes, mid-answer
                            self.wfile.flush()
                            self.close_connection = True
                            return
                    for n, c in enumerate(r.get("tool_calls") or []):
                        args = c["function"]["arguments"]
                        put({"tool_calls": [{"index": n, "id": c["id"], "type": "function",
                                             "function": {"name": c["function"]["name"], "arguments": ""}}]})
                        for i in range(0, len(args), 5):
                            put({"tool_calls": [{"index": n, "function": {"arguments": args[i:i + 5]}}]})
                    put({}, "tool_calls" if r.get("tool_calls") else "stop")
                    self.wfile.write(b"data: [DONE]\n\n")
                    return
                msg = {"role": "assistant", "content": r["content"]}
                if r.get("tool_calls"):
                    msg["tool_calls"] = r["tool_calls"]
                self.send(200, {"model": "fake-1", "choices": [{"message": msg, "finish_reason": "stop"}],
                                "usage": {"total_tokens": 10}})

            def anthropic(self, body):
                msgs = []
                if body.get("system"):
                    msgs.append({"role": "system", "content": body["system"]})
                for m in body["messages"]:
                    for b in m["content"]:
                        if b["type"] == "text":
                            msgs.append({"role": m["role"], "content": b["text"]})
                        elif b["type"] == "tool_result":
                            msgs.append({"role": "tool", "content": b["content"]})
                        elif b["type"] == "tool_use":
                            msgs.append({"role": "assistant", "content": ""})
                r = fake.reply({"messages": msgs, "tools": body.get("tools")})
                content = [{"type": "text", "text": r["content"]}] if r["content"] else []
                for c in r.get("tool_calls") or []:
                    content.append({"type": "tool_use", "id": c["id"], "name": c["function"]["name"],
                                    "input": json.loads(c["function"]["arguments"])})
                self.send(200, {"model": body.get("model"), "content": content,
                                "stop_reason": "tool_use" if r.get("tool_calls") else "end_turn"})
        return H


def _content(m):
    c = m.get("content")
    if isinstance(c, list):
        return " ".join(x.get("text", "") for x in c if isinstance(x, dict))
    return c or ""


def fake_embedding(text: str, dim: int = 64):
    """Words hashed into a small vector: texts sharing words point the same way."""
    v = [0.0] * dim
    for w in _re.findall(r"[a-z]+", text.lower()):
        h = int(hashlib.md5(w.encode()).hexdigest(), 16)
        v[h % dim] += 1.0 if (h >> 8) % 2 else -1.0
    n = sum(x * x for x in v) ** 0.5 or 1.0
    return [x / n for x in v]
