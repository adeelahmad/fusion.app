"""Clips (ADR-209) and asking again (ADR-210) on the real binary, in a real browser, on a copy of the HTTP fixture (never
real data):

- a clip is kept from words selected in a transcript and from the player, renamed, deleted and put back;
- clips play back to back, each from its start to its end, and go in a collection, which plays them too;
- the clips are there after Fusion starts again;
- a question is changed, and asked again as it was: the first answer comes back with the arrows, and stays after a
  reload; an answer is marked good (a stand-in model, tests/fake_llm.py);
- the Clips page and a conversation with versions have no accessibility problem (axe), at a phone's width too.

    TMPDIR=$HOME/scratch/tmp python3 rust/tools/clips_e2e.py        (needs playwright)

Work folder: CLIPS_WORK, else PARITY_FIXTURES/clips-e2e; removed at the end unless KEEP=1. SHOTS=<folder> keeps pictures."""
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import a11y_check  # noqa: E402
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tests"))
from fake_llm import FakeLLM, _content  # noqa: E402

base.WORK = Path(os.environ.get("CLIPS_WORK") or base.FIXTURES / "clips-e2e")
check, until = base.check, base.until
SHOTS = Path(os.environ["SHOTS"]) if os.environ.get("SHOTS") else None
STATE = "() => { const a = document.querySelector('audio, video'); return a ? {t: a.currentTime, paused: a.paused, src: a.currentSrc} : null; }"


class Tides(FakeLLM):
    """Answers with what was asked and how many questions it had, so each answer tells which one it is."""
    asked = 0

    def reply(self, body):
        said = [str(_content(m)) for m in body.get("messages", []) if m.get("role") == "user"]
        if not said or "tide?" not in said[-1]:
            return super().reply(body)
        self.asked += 1
        return {"content": f"Answer {self.asked} to: {said[-1][:60]}"}


def shot(page, name):
    if SHOTS:
        SHOTS.mkdir(parents=True, exist_ok=True)
        page.wait_for_timeout(400)
        page.screenshot(path=str(SHOTS / f"{name}.png"))


def readable(page, what):
    found = []
    for scheme in ("light", "dark"):
        page.emulate_media(color_scheme=scheme)
        page.wait_for_timeout(300)
        page.wait_for_function("document.getAnimations().every(a => a.playState !== 'running' || a.timeline !== document.timeline || a.effect.getComputedTiming().iterations === Infinity)")
        found += [f"[{scheme}] {v['id']}: " + "; ".join(f"{n['target']} {n['why']}" for n in v["nodes"]) for v in a11y_check.axe_run(page)]
    page.emulate_media(color_scheme="light")
    check(not found, f"accessible: {what}" + "".join("\n    " + f for f in found))


def select_words(page):
    """Selects the first words of a line of the transcript, as a drag does."""
    return page.evaluate("""() => {
      const el = [...document.querySelectorAll('[data-idx]')].find(e => e.textContent.trim().length > 12);
      if (!el) { return ''; }
      el.scrollIntoView({block: 'center', behavior: 'instant'});
      const w = document.createTreeWalker(el, NodeFilter.SHOW_TEXT); let n, last = null;
      while ((n = w.nextNode())) { if (!last || n.length > last.length) { last = n; } }
      const r = document.createRange(); r.setStart(last, 0); r.setEnd(last, last.length);
      const s = getSelection(); s.removeAllRanges(); s.addRange(r);
      const b = r.getBoundingClientRect(); const at = {bubbles: true, clientX: b.right, clientY: b.bottom};
      last.parentElement.dispatchEvent(new PointerEvent('pointerup', at)); last.parentElement.dispatchEvent(new MouseEvent('mouseup', at));
      return last.textContent; }""")


