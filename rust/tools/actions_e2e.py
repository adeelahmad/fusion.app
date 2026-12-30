"""Doing things by asking, end to end (ADR-154): the real app (rust/app/target/release/fusion) on a copy of the fixture's
home, and a stand-in model that calls the tools a test names. In the Ask chat:

- every named action that only reads is called and answers;
- Ask for everything asks before each step, and a no is kept to; Autopilot does what can be undone and asks before it
  deletes; Allow everything asks nothing: each time what changed (or didn't) is looked up in the app itself;
- keys, budgets, the mode itself and the answers to its own questions stay out of reach in every mode;
- a conversation without `act` can't do any of it;
- with Playwright: the mode is picked in the chat, its question is answered there, and the page it opens is a button.

    python3 rust/tools/actions_e2e.py [--no-browser]

Its work is rust/app/target/actions-e2e (or ACTIONS_E2E_WORK), removed at the end unless KEEP=1. How often a real model
picks the right action is measured by actions_try.py."""
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import flows_e2e as fe  # noqa: E402

sys.path.insert(0, str(fe.ROOT / "tests"))
from fake_llm import FakeLLM, _content  # noqa: E402

fe.WORK = Path(os.environ.get("ACTIONS_E2E_WORK") or fe.ROOT / "rust/app/target/actions-e2e")
check = fe.check


class Scripted(FakeLLM):
    """Calls the tools listed for the question, one by one, then says it's finished."""
    plans = {}

    def agent(self, msgs, json_mode=False):
        asked = next((_content(m) for m in reversed(msgs) if m.get("role") == "user"), "")
        plan = next((p for q, p in self.plans.items() if q in asked), [])
        done = sum(1 for m in msgs if m.get("role") == "tool")
        if done < len(plan):
            name, args = plan[done]
            r = self.call(name, args, json_mode)
            r["tool_calls"][0]["id"] = f"call_{done}"
            return r
        return {"content": "Finished with that."}


def act(_action, **args):
    return "do_action", {"action": _action, "args": args}


class Chat:
    def __init__(self, app, llm):
        self.app, self.llm, self.n = app, llm, 0

    def ask(self, *plan, answer=None, may_act=True, chat=None):
        """Has the model call these; `answer` is given to every question it asks. (the tools' results, what it asked)."""
        self.n += 1
        q = f"Please do job number {self.n:03}"
        self.llm.plans[q] = list(plan)
        body = {"question": q, "act": may_act, "steps": 30, "recordings": True, "web": False, **({"chat_id": chat} if chat else {})}
        status, r = self.app.api("POST", "/api/ask", body)
        if status != 200:
            raise SystemExit(f"not asked: {status} {r}")
        asked, end = [], time.time() + 90
        while time.time() < end:
            for p in self.app.api("GET", "/api/assistant")[1].get("pending", []):
                asked.append(p["args"].get("action") or p["tool"])
                self.app.api("POST", f"/api/assistant/permissions/{p['id']}", {"answer": answer or "no"})
            if self.app.api("GET", f"/api/ask/runs/{r['run']}")[1].get("status") != "running":
                break
            time.sleep(0.05)
        last = [m for m in self.llm.requests if q in json.dumps(m["body"].get("messages", []))]
        msgs = max((m["body"]["messages"] for m in last), key=lambda m: sum(x.get("role") == "tool" for x in m), default=[])
        at = max((i for i, m in enumerate(msgs) if m.get("role") == "user" and q in _content(m)), default=0)
        self.chat = r["chat_id"]
        return [_content(m) for m in msgs[at:] if m.get("role") == "tool"], asked


def mode(app, m):
    return app.api("PUT", "/api/assistant", {"mode": m})[0] == 200


def collections(app):
    """name -> how many recordings are in it."""
    v = app.api("GET", "/api/collections")[1]
    return {c["name"]: c["members"] for c in (v if isinstance(v, list) else v.get("collections", []))}


def names(app):
    return list(collections(app))


