# What the Python node's code gets with `import fusion` (ADR-161). It runs inside the sandbox, as /code/fusion.py.
# The sandbox has no sockets: a call is handed to Fusion as a file and Fusion makes it, to the sites the node names.
import json as _json
import os as _os
import time as _time

_calls = 0


class CallError(Exception):
    """A call that got no answer: a site the node doesn't name, or one that didn't answer."""


class Answer:
    """What a site answered: status, headers, text, content (bytes), json()."""

    def __init__(self, reply):
        import base64

        self.status = reply.get("status", 0)
        self.headers = reply.get("headers") or {}
        self.saved = reply.get("saved")
        if "body_base64" in reply:
            self.content = base64.b64decode(reply["body_base64"])
        else:
            self.content = (reply.get("body") or "").encode("utf-8")

    @property
    def ok(self):
        return 200 <= self.status < 300

    @property
    def text(self):
        return self.content.decode("utf-8", "replace")

    def json(self):
        return _json.loads(self.text)


def http(url, method=None, headers=None, json=None, body=None, body_file=None, save_to=None):
    """One call: fusion.http("https://api.example.org/x", json={...}). Redirects are answered, not followed."""
    global _calls
    if not _os.path.isdir("/net"):
        raise CallError("this node may call no sites: name them under \"Sites it may call\"")
    headers = dict(headers or {})
    ask = {"url": url, "headers": headers}
    if json is not None:
        body = _json.dumps(json)
        headers.setdefault("content-type", "application/json")
    if isinstance(body, (bytes, bytearray)):
        import base64

        ask["body_base64"] = base64.b64encode(bytes(body)).decode("ascii")
    elif body is not None:
        ask["body"] = str(body)
    if body_file:
        ask["body_file"] = body_file
    if save_to:
        ask["save_to"] = save_to
    sends = body is not None or body_file
    ask["method"] = method or ("POST" if sends else "GET")
    _calls += 1
    name = "/net/%d" % _calls
    with open(name + ".tmp", "w", encoding="utf-8") as f:
        f.write(_json.dumps(ask))
    _os.rename(name + ".tmp", name + ".ask")
    wait = 0.002
    while not _os.path.exists(name + ".reply"):
        _time.sleep(wait)
        wait = min(wait * 1.5, 0.1)
    with open(name + ".reply", encoding="utf-8") as f:
        reply = _json.loads(f.read())
    _os.remove(name + ".reply")
    if not reply.get("status"):
        raise CallError(reply.get("error") or "no answer")
    return Answer(reply)