def clips(app, page, at):
    def kept():
        return app.api("GET", "/api/moments")[1]["clips"]
    page.goto(f"{at}/file/1", wait_until="networkidle")
    until("words selected", lambda: select_words(page), bool, 20)
    page.get_by_role("button", name="Clip", exact=True).click()
    page.get_by_role("dialog").wait_for()
    shot(page, "1-keep")
    page.get_by_role("button", name="Keep it").click()
    got = until("the clip", kept, bool, 10)
    check(len(got) == 1 and got[0]["title"] and got[0]["t1"] > got[0]["t0"], f"words selected are kept as a clip ({got})")

    page.get_by_role("button", name="Keep a clip").click()
    d = page.get_by_role("dialog")
    d.get_by_label("Name").fill("The pier")
    d.get_by_label("Starts at").fill("0:20")
    shot(page, "1b-invalid")
    d.get_by_label("Ends at").fill("0:10")
    check(d.get_by_role("button", name="Keep it").is_disabled(), "a clip can't end before it starts")
    d.get_by_label("Ends at").fill("0:21.5")
    page.keyboard.press("Enter")
    got = until("the second", kept, lambda c: len(c) == 2, 10)
    check((got[0]["title"], got[0]["t0"], got[0]["t1"]) == ("The pier", 20, 21.5), "one is kept from the player, with Enter")
    st, other = app.api("POST", "/api/moments", {"media_id": 2, "t0": 5, "t1": 6.5, "title": "A boat"})
    check(st == 200, f"and one by its call ({st})")

    page.goto(f"{at}/clips", wait_until="networkidle")
    page.get_by_text("The pier").first.wait_for()
    shot(page, "2-clips")
    readable(page, "the clips")
    # all of them, back to back: A boat (recording 2), The pier (recording 1), then the first
    page.get_by_role("button", name="Play all").click()
    at_ = until("A boat plays", lambda: page.evaluate(STATE), lambda s: s and not s["paused"] and s["t"] >= 5, 20, 0.05)
    check(at_ and 5 <= at_["t"] <= 6.7, f"it starts where the clip does ({at_})")
    s = until("The pier plays", lambda: page.evaluate(STATE), lambda s: s and 20 <= s["t"] <= 21.7 and s["src"] != at_["src"], 10, 0.05)
    check(s and 20 <= s["t"] <= 21.7, f"then the next, from another recording ({s})")
    s = until("the last", lambda: page.evaluate(STATE), lambda s: s and s["src"] != at_["src"] and s["t"] < 20, 10, 0.05)
    first = got[1]
    s = until("its end", lambda: page.evaluate(STATE), lambda s: s and s["paused"], first["t1"] - first["t0"] + 10, 0.1)
    check(s and s["paused"] and abs(s["t"] - first["t1"]) < 0.6, f"and it stops where the last one ends ({s}, {first['t1']})")

    page.get_by_role("button", name="Change The pier").click()
    d = page.get_by_role("dialog")
    d.get_by_label("Name").fill("The old pier")
    d.get_by_role("button", name="Save").click()
    until("renamed", kept, lambda c: any(x["title"] == "The old pier" for x in c), 10)
    page.get_by_role("button", name="Delete The old pier").click()
    until("deleted", kept, lambda c: len(c) == 2, 10)
    page.get_by_role("button", name="Undo").click()
    c = until("back", kept, lambda c: len(c) == 3, 10)
    check(any((x["title"], x["t0"]) == ("The old pier", 20) for x in c), "renamed, deleted, and Undo brings it back")

    st, made = app.api("POST", "/api/collections", {"name": "Best bits"})
    st, _ = app.api("POST", f"/api/collections/{made['id']}/things", {"action": "add", "refs": [x["ref"] for x in c]})
    st, t = app.api("GET", f"/api/collections/{made['id']}/things")
    check(t["counts"] == {"clip": 3}, f"a collection holds them ({t['counts']})")
    page.goto(f"{at}/collections/{made['id']}", wait_until="networkidle")
    page.get_by_text("The old pier").first.wait_for()
    shot(page, "3-collection")
    page.get_by_role("button", name="Play all").click()
    s = until("the collection plays", lambda: page.evaluate(STATE), lambda s: s and not s["paused"] and s["t"] > 0, 15, 0.1)
    check(s and not s["paused"], "and plays them")
    page.evaluate("document.querySelectorAll('audio, video').forEach(a => a.pause())")
    return c