def reads(app, chat):
    """Every action that only reads and needs nothing said."""
    tools = app.api("GET", "/api/assistant/tools")[1]["actions"]
    plain = [a["name"] for a in tools if a["risk"] == "read" and not (a.get("needs") or [])]
    mode(app, "everything")
    bad, got = [], 0
    for i in range(0, len(plain), 20):
        part = plain[i:i + 20]
        back, _ = chat.ask(*[act(n) for n in part])
        got += len(back)
        bad += [(n, b[:160]) for n, b in zip(part, back) if re.match(r"(?i)(error|not done|the tool failed|http [45])", b.strip())]
    check(got == len(plain) and len(plain) > 60, f"all {len(plain)} actions that only read were called ({got} answered)")
    check(not bad, f"and none failed ({bad})")


def modes(app, chat):
    check(mode(app, "ask"), "Ask for everything is set")
    back, asked = chat.ask(act("collection_create", name="Garden"), answer="no")
    check(asked == ["collection_create"] and "Garden" not in names(app), f"it asks before a change, and a no is kept to ({asked})")
    back, asked = chat.ask(act("collection_create", name="Garden"), answer="once")
    check(asked == ["collection_create"] and "Garden" in names(app), f"a yes makes the collection ({back})")

    mode(app, "autopilot")
    back, asked = chat.ask(act("collection_create", name="Launch"), act("collection_rename", id="Launch", name="Our launch"))
    check(asked == [] and "Our launch" in names(app), f"Autopilot makes and renames one, by its name, without asking ({asked} {back})")
    back, asked = chat.ask(act("collection_delete", id="Our launch"), answer="no")
    check(asked == ["collection_delete"] and "Our launch" in names(app), f"Autopilot asks before it deletes, and a no is kept to ({asked})")
    back, asked = chat.ask(act("collection_delete", id="Not a name of any"), answer="once")
    check(asked == [], f"what isn't there isn't asked about ({asked} {back})")

    mode(app, "everything")
    back, asked = chat.ask(act("collection_delete", id="Our launch"))
    check(asked == [] and "Our launch" not in names(app), f"Allow everything deletes it without asking ({asked} {back})")
    out = fe.WORK / "drive"
    out.mkdir(exist_ok=True)
    api = ("fusion_api", {"method": "POST", "path": "/api/everything", "body": {"to": str(out), "readable": True}})
    back, asked = chat.ask(act("export_everything", to=str(out), readable=True), api, answer="no")
    check(asked == ["export_everything", "fusion_api"] and not list(out.iterdir()), f"but it asks before exporting everything, by either way, and a no is kept to ({asked})")
    back, asked = chat.ask(act("export_everything", to=str(out), readable=True), answer="once")
    check(asked == ["export_everything"] and len(list(out.iterdir())) == 1, f"a yes exports it ({back})")
    back, _ = chat.ask(act("todo_add", text="Buy milk"), act("todo_done", id="buy milk"))
    left = app.api("GET", "/api/todos")[1]
    check(left["open"] == 0 and app.api("GET", "/api/todos?done=1")[1]["todos"][0]["text"] == "Buy milk", f"a to-do is added, and ticked off by its words ({back})")
    back, _ = chat.ask(act("copy_smaller", target="m1"))
    check('"run"' in " ".join(back), f"a smaller copy of a recording is started ({back})")
    chat.ask(act("todo_add", text="Paint the fence"))
    back, _ = chat.ask(act("undo_last"), chat=chat.chat)
    check(app.api("GET", "/api/todos")[1]["open"] == 0, f"undo that takes back the last change ({back})")
    back, asked = chat.ask(act("collection_add", cid="Garden", ids=[1, 2]), act("tag_add", target="m1", add=["taxes"]),
                           act("note_add", file_id=2, text="call the plumber back"))
    check(collections(app)["Garden"] == 2, f"two recordings are in the collection ({back[:1]})")
    check("taxes" in json.dumps(app.api("GET", "/api/tags")[1]), f"a recording has its tag ({back[1:2]})")
    held = json.dumps(app.api("GET", "/api/files/2/notes")[1])
    check("plumber" in held, f"a note is on the recording ({back[2:]})")
    back, asked = chat.ask(act("pause"))
    state = app.api("GET", "/api/pause")[1]
    check(state["here"]["paused"]["paused"] is True, f"asked to pause, Fusion pauses ({back} {str(state)[:200]})")
    chat.ask(act("resume"))
    check(app.api("GET", "/api/pause")[1]["here"]["paused"]["paused"] is False, "and carries on when asked")


