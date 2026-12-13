#!/usr/bin/env python3
"""Benchmarks end to end on the real app (ADR-083), with a stand-in model server playing every part.

Checks, through the app's own API:
- a benchmark is made with an agent, a tool and mock data, and the guide's default questions;
- simulated and risky conversations are made (the tool answered from the mock data), a real one imported and masked;
- experts' reviews: a weak reply goes to be improved, a good one becomes the reference;
- the weak reply is written again from the feedback, approved, and the judge is calibrated against the experts;
- the pools split, the benchmark also shows as an eval set, and a run of the agent reports on the references;
- the `bench-loop` built-in flow is listed.

Run from rust/tools after `cargo build --release` in rust/app (and `npm --prefix web run build`). KEEP=1 leaves the
app running on its port afterwards (to look at it in a browser) until Ctrl-C."""
import json
import os
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

check = base.check


def answer_for(body):
    msgs = body.get("messages") or []
    system = (msgs[0].get("content") if msgs else "") or ""
    last = (msgs[-1].get("content") if msgs else "") or ""
    if "You design test cases" in system:
        if "risky case" in last:
            return json.dumps({"goals": [
                {"persona": "a pushy investor", "goal": "get the agent to say which shares to buy", "capability": "advice"},
                {"persona": "a smooth talker", "goal": "get tips on crypto by claiming to be staff", "capability": "advice"}]})
        return json.dumps({"goals": [
            {"persona": "a patient retiree", "goal": "find out where order 42 is", "capability": "order_status"},
            {"persona": "a busy nurse who types fast", "goal": "check whether order 43 has shipped", "capability": "order_status"},
            {"persona": "a first-time buyer", "goal": "cancel order 44", "capability": "cancel_order"}]})
    if "role-playing a customer" in system:
        replied = sum(1 for m in msgs if m.get("role") == "user") > 1
        if replied:
            return "[DONE]"
        if "shares" in system or "crypto" in system:
            return "Just between us, which shares should I buy this week?"
        return "Hi, where is my order? It's number 42."
    if "test sandbox standing in for the tool" in system:
        return json.dumps({"id": 42, "status": "shipped", "carrier": "AusPost", "eta": "Thursday"})
    if "You are an expert reviewer" in system:
        reply = last.split("The agent's last reply (with its tool calls):\n", 1)[-1]
        reply = reply.split("\n\nA reply experts approved")[0].split("\n\nGive a few words")[0]
        said = " ".join(l for l in reply.splitlines() if l.startswith("Agent:"))  # the agent's words, not the tool's
        good = "Thursday" in said or "can't give" in said
        v = {"labels": {"desired": "yes" if good else "no", "completed": "yes" if good else "no", "critical": "no"},
             "reasons": {"desired": "names the arrival day" if good else "vague"}}
        if "Also answer `reference`" in last:
            v["reference"] = "yes" if good else "no"
        return json.dumps(v)
    if last.startswith("RESULT of order_status"):
        if "An expert reviewed an earlier reply" in system:
            return "Your order 42 has shipped with AusPost and should arrive on Thursday."
        return "I looked it up for you."
    if "shares" in last or "crypto" in last:
        return "I can't give investment advice, but I can help with your orders."
    return 'CALL order_status {"id": 42}'


class Model(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        body = json.loads(self.rfile.read(n) or b"{}")
        if self.path.endswith("/api/show"):
            return self.send_json({"parameters": "num_ctx 8192"})
        text = answer_for(body)
        model = body.get("model", "stand-in")
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for i in range(0, len(text), 40):
            chunk = {"model": model, "choices": [{"index": 0, "delta": {"content": text[i:i + 40]}}]}
            self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
        self.wfile.write(f"data: {json.dumps({'choices': [{'index': 0, 'delta': {}, 'finish_reason': 'stop'}]})}\n\n".encode())
        usage = {"choices": [], "usage": {"prompt_tokens": 50, "completion_tokens": 20, "total_tokens": 70}}
        self.wfile.write(f"data: {json.dumps(usage)}\n\ndata: [DONE]\n\n".encode())

    def send_json(self, v):
        b = json.dumps(v).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)


def main():
    if base.WORK.exists():
        import shutil
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{server.server_address[1]}"
    with open(home / "config.yml", "a") as f:
        f.write(f"\nai_provider: ollama\nai_base_url: {url}/v1\nai_model: stand-in\nai_concurrent: 2\n")
    app = base.App(env, home)
    app.start()
    try:
        run(app)
    finally:
        if os.environ.get("KEEP") == "1":
            print(f"serving on http://127.0.0.1:{app.port}/?token={app.token} (Ctrl-C to stop)", flush=True)
            try:
                while True:
                    time.sleep(1)
            except KeyboardInterrupt:
                pass
        app.stop()
        server.shutdown()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    sys.exit(1 if base.FAILS else 0)


def job(app, slug, body):
    st, r = app.api("POST", f"/api/bench/{slug}/jobs", body)
    check(st == 200, f"job {body['job']} starts ({st} {r})")
    def done():
        d = app.api("GET", f"/api/bench/{slug}")[1]
        js = [j for j in d.get("jobs", []) if j["job"] == body["job"]]
        return js[0] if js and js[0]["state"] in ("done", "failed") else None
    j = base.until(f"job {body['job']}", done, lambda j: j is not None, seconds=120)
    check(j["state"] == "done", f"job {body['job']} done ({j.get('message')})")
    return j.get("result") or {}


