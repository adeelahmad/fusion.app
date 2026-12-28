"""Asks Fusion's Ask chat for things in plain words, with a real model, and counts how often it picks the right action
(ADR-154). Nothing it picks is done: every step is asked about first (Ask for everything) and answered no.

    python3 -I rust/tools/actions_try.py [--held-out] [--from N] [--most N]

The requests are rust/actions/asks.txt, or asks_held_out.txt, which nothing was tuned on: quote that one. It runs the
release build on a copy of the fixture's home. By default the model is Fusion's own small one (1.1 GB, downloaded on
first use) with the embedding model (314 MB); ACTIONS_TRY_CACHE and ACTIONS_TRY_MODELS name folders that have them.
ACTIONS_TRY_URL, _MODEL and _KEY name an OpenAI-compatible model instead.
OUT=file keeps each answer as a line of JSON."""
import json
import os
import re
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import flows_e2e as fe  # noqa: E402

if os.environ.get("ACTIONS_TRY_BIN"):
    fe.RUST = Path(os.environ["ACTIONS_TRY_BIN"])
fe.WORK = Path(os.environ.get("ACTIONS_TRY_WORK") or Path.home() / "scratch/actions-try")


def arg(name, default=None):
    return sys.argv[sys.argv.index(name) + 1] if name in sys.argv else default


def requests(path):
    for line in path.read_text().splitlines():
        if line.strip() and not line.startswith("#"):
            want, said = line.split(" | ", 1)
            yield want.split(), said


def started(more=None):
    env = fe.setup()
    env["PYTTS_AI_PROVIDER"] = "fusion"  # (a key in this shell would pick another)
    env.update(more or {})
    if os.environ.get("ACTIONS_TRY_CACHE"):
        env["FUSION_CACHE"] = os.environ["ACTIONS_TRY_CACHE"]
    if os.environ.get("ACTIONS_TRY_MODELS"):
        (fe.WORK / "home/models").symlink_to(os.environ["ACTIONS_TRY_MODELS"])
    app = fe.App(env)
    app.start()
    return app


def endpoint(app):
    """(endpoint, model): Fusion's own, or the one ACTIONS_TRY_URL names, added to this home alone."""
    url = os.environ.get("ACTIONS_TRY_URL")
    if not url:
        return arg("--endpoint", ""), arg("--model", "")
    s = app.api("GET", "/api/ask/settings")[1]["settings"]
    s["models"]["endpoints"].append({"id": "trial", "label": "Trial", "provider": "openai", "base_url": url,
                                     "model": os.environ["ACTIONS_TRY_MODEL"]})
    status, r = app.api("PUT", "/api/ask/settings", {
        "settings": s, "secrets": {"endpoint_keys": {"trial": os.environ.get("ACTIONS_TRY_KEY", "none")}}})
    if status != 200:
        raise SystemExit(f"the endpoint wasn't taken: {status} {r}")
    return "trial", os.environ["ACTIONS_TRY_MODEL"]


def picked(app, ep, model, said, seconds=240):
    """What the AI went for first: (the tool's name, its arguments, the answer's words, seconds)."""
    at = time.time()
    status, r = app.api("POST", "/api/ask", {"question": said, "act": True, **({"endpoint": ep} if ep else {}), **({"model": model} if model else {}),
                                             "steps": 6, "minutes": 4, "recordings": True, "web": False})
    if status != 200:
        return "(refused)", {}, str(r), 0
    run = f"/api/ask/runs/{r['run']}"
    while time.time() - at < seconds:
        q = [q for q in app.api("GET", "/api/assistant")[1].get("pending", [])]
        if q:
            app.api("POST", f"/api/assistant/permissions/{q[0]['id']}", {"answer": "no"})
            app.api("POST", f"{run}/stop")
            name, args = q[0]["tool"], q[0]["args"]
            if name == "do_action":
                name, args = args.get("action"), args.get("args") or {}
            fe.until("the run ended", lambda: app.api("GET", run)[1].get("status"), lambda s: s != "running", 30)
            return name, args, "", time.time() - at
        v = app.api("GET", run)[1]
        if v.get("status") != "running":
            said_back = (app.api("GET", f"/api/chats/{r['chat_id']}")[1] or {}).get("messages") or [{}]
            steps = [s for s in (said_back[-1].get("meta") or {}).get("steps") or [] if s.get("type") == "tool"]
            offered = next((s["of"] for s in (said_back[-1].get("meta") or {}).get("steps") or [] if s.get("type") == "choose"), None)
            if offered:
                return "(offers)", offered, (v.get("result") or {}).get("answer", ""), time.time() - at
            first = next((s for s in steps if s.get("name") not in ("find_actions",)), {})
            return first.get("name") or "-", first.get("args") or {}, (v.get("result") or {}).get("answer", ""), time.time() - at
        time.sleep(0.1)
    app.api("POST", f"{run}/stop")
    return "(too slow)", {}, "", seconds


ASKS_OWN = {"-", "search_recordings", "search_words", "search_meaning", "graph_find", "graph_walk", "read_recording",
            "list_recordings", "list_speakers", "recording_info", "search", "search_all", "search_everything",
            "what_it_learned_from"}


def short(t):
    """fusion_actions' Action::short: the first sentence, without what's in brackets."""
    t = re.sub(r"\([^()]*\)", "", t)
    return re.split(r"[:.;]", t)[0].strip().replace("  ", " ")


def main():
    asks = list(requests(HERE.parent / "actions" / ("asks_held_out.txt" if "--held-out" in sys.argv else "asks.txt")))
    asks = asks[int(arg("--from", 0)):][:int(arg("--most", 1000))]
    app = started()
    out = open(os.environ["OUT"], "w") if os.environ.get("OUT") else None
    good = {True: [0, 0], False: [0, 0]}
    offers = [0, 0]
    about = {a["name"]: short(a["summary"]) for a in app.api("GET", "/api/assistant/tools")[1]["actions"]}
    try:
        app.api("PUT", "/api/assistant", {"mode": "ask"})
        ep, model = endpoint(app)
        for want, said in asks:
            name, args, answer, took = picked(app, ep, model, said)
            question = want == ["-"]
            if name == "(offers)":  # a few to pick from: right when the one wanted is among them
                ok = not question and any(about.get(w) in args for w in want)
                offers[0] += ok
                offers[1] += 1
                if not question:
                    good[False][1] += 1
                    print(f"{'?  ' if ok else 'NO '} {took:5.1f}s {said!r}: offers {args}", flush=True)
                    continue
            else:
                ok = name in ASKS_OWN if question else name in want
            good[question][0] += ok
            good[question][1] += 1
            print(f"{'ok ' if ok else 'NO '} {took:5.1f}s {said!r}: {name} {json.dumps(args)[:140]}"
                  + ("" if ok else f"   (wanted {' or '.join(want)}) {answer[:160]!r}"), flush=True)
            if out:
                out.write(json.dumps({"said": said, "want": want, "got": name, "args": args, "answer": answer, "ok": ok, "s": round(took, 1)}) + "\n")
                out.flush()
    finally:
        app.stop()
    print(f"things to do: {good[False][0]} of {good[False][1]} right at once, and {offers[0]} more offered among a few "
          f"({offers[1]} offers); questions about the archive: {good[True][0]} of {good[True][1]} right")


if __name__ == "__main__":
    main()
