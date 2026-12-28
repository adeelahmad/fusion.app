# Fusion's Python node runner (plan P6b, ADR-038). It runs inside the sandbox, as /code/_fusion_run.py:
# the job comes on stdin, the node's code is /code/main.py, the reply goes to stdout as JSON.
#
# The code either defines run(job) and returns what the node gives, or sets `result` at its top level.
# A dict made only of reply keys (outputs, facts, files, texts, resources, error, retry, cost) is the
# reply itself; anything else is the node's `out` value (or its own outputs, when it names them). print() goes to the node's log, not the reply.
import json
import os
import sys
import traceback

REPLY_KEYS = {"outputs", "facts", "files", "texts", "resources", "error", "retry", "cost"}


def as_reply(result, ports=()):
    if result is None:
        return {}
    # the node names its own outputs: a dict of them, or the one value when there is one
    if ports and not (isinstance(result, dict) and result and set(result) <= REPLY_KEYS and not set(result) <= set(ports)):
        if isinstance(result, dict) and result and set(result) <= set(ports):
            return {"outputs": result}
        if len(ports) == 1:
            return {"outputs": {ports[0]: result}}
        return {"error": "return a dict of the node's outputs: " + ", ".join(ports)}
    if isinstance(result, dict) and result and set(result) <= REPLY_KEYS:
        return result
    return {"outputs": {"out": result}}


def main():
    reply_to = sys.stdout
    sys.stdout = sys.stderr
    raw = sys.stdin.read()
    job = json.loads(raw) if raw.strip() else {}
    for extra in ("/packages", "/code"):
        if os.path.isdir(extra) and extra not in sys.path:
            sys.path.insert(0, extra)
    if os.path.isdir("/work"):
        os.chdir("/work")
    ns = {"__name__": "__fusion__", "__file__": "/code/main.py", "job": job}
    params = job.get("params") or {}
    ports = [p["name"] for p in params.get("outputs") or [] if isinstance(p, dict) and p.get("name")]
    code = 0
    try:
        with open("/code/main.py", encoding="utf-8") as f:
            source = f.read()
        exec(compile(source, "main.py", "exec"), ns)
        run = ns.get("run")
        result = run(job) if callable(run) else ns.get("result")
        reply = as_reply(result, ports)
    except SystemExit as e:
        if e.code in (None, 0):
            reply = as_reply(ns.get("result"), ports)
        else:
            reply = {"error": "the code stopped with exit(%r)" % (e.code,)}
            code = 1
    except BaseException as e:  # noqa: BLE001 (any error becomes the node's error)
        traceback.print_exc()
        reply = {"error": "%s: %s" % (type(e).__name__, e)}
        code = 1
    try:
        text = json.dumps(reply, default=str)
    except (TypeError, ValueError) as e:
        text = json.dumps({"error": "the result isn't JSON: %s" % e})
        code = 1
    reply_to.write(text)
    reply_to.flush()
    sys.exit(code)


main()