def again(app, page, at):
    st, r = app.api("POST", "/api/ask", {"question": "When is low tide?", "recordings": False, "depth": "quick"})
    done = lambda run: until("an answer", lambda: app.api("GET", f"/api/ask/runs/{run}")[1], lambda x: x.get("status") in ("done", "failed", "stopped"), 60)
    one = done(r["run"])
    check(st == 200 and one["status"] == "done", f"a question is answered ({st} {one.get('error')})")
    chat = r["chat_id"]
    # (tall: the thread only draws what's in view)
    page.set_viewport_size({"width": 1400, "height": 1600})
    page.goto(f"{at}/ask?chat={chat}", wait_until="networkidle")
    first = page.get_by_text(re.compile("^Answer 1 to"))
    first.wait_for(timeout=15000)
    page.get_by_role("button", name="Edit", exact=True).first.click()
    page.get_by_label("Your question").fill("When is high tide?")
    page.keyboard.press("Enter")
    page.get_by_text("2 of 2").wait_for(timeout=30000)
    page.get_by_text(re.compile("^Answer 2 to.*high tide")).wait_for(timeout=30000)
    check(first.count() == 0, "a changed question takes the place of the first")
    page.get_by_role("button", name="Ask again").first.click()
    page.get_by_text("3 of 3").wait_for(timeout=30000)
    page.get_by_text(re.compile("^Answer 3 to.*high tide")).wait_for(timeout=30000)
    check(True, "and the same one asked again makes a third")
    shot(page, "4-versions")
    for want in ("2 of 3", "1 of 3"):
        page.get_by_role("button", name="The version before").click()
        page.get_by_text(want).wait_for(timeout=10000)
    first.wait_for(timeout=10000)
    page.reload(wait_until="networkidle")
    first.wait_for(timeout=15000)
    check(page.get_by_text("1 of 3").count() == 1, "the first answer comes back whole, and stays")
    page.get_by_role("button", name="Good answer").first.click()
    marks = until("the mark", lambda: app.api("GET", f"/api/ask/chats/{chat}/versions")[1]["ratings"], bool, 10)
    check(marks == {r["run"]: {"good": True, "note": ""}}, f"an answer is marked good ({marks})")
    readable(page, "a conversation with versions")


def main():
    from playwright.sync_api import sync_playwright

    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    env["FUSION_NO_OPEN"] = "1"
    llm = Tides()
    app = base.App(env, home)
    app.start()
    ui, port = None, base.free_port()
    try:
        app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": llm.url, "ai_model": "fake-1", "ai_retries": 0})
        ui = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                              cwd=str(base.WORK), stdout=open(base.WORK / "ui.log", "w"), stderr=subprocess.STDOUT)
        at = f"http://127.0.0.1:{port}"

        def up():
            try:
                return base.http("GET", at + "/")[0]
            except OSError:
                return 0
        until("the web app", up, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(args=["--no-sandbox", "--no-proxy-server", "--autoplay-policy=no-user-gesture-required"])
            ctx = b.new_context(viewport={"width": 1400, "height": 950}, device_scale_factor=2 if SHOTS else 1)
            page = ctx.new_page()
            wrong = []
            page.on("pageerror", lambda e: wrong.append(str(e)))
            page.on("console", lambda m: m.type == "error" and wrong.append(f"{m.text[:300]} {(m.location or {}).get('url')}"))
            page.goto(f"{at}/?token={app.token}", wait_until="networkidle")
            wrong[:] = [w for w in wrong if not w.endswith("/api/info")]  # (asked once before it's signed in)
            kept = clips(app, page, at)
            again(app, page, at)
            page.set_viewport_size({"width": 390, "height": 844})
            page.goto(f"{at}/clips", wait_until="networkidle")
            page.get_by_text("The old pier").first.wait_for()
            check(page.evaluate("document.documentElement.scrollWidth <= innerWidth"), "the clips fit a phone's width")
            shot(page, "5-phone")
            readable(page, "the clips on a phone")
            check(not wrong, f"no errors in the page ({wrong[:4]})")
            b.close()
        app.stop()
        app.start()
        now = app.api("GET", "/api/moments")[1]["clips"]
        check([c["id"] for c in now] == [c["id"] for c in kept], f"the clips are there after Fusion starts again ({len(now)})")
    finally:
        if ui:
            ui.terminate()
            ui.wait(20)
        app.stop()
        llm.close()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if not base.FAILS and os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)
    sys.exit(1 if base.FAILS else 0)


if __name__ == "__main__":
    main()
