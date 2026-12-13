"""Chat-completion clients, standard library only: any OpenAI-compatible endpoint (OpenAI, Azure OpenAI,
Ollama, LM Studio, llama.cpp's server, vLLM, OpenRouter, Groq, ...) and Anthropic's Messages API.
Messages and tools use the OpenAI shapes throughout; the Anthropic adapter converts. Requests go
through urllib with the same certificates as pytts's downloads (macOS Keychain via truststore),
retry on rate limits and server errors, and stream every reply (server-sent events), so a slow local
server's long answer never trips the read timeout: it only measures pauses between pieces. Every chat and
embeddings call goes through the gate (llmgate): how many at once and a minute, their turn, and trying again
with a growing wait when the server is busy, rate-limiting, unreachable or too slow (ai_call_timeout)."""

import http.client
import json
import os
import re
import socket
import time
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass, field
from typing import Any, Callable, Dict, List, Optional

PRESETS: Dict[str, Dict[str, Any]] = {
    "openai": {"base_url": "https://api.openai.com/v1", "key_env": ("OPENAI_API_KEY",)},
    "azure": {"base_url": "", "key_env": ("AZURE_OPENAI_API_KEY",)},  # https://<res>.openai.azure.com/openai/deployments/<dep>
    "anthropic": {"base_url": "https://api.anthropic.com/v1", "key_env": ("ANTHROPIC_API_KEY",)},
    "openrouter": {"base_url": "https://openrouter.ai/api/v1", "key_env": ("OPENROUTER_API_KEY",)},
    "ollama": {"base_url": "http://localhost:11434/v1", "key_env": ()},
    "lmstudio": {"base_url": "http://localhost:1234/v1", "key_env": ()},
    "custom": {"base_url": "", "key_env": ()},
}
LOCAL = ("ollama", "lmstudio")  # models on your own machine / server
ANTHROPIC_VERSION = "2023-06-01"
Message = Dict[str, Any]
THINK = re.compile(r"^\s*<think>.*?(?:</think>\s*|$)", re.S)  # a model that thinks inline, before its answer


class LLMError(RuntimeError):
    """retryable: trying again can mend it (busy, rate-limited, unreachable, cut off, too slow);
    retry_after: how long the server asked to be left (seconds)."""

    def __init__(self, message: str, status: int = 0, tools_unsupported: bool = False, retryable: bool = False,
                 retry_after: Optional[float] = None):
        super().__init__(message)
        self.status = status
        self.tools_unsupported = tools_unsupported
        self.retryable = retryable
        self.retry_after = retry_after


RETRY_STATUS = (408, 409, 425, 429, 500, 502, 503, 504, 520, 522, 524, 529)  # busy, rate-limited, gateway trouble
TRANSIENT = (urllib.error.URLError, socket.timeout, TimeoutError, ConnectionError, http.client.IncompleteRead,
             http.client.RemoteDisconnected)


def retry_after(value: Optional[str]) -> Optional[float]:
    """A Retry-After header: seconds, or an HTTP date."""
    if not value:
        return None
    try:
        return max(0.0, float(value))
    except ValueError:
        pass
    try:
        from email.utils import parsedate_to_datetime
        return max(0.0, parsedate_to_datetime(value).timestamp() - time.time())
    except (TypeError, ValueError, OverflowError):
        return None


@dataclass
class Reply:
    content: str = ""
    tool_calls: List[Dict[str, Any]] = field(default_factory=list)  # [{id, name, arguments: dict}]
    usage: Dict[str, Any] = field(default_factory=dict)
    model: str = ""
    finish: str = ""

    def message(self) -> Message:
        """This reply as an assistant message (OpenAI shape), to continue the conversation."""
        msg: Message = {"role": "assistant", "content": self.content or ""}
        if self.tool_calls:
            msg["tool_calls"] = [{"id": c["id"], "type": "function",
                                  "function": {"name": c["name"], "arguments": json.dumps(c["arguments"])}}
                                 for c in self.tool_calls]
        return msg