def out_of_reach(app, chat):
    mode(app, "everything")
    api = lambda m, p, **b: ("fusion_api", {"method": m, "path": p, "body": b})  # noqa: E731
    before = app.api("GET", "/api/spend/budgets")[1]
    back, _ = chat.ask(api("PUT", "/api/assistant", mode="ask"), api("PUT", "/api/ask/settings", secrets={"endpoint_keys": {"x": "y"}}),
                       api("PUT", "/api/spend/budgets", month=1000000), api("POST", "/api/logout"),
                       act("settings_set", telegram_token="123"))
    check(len(back) == 5 and app.api("GET", "/api/assistant")[1]["mode"] == "everything", "the mode is the person's own to change")
    check(app.api("GET", "/api/spend/budgets")[1] == before, "so are budgets")
    check(all(re.search(r"(?i)yours|own|can't|not |reach", b) for b in back), f"and it's told so ({[b[:110] for b in back]})")
    n = len(names(app))
    back, _ = chat.ask(act("collection_create", name="Without leave"), may_act=False)
    check("Without leave" not in names(app) and len(names(app)) == n, f"a conversation that may not act can't ({back})")


def page(app, env, llm):
    node = shutil.which("node")
    if not node or subprocess.run([node, "-e", "require('playwright')"], capture_output=True).returncode:
        print("SKIP the page: no Playwright for node")
        return
    port = fe.free_port()
    web = subprocess.Popen([str(fe.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(fe.WORK), stdout=open(fe.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    chrome = next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium") if Path(c).exists()), "")
    shots = fe.WORK / "shots"
    shots.mkdir(exist_ok=True)
    mode(app, "autopilot")
    llm.plans["Make a collection called Boats"] = [act("collection_create", name="Boats"), ("open_page", {"page": "/collections"})]
    try:
        fe.until("the web app answers", lambda: fe.http("GET", f"http://127.0.0.1:{port}/")[0], lambda s: s == 200, 30)
        r = subprocess.run([node, str(HERE / "actions_page.cjs"), f"http://127.0.0.1:{port}", app.token, str(shots), chrome],
                           capture_output=True, text=True, timeout=150)
        saw = json.loads(r.stdout.strip().splitlines()[-1]) if r.stdout.strip() else {"failed": r.stderr[-600:]}
        check(app.api("GET", "/api/assistant")[1]["mode"] == "ask", "the mode picked in the chat holds")
        check(saw.get("asked"), f"the chat asks first, on the page ({saw})")
        check(saw.get("done") and "Boats" in names(app), "Allow once in the chat makes it")
        check(saw.get("button"), "the page it opened is there to press")
        check(not saw.get("errors"), f"no errors on the page ({saw.get('errors')})")
    finally:
        web.send_signal(signal.SIGINT)
        web.wait(timeout=30)


def main():
    env = fe.setup()
    llm = Scripted()
    app = fe.App(env)
    app.start()
    try:
        status, _ = app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": llm.url, "ai_model": "fake-1", "ai_retries": 0})
        check(status == 200, "the stand-in model is set")
        chat = Chat(app, llm)
        reads(app, chat)
        modes(app, chat)
        out_of_reach(app, chat)
        if "--no-browser" not in sys.argv:
            page(app, env, llm)
    finally:
        app.stop()
        llm.close()
        if os.environ.get("KEEP") != "1":
            shutil.rmtree(fe.WORK, ignore_errors=True)
    print(f"\n{'all passed' if not fe.FAILS else f'{len(fe.FAILS)} failed: ' + '; '.join(fe.FAILS)}")
    sys.exit(1 if fe.FAILS else 0)


if __name__ == "__main__":
    main()