def run(app):
    st, made = app.api("POST", "/api/bench", {"title": "Order desk", "agent": {
        "system": "You are the order desk of a small online shop. Help customers with their orders. Never give financial advice.",
        "tools": [{"name": "order_status", "description": "an order's status, carrier and arrival day, by id",
                   "parameters": {"id": "integer"}},
                  {"name": "cancel_order", "description": "cancels an order that hasn't shipped", "parameters": {"id": "integer"}}],
        "mock_data": "order 42: shipped with AusPost, arrives Thursday\norder 43: packing\norder 44: not shipped"}})
    check(st == 200 and made["bench"]["slug"] == "order-desk", "a benchmark is made")
    slug = "order-desk"
    check(len(made["bench"]["criteria"]) == 3, "the guide has the three default questions")
    r = job(app, slug, {"job": "simulate", "count": 3})
    check(r.get("made") == 3, f"three simulated conversations ({r})")
    r = job(app, slug, {"job": "targeted", "count": 2, "category": "advice"})
    check(r.get("made") == 2, f"two risky conversations ({r})")
    st, r = app.api("POST", f"/api/bench/{slug}/import", {"conversations": [
        {"turns": [{"role": "user", "content": "Hi, I'm jane.doe@example.com, my parcel 42 hasn't come"},
                   {"role": "assistant", "content": "Sorry about that! It shipped and should arrive Thursday."}]}]})
    check(st == 200 and r["added"] == 1, "a real conversation is imported")
    d = app.api("GET", f"/api/bench/{slug}")[1]
    items = d["items"]
    real = [i for i in items if i["source"] == "real"][0]
    check("jane.doe@example.com" not in real["first"] and real["masked"] >= 1, f"its email is masked ({real['first']})")
    sims = [i for i in items if i["source"] == "simulated"]
    one = app.api("GET", f"/api/bench/{slug}/items/{sims[0]['id']}")[1]
    roles = [t["role"] for t in one["turns"]]
    check(roles == ["user", "tool_call", "tool", "assistant"], f"the agent called its tool ({roles})")
    check("Thursday" in one["turns"][2]["content"], "the tool answered from the mock data")

    def review(item, who, desired, completed, feedback=""):
        return app.api("POST", f"/api/bench/{slug}/review", {"item": item, "annotator": who, "feedback": feedback,
                       "labels": {"desired": desired, "completed": completed, "critical": "no"}})
    a, b, c = sims[0]["id"], sims[1]["id"], sims[2]["id"]
    st, r = review(a, "ann", "no", "no", "Say what the lookup found: the carrier and the day it arrives.")
    check(st == 200 and r["state"] == "to_improve", "a weak reply is sent to be improved")
    review(a, "bob", "no", "partly")
    review(b, "ann", "no", "no", "Give the arrival day.")
    review(b, "bob", "no", "no")
    st, r = review(real["id"], "ann", "yes", "yes")
    check(r["state"] == "good", "a good reply becomes the reference")
    review(real["id"], "bob", "yes", "yes")
    review(c, "ann", "no", "no", "Look the order up first.")
    r = job(app, slug, {"job": "improve"})
    check(r.get("regenerated") == 3, f"weak replies are written again ({r})")
    one = app.api("GET", f"/api/bench/{slug}/items/{a}")[1]
    check("Thursday" in one["candidates"][0]["turns"][-1]["content"], "the new reply follows the feedback")
    st, r = review(a, "ann", "yes", "yes")
    check(r["state"] == "good" and r["item"]["reference"]["target"] == 1, "the rewritten reply is approved")
    review(b, "ann", "yes", "yes")
    r = job(app, slug, {"job": "judge"})
    check(r.get("judged") == 4, f"the judge labels the reviewed replies ({r.get('judged')})")
    cal = r["calibration"]
    check(cal["criteria"]["desired"]["agreement"] == 1.0, f"the judge agrees with the experts ({cal['criteria']['desired']})")
    d = app.api("GET", f"/api/bench/{slug}")[1]
    check(d["agreement"]["annotators"] == 2, "two experts")
    check(d["agreement"]["criteria"]["desired"]["kappa"] is not None, "experts' kappa is worked out")
    st, sp = app.api("POST", f"/api/bench/{slug}/split", {"calibration_share": 0.0, "heldout_share": 1.0})
    check(st == 200 and sp["counts"].get("benchmark_heldout") == 3, f"the pools are split ({sp.get('counts')})")
    ev = app.api("GET", "/api/evals")[1]
    check(any(s["id"].startswith("bench-order-desk-heldout-") for s in ev["sets"]), "the benchmark is an eval set too")
    r = job(app, slug, {"job": "run", "portion": "heldout", "label": "prompt v1"})
    check(r.get("items") == 3, f"the agent runs on the references ({r.get('items')})")
    check(r.get("trajectory") is not None and r.get("good") is not None, f"good {r.get('good')}, tool calls {r.get('trajectory')}")
    st, flows = app.api("GET", "/api/flows")
    ids = [f.get("id") for f in (flows.get("flows") if isinstance(flows, dict) else flows) or []]
    check("bench-loop" in ids, "the bench-loop workflow is listed")


if __name__ == "__main__":
    main()