def api_key(provider: str, configured: str = "") -> str:
    if configured:
        return configured
    for env in ("PYTTS_AI_API_KEY", *PRESETS.get(provider, {}).get("key_env", ())):
        if os.environ.get(env):
            return os.environ[env]
    return ""


class Client:
    def __init__(self, provider: str = "openai", base_url: str = "", model: str = "", key: str = "",
                 api_version: str = "2024-10-21", timeout: float = 180.0, temperature: float = 0.2,
                 max_tokens: int = 2000, reasoning: str = "auto"):
        self.provider = (provider or "openai").lower()
        if self.provider not in PRESETS:
            raise LLMError(f"unknown ai_provider {provider!r}: {', '.join(PRESETS)}")
        self.base_url = normalize_url(self.provider, base_url or PRESETS[self.provider]["base_url"])
        self.model, self.key = model, api_key(self.provider, key)
        self.api_version, self.timeout = api_version, timeout
        self.temperature, self.max_tokens = temperature, max_tokens
        self.reasoning = (reasoning or "auto").strip().lower()
        # what this server turned out not to take (learned from its errors, kept for the client's life)
        self.dropped: set = set()
        self.token_field = "max_completion_tokens" if self.provider in ("openai", "azure") else "max_tokens"
        self._context: Optional[int] = None
        self._context_checked = False

    @classmethod
    def from_settings(cls, cfg: Any) -> "Client":
        from .llmgate import GATE
        GATE.configure(cfg)  # (the limits and retries as they're set now)
        return cls(cfg.ai_provider, cfg.ai_base_url, cfg.ai_model, cfg.ai_api_key, cfg.ai_api_version,
                   cfg.ai_timeout, cfg.ai_temperature, cfg.ai_max_tokens, getattr(cfg, "ai_reasoning", "auto"))

    def effort(self) -> Optional[str]:
        """reasoning_effort to send: thinking off for local models unless asked for (a small model thinking
        on a modest server takes minutes per reply); the provider's own default elsewhere."""
        r = self.reasoning
        if r in ("off", "false", "no", "0", "none"):
            r = "none"
        elif r in ("", "auto"):
            r = "none" if self.provider in LOCAL else ""
        return r or None

    # ------------------------------------------------------------------ state
    def problem(self) -> str:
        """Why this client can't be used yet ('' when it can)."""
        if not self.base_url:
            return ("ai_base_url isn't set (Azure: https://<resource>.openai.azure.com/openai/deployments/<deployment>)"
                    if self.provider == "azure" else "ai_base_url isn't set")
        if not self.model and self.provider != "azure":
            return "ai_model isn't set (pytts ai models lists what the provider offers)"
        if not self.key and self.provider in ("openai", "azure", "anthropic", "openrouter"):
            env = " or ".join(("PYTTS_AI_API_KEY",) + tuple(PRESETS[self.provider]["key_env"]))
            return f"no API key: set {env}, or ai_api_key (the web UI's settings keep it in secrets.yml)"
        return ""

    def describe(self) -> str:
        return f"{self.model or ('(deployment)' if self.provider == 'azure' else '(no model)')} via {self.provider} at {self.base_url}"

    def server_context(self) -> Optional[int]:
        """The context window an Ollama server runs this model with (its num_ctx), when it says so: prompts
        beyond it are cut by the server without an error, so chunking must fit inside it."""
        if self._context_checked:
            return self._context
        self._context_checked = True
        if self.provider != "ollama" or not self.model:
            return None
        root = re.sub(r"/v1/?$", "", self.base_url)
        try:
            doc = self._json(f"{root}/api/show", {"model": self.model})
            for line in (doc.get("parameters") or "").splitlines():
                key, _, value = line.strip().partition(" ")
                if key == "num_ctx" and value.strip().isdigit():
                    self._context = int(value.strip())
                    return self._context
            for m in self._json(f"{root}/api/ps").get("models") or []:
                if self.model in (m.get("name"), m.get("model")) and m.get("context_length"):
                    self._context = int(m["context_length"])
                    return self._context
        except Exception:
            pass
        return None

    def context_tokens(self, configured: int) -> int:
        """The context to plan for: ai_context_tokens, or less when the server runs the model smaller."""
        server = self.server_context()
        return min(configured, server) if server else configured

    def _json(self, url: str, body: Optional[Dict[str, Any]] = None) -> Dict[str, Any]:
        """A quick side request (no retries), e.g. an Ollama server's own API next to /v1."""
        req = urllib.request.Request(url, data=json.dumps(body).encode() if body is not None else None,
                                     headers=self._headers(), method="POST" if body is not None else "GET")
        ctx = None
        if url.startswith("https:"):
            from .provision import ssl_context
            ctx = ssl_context()
        with urllib.request.urlopen(req, timeout=min(self.timeout, 20), context=ctx) as r:
            return json.loads(r.read().decode("utf-8", "replace") or "{}")

    # ------------------------------------------------------------------ http
    def _headers(self) -> Dict[str, str]:
        h = {"Content-Type": "application/json", "User-Agent": "pytts"}
        if self.provider == "anthropic":
            h.update({"x-api-key": self.key, "anthropic-version": ANTHROPIC_VERSION})
        elif self.provider == "azure":
            h["api-key"] = self.key
        elif self.key:
            h["Authorization"] = f"Bearer {self.key}"
        if self.provider == "openrouter":
            h.update({"HTTP-Referer": "https://github.com/pytts", "X-Title": "pytts"})
        return h

    def _url(self, path: str) -> str:
        url = f"{self.base_url}/{path.lstrip('/')}"
        if self.provider == "azure" and "/openai/v1" not in self.base_url:
            url += ("&" if "?" in url else "?") + "api-version=" + urllib.parse.quote(self.api_version)
        return url

    def _open(self, req: urllib.request.Request):
        ctx = None
        if req.full_url.startswith("https:"):
            from .provision import ssl_context
            ctx = ssl_context()
        return urllib.request.urlopen(req, timeout=self.timeout, context=ctx)

    def _request(self, path: str, body: Optional[Dict[str, Any]] = None, stream: bool = False):
        """One request. Trouble trying again can mend raises a retryable LLMError (the gate tries again)."""
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(self._url(path), data=data, headers=self._headers(),
                                     method="POST" if body is not None else "GET")
        try:
            return self._open(req)
        except urllib.error.HTTPError as e:
            text = e.read().decode("utf-8", "replace")[:2000]
            if e.code in RETRY_STATUS:
                what = "is rate-limiting" if e.code == 429 else "is busy" if e.code in (503, 529) else "had trouble"
                raise LLMError(f"{self.provider} {what} ({e.code}): {_short(text, 160)}", e.code, retryable=True,
                               retry_after=retry_after(e.headers.get("Retry-After"))) from None
            low = text.lower()
            no_tools = e.code in (400, 404, 422) and "tool" in low and any(
                w in low for w in ("support", "not allowed", "unknown", "invalid", "unrecognized", "does not"))
            raise LLMError(f"{self.provider} answered {e.code}: {_short(text)}", e.code, no_tools) from None
        except TRANSIENT as e:
            reason = getattr(e, "reason", e)
            import ssl
            settled = isinstance(reason, ssl.SSLCertVerificationError)  # (trying again won't mend a certificate)
            raise LLMError(f"can't reach {self.base_url}: {reason or type(e).__name__}", retryable=not settled) from None

    def _deadline(self) -> Optional[float]:
        from .llmgate import GATE
        return time.monotonic() + GATE.call_timeout if GATE.call_timeout else None

    def _past(self, deadline: Optional[float]) -> None:
        if deadline is not None and time.monotonic() > deadline:
            from .llmgate import GATE
            raise LLMError(f"no complete answer in {GATE.call_timeout:.0f} s (ai_call_timeout): given up",
                           retryable=True)

    # ------------------------------------------------------------------ api
    def models(self) -> List[str]:
        if self.provider == "azure":
            return [self.base_url.rstrip("/").rsplit("/", 1)[-1]]
        with self._request("models") as r:
            doc = json.loads(r.read().decode("utf-8", "replace") or "{}")
        items = doc.get("data") or doc.get("models") or []
        return sorted({(m.get("id") or m.get("name")) for m in items if isinstance(m, dict) and (m.get("id") or m.get("name"))})

    def embed(self, texts: List[str], model: str) -> List[List[float]]:
        """Vectors for texts from the provider's embeddings endpoint (OpenAI-style: OpenAI, Ollama, LM Studio,
        OpenRouter, most custom servers)."""
        if self.provider == "anthropic":
            raise LLMError("Anthropic has no embeddings API: set embed_provider to fastembed")
        from .llmgate import GATE

        def once(_t: Any) -> Dict[str, Any]:
            try:
                with self._request("embeddings", {"model": model, "input": list(texts)}) as r:
                    return json.loads(r.read().decode("utf-8", "replace") or "{}")
            except TRANSIENT as e:
                raise LLMError(f"{self.provider}: the embeddings were cut off ({type(e).__name__})", retryable=True) from None
        doc = GATE.run(once, what=f"embeddings of {len(texts)} passage{'s' * (len(texts) != 1)}", kind="embed")
        data = sorted(doc.get("data") or [], key=lambda d: d.get("index", 0))
        vecs = [d.get("embedding") for d in data]
        if len(vecs) != len(texts) or not all(isinstance(v, list) and v for v in vecs):
            raise LLMError(f"{self.provider} gave no embeddings for {model} (is it an embedding model?)")
        return vecs

    def chat(self, messages: List[Message], tools: Optional[List[Dict[str, Any]]] = None,
             on_text: Optional[Callable[[str], None]] = None, max_tokens: Optional[int] = None,
             temperature: Optional[float] = None, what: str = "") -> Reply:
        """One completion, through the gate (its turn; tried again when trying again can mend it). tools:
        OpenAI function specs. on_text: each piece of the answer's text as it arrives (with tools too: what a
        model writes besides its tool calls); tried again after some of it came, the job hears "restart"."""
        problem = self.problem()
        if problem:
            raise LLMError(problem)
        from .llmgate import CALLER, GATE
        came = {"text": False}

        def shown(piece: str) -> None:
            came["text"] = True
            on_text(piece)  # type: ignore[misc]

        def again() -> None:
            caller = CALLER.get()
            if came["text"] and caller is not None and caller.note is not None:
                caller.note({"type": "restart"})  # what was shown of the answer goes: it's written again
            came["text"] = False

        def once(_t: Any) -> Reply:
            deadline = self._deadline()
            try:
                return self._chat_once(messages, tools, shown if on_text else None, max_tokens, temperature, deadline)
            except TRANSIENT as e:  # the connection dropped in the middle of the answer
                raise LLMError(f"{self.provider}: the answer was cut off ({type(e).__name__}: {e})", retryable=True) from None
        return GATE.run(once, what=what, kind="chat", on_retry=again)

    def _chat_once(self, messages: List[Message], tools: Optional[List[Dict[str, Any]]], on_text: Any,
                   max_tokens: Optional[int], temperature: Optional[float], deadline: Optional[float]) -> Reply:
        if self.provider == "anthropic":
            return self._anthropic(messages, tools, on_text if not tools else None, max_tokens, temperature, deadline)
        body: Dict[str, Any] = {"messages": messages, self.token_field: max_tokens or self.max_tokens,
                                "temperature": self.temperature if temperature is None else temperature,
                                "stream": True}
        if self.model:
            body["model"] = self.model
        effort = self.effort()
        if effort:
            body["reasoning_effort"] = effort
        if tools:
            body["tools"] = tools
            body["tool_choice"] = "auto"
        for _ in range(4):
            sent = {k: v for k, v in body.items() if k not in self.dropped}
            try:
                return self._complete(sent, on_text, max_tokens or self.max_tokens, deadline)
            except LLMError as e:
                if not self._adapt(e, body):
                    raise
        raise LLMError(f"{self.provider} kept refusing the request")

    def _adapt(self, e: "LLMError", body: Dict[str, Any]) -> bool:
        """Learn from a 400 what this server doesn't take (an OpenAI reasoning model's fixed temperature,
        max_tokens renamed, a server without reasoning_effort or streaming) and say whether to retry."""
        if e.status not in (400, 404, 422):
            return False
        text = str(e).lower()
        if "max_tokens" in text and "max_completion_tokens" in text and "max_tokens" in body:
            body["max_completion_tokens"] = body.pop("max_tokens")
            self.token_field = "max_completion_tokens"
            return True
        if "max_completion_tokens" in text and "max_completion_tokens" in body and "max_tokens" not in body:
            body["max_tokens"] = body.pop("max_completion_tokens")
            self.token_field = "max_tokens"
            return True
        for name in ("reasoning_effort", "temperature", "stream", "tool_choice"):
            if name in body and name not in self.dropped and re.search(r"\b" + name.replace("_", "[_ ]") + r"\b", text):
                self.dropped.add(name)
                return True
        return False

    def _complete(self, body: Dict[str, Any], on_text, max_tokens: int, deadline: Optional[float] = None) -> Reply:
        with self._request("chat/completions", body) as r:
            if "event-stream" in (r.headers.get("Content-Type") or "").lower():
                reply, thought = self._read_stream(r, on_text, deadline)
            else:  # a server that answers in one piece (no streaming)
                doc = json.loads(r.read().decode("utf-8", "replace") or "{}")
                reply, thought = self._read_doc(doc)
                if on_text and reply.content:
                    on_text(reply.content)
        if not reply.content and not reply.tool_calls and thought and reply.finish == "length":
            raise LLMError(f"the model used all {max_tokens} tokens thinking and wrote no answer: set "
                           "ai_reasoning: none, or raise ai_max_tokens")
        return reply

    def _read_doc(self, doc: Dict[str, Any]):
        if doc.get("error"):
            raise LLMError(f"{self.provider}: {_short(json.dumps(doc['error']))}")
        choice = (doc.get("choices") or [{}])[0]
        msg = choice.get("message") or {}
        calls = []
        for c in msg.get("tool_calls") or []:
            fn = c.get("function") or {}
            calls.append({"id": c.get("id") or f"call_{len(calls)}", "name": fn.get("name", ""),
                          "arguments": _args(fn.get("arguments"))})
        raw = _text(msg.get("content"))
        thought = msg.get("reasoning") or msg.get("reasoning_content") or ("<think>" in raw[:20] and raw) or ""
        return (Reply(strip_think(raw), calls, doc.get("usage") or {}, doc.get("model") or self.model,
                      choice.get("finish_reason") or ""), thought)

    def _read_stream(self, r, on_text, deadline: Optional[float] = None):
        parts: List[str] = []
        thought: List[str] = []
        calls: Dict[int, Dict[str, Any]] = {}
        finish, model, usage = "", self.model, {}
        shown = ThinkFilter(on_text)
        done = False
        for raw in r:
            self._past(deadline)
            line = raw.decode("utf-8", "replace").strip()
            if not line.startswith("data:"):
                continue
            data = line[5:].strip()
            if data == "[DONE]":
                done = True
                break
            try:
                ev = json.loads(data)
            except ValueError:
                continue
            if ev.get("error"):
                err = json.dumps(ev["error"])
                busy = any(w in err.lower() for w in ("overloaded", "rate limit", "rate_limit", "timeout", "unavailable"))
                raise LLMError(f"{self.provider}: {_short(err)}", retryable=busy)
            model = ev.get("model") or model
            usage = ev.get("usage") or usage
            for ch in ev.get("choices") or []:
                d = ch.get("delta") or ch.get("message") or {}
                piece = _text(d.get("content"))
                if piece:
                    parts.append(piece)
                    shown.feed(piece)
                if d.get("reasoning") or d.get("reasoning_content"):
                    thought.append(d.get("reasoning") or d.get("reasoning_content"))
                for tc in d.get("tool_calls") or []:
                    slot = calls.setdefault(tc.get("index", len(calls)), {"id": "", "name": "", "args": []})
                    slot["id"] = tc.get("id") or slot["id"]
                    fn = tc.get("function") or {}
                    slot["name"] = fn.get("name") or slot["name"]
                    arg = fn.get("arguments")
                    if isinstance(arg, dict):
                        slot["args"] = [json.dumps(arg)]
                    elif arg:
                        slot["args"].append(arg)
                finish = ch.get("finish_reason") or finish
        if not done and not finish:  # the stream ended before the answer did: the connection went
            raise LLMError(f"{self.provider}: the answer was cut off (the stream ended early)", retryable=True)
        shown.flush()
        raw_text = "".join(parts)
        if raw_text.lstrip().startswith("<think>"):
            thought.append(raw_text)
        tool_calls = [{"id": c["id"] or f"call_{i}", "name": c["name"], "arguments": _args("".join(c["args"]))}
                      for i, c in sorted(calls.items())]
        return Reply(strip_think(raw_text), tool_calls, usage, model, finish), "".join(thought)

    def _anthropic(self, messages: List[Message], tools, on_text, max_tokens, temperature,
                   deadline: Optional[float] = None) -> Reply:
        system, conv = _to_anthropic(messages)
        body: Dict[str, Any] = {"model": self.model, "max_tokens": max_tokens or self.max_tokens, "messages": conv,
                                "temperature": self.temperature if temperature is None else temperature}
        if system:
            body["system"] = system
        if tools:
            body["tools"] = [{"name": t["function"]["name"], "description": t["function"].get("description", ""),
                              "input_schema": t["function"].get("parameters") or {"type": "object", "properties": {}}}
                             for t in tools]
        if on_text:
            body["stream"] = True
            parts: List[str] = []
            stop = ""
            with self._request("messages", body) as r:
                for raw in r:
                    self._past(deadline)
                    line = raw.decode("utf-8", "replace").strip()
                    if not line.startswith("data:"):
                        continue
                    try:
                        ev = json.loads(line[5:].strip())
                    except ValueError:
                        continue
                    if ev.get("type") == "content_block_delta" and (ev.get("delta") or {}).get("type") == "text_delta":
                        parts.append(ev["delta"]["text"])
                        on_text(ev["delta"]["text"])
                    elif ev.get("type") == "message_delta":
                        stop = (ev.get("delta") or {}).get("stop_reason") or stop
                    elif ev.get("type") == "error":
                        err = ev.get("error") or {}
                        raise LLMError(f"anthropic: {_short(json.dumps(err))}",
                                       retryable=(err.get("type") if isinstance(err, dict) else "") in
                                       ("overloaded_error", "rate_limit_error", "api_error"))
            return Reply("".join(parts), [], {}, self.model, stop)
        with self._request("messages", body) as r:
            doc = json.loads(r.read().decode("utf-8", "replace") or "{}")
        text, calls = [], []
        for block in doc.get("content") or []:
            if block.get("type") == "text":
                text.append(block.get("text", ""))
            elif block.get("type") == "tool_use":
                calls.append({"id": block.get("id"), "name": block.get("name"), "arguments": block.get("input") or {}})
        return Reply("".join(text), calls, doc.get("usage") or {}, doc.get("model") or self.model,
                     doc.get("stop_reason") or "")


# --------------------------------------------------------------------------- #
# helpers
# --------------------------------------------------------------------------- #
def normalize_url(provider: str, url: str) -> str:
    """A bare server address gets the API path the provider serves: https://ai.example.com -> .../v1."""
    url = (url or "").strip().rstrip("/")
    if url and "://" not in url:
        url = ("http://" if re.match(r"^(localhost|127\.|\[::1\]|0\.0\.0\.0)", url) else "https://") + url
    if url and provider != "azure" and urllib.parse.urlsplit(url).path in ("", "/"):
        url += "/v1"
    return url


def strip_think(text: str) -> str:
    """The answer without a leading <think>...</think> (all of it is thinking if the block never closed)."""
    if not text.lstrip().startswith("<think>"):
        return text
    return THINK.sub("", text, count=1).strip() if "</think>" in text else ""


class ThinkFilter:
    """Passes streamed text on, holding back a leading <think>...</think> block."""

    def __init__(self, out: Optional[Callable[[str], None]]):
        self.out, self.buf, self.state = out, "", "start"

    def _emit(self, text: str) -> None:
        if text and self.out:
            self.out(text)

    def feed(self, piece: str) -> None:
        if self.state == "pass":
            self._emit(piece)
            return
        if self.state == "lead":  # just after </think>: skip the blank lines before the answer
            piece = piece.lstrip()
            if piece:
                self.state = "pass"
                self._emit(piece)
            return
        self.buf += piece
        if self.state == "start":
            head = self.buf.lstrip()
            if not head or (len(head) < 7 and "<think>".startswith(head)):
                return  # could still turn into <think>
            if not head.startswith("<think>"):
                self.state, text, self.buf = "pass", self.buf, ""
                self._emit(text)
                return
            self.state = "inside"
        end = self.buf.find("</think>")
        if end >= 0:
            rest = self.buf[end + len("</think>"):].lstrip()
            self.state, self.buf = ("pass" if rest else "lead"), ""
            self._emit(rest)

    def flush(self) -> None:
        if self.state == "start":
            self._emit(self.buf)
        self.buf = ""


def _short(text: str, n: int = 300) -> str:
    text = " ".join(str(text).split())
    try:
        doc = json.loads(text)
        err = doc.get("error", doc) if isinstance(doc, dict) else doc
        text = err.get("message", text) if isinstance(err, dict) else str(err)
    except (ValueError, AttributeError):
        pass
    return text[:n]


def _text(content: Any) -> str:
    if isinstance(content, list):  # some servers return content parts
        return "".join(p.get("text", "") for p in content if isinstance(p, dict))
    return content or ""


def _args(raw: Any) -> Dict[str, Any]:
    if isinstance(raw, dict):
        return raw
    try:
        v = json.loads(raw or "{}")
        return v if isinstance(v, dict) else {"value": v}
    except ValueError:
        return {"_raw": raw}


def _to_anthropic(messages: List[Message]):
    """OpenAI-shaped messages -> (system text, Anthropic messages) with tool_use / tool_result blocks."""
    system = "\n\n".join(m["content"] for m in messages if m["role"] == "system" and m.get("content"))
    out: List[Dict[str, Any]] = []

    def push(role: str, blocks: List[Dict[str, Any]]) -> None:
        if out and out[-1]["role"] == role:
            out[-1]["content"].extend(blocks)
        else:
            out.append({"role": role, "content": blocks})
    for m in messages:
        role = m["role"]
        if role == "system":
            continue
        if role == "tool":
            push("user", [{"type": "tool_result", "tool_use_id": m.get("tool_call_id"), "content": m.get("content") or ""}])
            continue
        blocks: List[Dict[str, Any]] = []
        if m.get("content"):
            blocks.append({"type": "text", "text": m["content"]})
        for c in m.get("tool_calls") or []:
            fn = c.get("function") or {}
            blocks.append({"type": "tool_use", "id": c.get("id"), "name": fn.get("name"), "input": _args(fn.get("arguments"))})
        if blocks:
            push("assistant" if role == "assistant" else "user", blocks)
    return system, out


def estimate_tokens(text: str) -> int:
    """Rough token count (no tokenizer): ~3.5 characters per token for Roman Urdu / English."""
    return int(len(text) / 3.5) + 1
