"""Chats (ADR-220, docs/user/ask.md) end to end: the real app, the web app, and invented exports in the shape each app sends.

- a ChatGPT zip, a Claude zip and a Gemini page from Google Takeout come in by the browser and by path; pictures come too;
- the same export again brings nothing twice, a newer one brings what's new, and an older name or star given here stays;
- a chat is found by a word in it, starred, renamed, deleted, exported and read back, and has an address of its own;
- one from ChatGPT goes on with the model used here (a stand-in), and then an import leaves it alone;
- the old address (/ask?chat=...) still opens it; it's in search, in Cmd+K and in @; Undo takes an import back out;
- a big export (3,000 chats) comes in without filling the memory; a file that isn't chats says so;
- nothing runs off the side of a phone, no page errors, no WCAG 2.2 AA problems.

    TMPDIR=$HOME/scratch/tmp ~/scratch/venv/bin/python -I rust/tools/chats_e2e.py   # KEEP=1 keeps the screenshots

Needs the release binary (with the web app built), Python Playwright and Chromium. No AI model is used."""
import json
import os
import re
import shutil
import sqlite3
import struct
import subprocess
import sys
import time
import zipfile
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
from links_e2e import readable  # noqa: E402

sys.path.insert(0, str(base.ROOT / "tests"))
from fake_llm import FakeLLM  # noqa: E402

base.WORK = Path(os.environ.get("CHATS_E2E_WORK") or base.FIXTURES / "chats-e2e")
check, until = base.check, base.until
T0 = 1_748_000_000


class Plain(FakeLLM):
    def agent(self, msgs, json_mode=False):
        self.saw = msgs
        return {"content": "Water them at dusk, twice a week."}


def picture():
    """A small green PNG."""
    w, h = 320, 200
    rows = b"".join(b"\0" + b"".join(bytes((60 + y // 3, 120 + x // 4, 70)) for x in range(w)) for y in range(h))
    part = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
    return b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + part(b"IDAT", zlib.compress(rows)) + part(b"IEND", b"")


def gpt(n, title, turns, asset=None):
    """A ChatGPT conversation: a tree of messages."""
    m, last = {"root": {"id": "root", "parent": None, "children": [], "message": None}}, "root"
    for i, (role, text) in enumerate(turns):
        content, meta = {"content_type": "text", "parts": [text]}, {}
        if asset and i == 0:
            content = {"content_type": "multimodal_text", "parts": [{"content_type": "image_asset_pointer", "asset_pointer": f"file-service://{asset}"}, text]}
            meta = {"attachments": [{"id": asset, "name": "tomatoes.png"}]}
        elif role == "assistant":
            meta = {"model_slug": "gpt-4o"}
        k = f"{n}-{i}"
        m[last]["children"].append(k)
        m[k] = {"id": k, "parent": last, "children": [], "message": {
            "author": {"role": role}, "create_time": T0 + n * 86400 + i * 60, "content": content, "metadata": meta, "recipient": "all", "weight": 1.0}}
        last = k
    return {"title": title, "create_time": T0 + n * 86400, "update_time": T0 + n * 86400 + len(turns) * 60, "mapping": m,
            "current_node": last, "conversation_id": f"6830aaaa-0000-4000-8000-{n:012d}"}


GPT = [
    gpt(1, "Tomatoes on a balcony", [("user", "Why do my tomatoes have yellow leaves?"), ("assistant", "Too much water is the usual reason.\n\n- Let the **top 3 cm** of soil dry out\n- Feed them every *two weeks*"),
                                     ("user", "And the brown spots?"), ("assistant", "That sounds like early blight. Take those leaves off.")], "file-AbCdEf123456"),
    gpt(2, "A speech for Tom's wedding", [("user", "Help me write a short speech for my brother's wedding"), ("assistant", "Start with a story only you can tell.")]),
    gpt(3, "Fixing a squeaky hinge", [("user", "How do I stop a door squeaking?"), ("assistant", "A drop of silicone spray on the pin.")]),
]
CLAUDE = [{"uuid": "c1aude00-0000-4000-8000-000000000001", "name": "Planning a week in Lisbon", "created_at": "2025-09-01T08:00:00Z", "updated_at": "2025-09-01T08:05:00Z",
           "chat_messages": [
               {"uuid": "a", "sender": "human", "text": "Plan five days in Lisbon with a toddler", "content": [{"type": "text", "text": "Plan five days in Lisbon with a toddler"}],
                "created_at": "2025-09-01T08:00:00Z", "attachments": [{"file_name": "flights.txt", "extracted_content": "Arrives 10:40, leaves 18:15"}], "files": [{"file_name": "map.png"}]},
               {"uuid": "b", "sender": "assistant", "text": "Keep mornings for the hills.", "content": [{"type": "text", "text": "Keep mornings for the hills, and the **aquarium** for the hottest day."}],
                "created_at": "2025-09-01T08:01:00Z", "attachments": [], "files": []}]}]
GEMINI = "<html><body><div class=\"mdl-grid\">" + "".join(
    "<div class=\"outer-cell mdl-cell\"><div class=\"mdl-grid\"><div class=\"header-cell\"><p class=\"mdl-typography--title\">Gemini Apps<br></p></div>"
    f"<div class=\"content-cell mdl-typography--body-1\">Prompted\u00a0{q}<br>{at}<br><p>{a}</p></div></div></div>" for q, at, a in (
        ("And for six people?", "Dec 3, 2025, 10:05:00\u202fAM GMT", "Double the lentils."),
        ("What soup can I freeze?", "Dec 3, 2025, 10:00:00\u202fAM GMT", "Lentil soup freezes well."))) + "</div></body></html>"


def pack(path, files):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for n, b in files.items():
            z.writestr(n, b)
    return path


def exports(work):
    d = work / "exports"
    d.mkdir()
    pack(d / "chatgpt-export.zip", {"conversations.json": json.dumps(GPT), "chat.html": "<html>the same</html>", "file-AbCdEf123456-tomatoes.png": picture()})
    more = json.loads(json.dumps(GPT))
    more[2] = gpt(3, "Fixing a squeaky hinge", [("user", "How do I stop a door squeaking?"), ("assistant", "A drop of silicone spray on the pin."), ("user", "I only have olive oil"), ("assistant", "It works for a week, then gets sticky.")])
    more.append(gpt(4, "Names for a kitten", [("user", "Names for a grey kitten?"), ("assistant", "Pepper, Smoke or Pebble.")]))
    pack(d / "chatgpt-newer.zip", {"conversations.json": json.dumps(more)})
    pack(d / "claude-export.zip", {"conversations.json": json.dumps(CLAUDE), "users.json": "[]", "projects.json": "[]"})
    pack(d / "takeout.zip", {"Takeout/My Activity/Gemini Apps/MyActivity.html": GEMINI, "Takeout/archive_browser.html": "<html></html>"})
    (d / "holiday.txt").write_text("Not a chat at all.")
    body = " ".join(["the soil, the water and the light all matter here"] * 60)
    pack(d / "big.zip", {"conversations.json": json.dumps([gpt(1000 + i, f"Question {i}", [("user", f"Question number {i}?"), ("assistant", f"{body} {i}"), ("user", "More"), ("assistant", body)]) for i in range(3000)])})
    return d


def bring(app, *paths):
    began = time.time() * 1000 - 5
    st, r = app.api("POST", "/api/ask/import", {"paths": [str(p) for p in paths]})
    if st != 200:
        return st, r
    until("the import ends", lambda: app.api("GET", "/api/ask/import")[1], lambda v: not v.get("job"), 120, 0.2)
    last = app.api("GET", "/api/ask/import")[1]["last"]
    return st, last if last and last["at"] >= began else {"added": 0, "updated": 0, "same": 0, "says": "It failed", "left": [], "failed": True}


def chats(app, **q):
    from urllib.parse import urlencode
    return app.api("GET", "/api/ask/history?" + urlencode({"limit": 100, **q}))[1]


def named(app, title):
    return next((c for c in chats(app)["chats"] if c["title"] == title), None)


def by_the_api(app, d):
    for name, app_name, n in (("claude-export.zip", "claude", 1), ("takeout.zip", "gemini", 1)):
        st, r = bring(app, d / name)
        check(st == 200 and r["added"] == n and chats(app)["sources"].get(app_name) == n, f"{name}: {r.get('says') if isinstance(r, dict) else r}")
    lisbon = app.api("GET", f"/api/chats/{named(app, 'Planning a week in Lisbon')['id']}")[1]
    first = lisbon["messages"][0]
    check("Lisbon" in first["content"] and "aquarium" in lisbon["messages"][1]["content"], "Claude's words are there")
    soup = named(app, "What soup can I freeze?")
    turns = app.api("GET", f"/api/chats/{soup['id']}")[1]["messages"]
    check([m["role"] for m in turns] == ["user", "assistant"] * 2 and turns[0]["content"] == "What soup can I freeze?", "Gemini's questions minutes apart are one chat, in order")
    st, r = bring(app, d / "claude-export.zip")
    check(r["added"] == 0 and r["same"] == 1, f"the same again: {r['says']}")
    st, r = bring(app, d / "holiday.txt")
    print(f"     a file that isn't chats: {st} {r if st != 200 else r['says']} {'' if st != 200 else r['left']}")
    check(st != 200 or r["added"] == 0, "a file that isn't chats brings nothing")
    st, r = bring(app, d / "not-there.zip")
    check(st == 400 or st == 404, f"a path that isn't there: {st} {r}")


def big(app, d):
    def rss():
        try:
            return int(re.search(r"VmHWM:\s+(\d+)", Path(f"/proc/{app.proc.pid}/status").read_text())[1]) // 1024
        except (OSError, TypeError):
            return 0
    before, t = rss(), time.time()
    st, r = bring(app, d / "big.zip")
    took = time.time() - t
    check(r["added"] == 3000 and took < 60, f"3,000 chats in {took:.1f} s: {r['says']}")
    print(f"     peak memory {before} -> {rss()} MB; the file is {(d / 'big.zip').stat().st_size / 1e6:.1f} MB packed")
    t = time.time()
    n = chats(app, q="number 2718")["total"]
    check(n == 1 and time.time() - t < 2, f"one of them found by its words in {time.time() - t:.2f} s ({n})")
    st, u = app.api("POST", "/api/ask/import/undo", {"batch": r["batch"]})
    check(st == 200 and chats(app)["sources"].get("chatgpt", 0) == 3, f"and Undo takes them all out ({st} {u})")


def browser(app, env, work, d, llm):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(work), stdout=open(work / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = next((c for c in ("/opt/pw-browsers/chromium", "/usr/bin/google-chrome",
                               "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)

    def answers():
        try:
            return base.http("GET", site + "/")[0]
        except OSError:
            return None
    try:
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1360, "height": 900}, device_scale_factor=2)
            page.set_default_timeout(15000)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            shot = lambda n: (page.wait_for_timeout(400), page.screenshot(path=str(work / f"{n}.png")))
            keys = page.keyboard

            # its own button, and ChatGPT's zip chosen in the window
            page.get_by_role("link", name="Chats", exact=True).first.click()
            page.wait_for_url(re.compile("/chats"))
            page.get_by_role("button", name="Import", exact=True).click()
            box = page.get_by_role("dialog", name="Import chats")
            box.wait_for()
            shot("1-import")
            readable(page, "The Chats page")
            with page.expect_file_chooser() as ch:
                box.get_by_role("button", name="Choose the file").click()
            ch.value.set_files(str(d / "chatgpt-export.zip"))
            box.get_by_role("heading", name=re.compile("3 chats")).wait_for(timeout=30000)
            shot("2-brought")
            check(True, f"ChatGPT's zip: {box.get_by_role('heading', name=re.compile('3 chats')).inner_text()}")
            box.get_by_role("button", name="Done").click()

            rows = page.get_by_role("navigation", name="Your chats").first
            rows.get_by_text("Tomatoes on a balcony").first.click()
            page.wait_for_url(re.compile(r"/chats/\d+"))
            page.get_by_text("early blight").first.wait_for()
            tomato = int(page.url.rsplit("/", 1)[1].split("?")[0])
            img = page.locator(".fu-chatfiles img").first
            page.get_by_text("early blight").first.hover()  # (a long chat opens at its end)
            page.mouse.wheel(0, -3000)
            img.wait_for()
            check(until("the picture shows", lambda: img.evaluate("i => i.naturalWidth"), lambda w: w == 320, 10) == 320, "the picture in it came too")
            check(page.get_by_role("link", name=re.compile("ChatGPT")).count() > 0, "it says it's from ChatGPT, with the way back")
            shot("3-a-chat")
            readable(page, "A chat from ChatGPT")

            # found by a word in it, starred, renamed
            find = page.get_by_label("Search your chats")
            find.fill("silicone")
            page.get_by_text("1 chat", exact=True).wait_for()
            check(rows.get_by_text("Fixing a squeaky hinge").count() == 1, "a word said in it finds it")
            shot("4-found")
            page.get_by_role("button", name="More for Fixing a squeaky hinge").first.click()
            page.get_by_role("menuitem", name="Rename").click()
            field = page.get_by_role("dialog").get_by_role("textbox")
            field.fill("The kitchen door")
            keys.press("Enter")
            rows.get_by_text("The kitchen door").first.wait_for()
            page.get_by_role("button", name="More for The kitchen door").first.click()
            page.get_by_role("menuitem", name="Star", exact=True).click()
            until("it's starred", lambda: named(app, "The kitchen door"), lambda c: c and c["starred"], 10)
            find.fill("")
            page.get_by_label("Which chats").select_option("starred")
            until("only the starred one", lambda: rows.get_by_role("button", name=re.compile("^More for")).count(), lambda n: n == 1, 10)
            check(rows.get_by_text("The kitchen door").count() == 1, "renamed, starred, and the starred ones shown alone")
            page.get_by_label("Which chats").select_option("chatgpt")
            shot("5-from-chatgpt")
            page.get_by_label("Which chats").select_option("all")

            # it goes on with the model used here
            page.goto(f"{site}/ask?chat={tomato}", wait_until="networkidle")
            page.get_by_text("early blight").first.wait_for()
            check(True, "the old address opens it")
            q = page.locator("main").get_by_role("textbox").last
            q.click()
            keys.type("When should I water them?")
            keys.press("Enter")
            page.get_by_text("Water them at dusk").first.wait_for(timeout=40000)
            sent = json.dumps(getattr(llm, "saw", ""))
            check("early blight" in sent and "yellow leaves" in sent, "a chat from ChatGPT goes on here, and the model gets what was said before")
            shot("6-gone-on")
            # a new chat gets its own address while its first answer is on its way, and keeps the answer
            page.goto(f"{site}/chats", wait_until="networkidle")
            page.locator("main").get_by_role("textbox").last.click()
            keys.type("When is the best time for the garden?")
            keys.press("Enter")
            page.wait_for_url(re.compile(r"/chats/\d+"))
            page.get_by_text("Water them at dusk").first.wait_for(timeout=40000)
            check(True, "a new chat's first answer is shown as it comes")

            # a newer export
            st, r = bring(app, d / "chatgpt-newer.zip")
            door = named(app, "The kitchen door")
            turns = app.api("GET", f"/api/chats/{door['id']}")[1]["messages"] if door else []
            check(r["added"] == 1 and r["updated"] == 1 and door and door["starred"] and len(turns) == 4, f"a newer export: {r['says']} The name and star given here stay")
            check(len(app.api("GET", f"/api/chats/{tomato}")[1]["messages"]) == 6, "and the chat gone on with here is left alone")

            # everywhere else
            page.goto(f"{site}/find?q=silicone")  # (web answers may still be on their way)
            page.get_by_role("region", name="In your chats").get_by_role("link", name="The kitchen door").wait_for()
            check(True, "a search has it under In your chats")
            shot("7-search")
            keys.press("Control+k")
            page.get_by_role("dialog").get_by_role("combobox").first.wait_for()
            keys.type("kitchen door", delay=40)
            page.get_by_role("dialog").get_by_role("option", name=re.compile("The kitchen door")).first.wait_for()
            check(True, "and so does Cmd+K")
            shot("8-cmd-k")
            keys.press("Escape")
            page.goto(f"{site}/todos", wait_until="networkidle")
            page.get_by_label("New to-do").click()
            keys.type("Oil the hinge, see @kitchen", delay=50)
            page.get_by_role("listbox", name="Things to link").get_by_role("option", name=re.compile("The kitchen door")).first.click()
            page.get_by_role("button", name="Add", exact=True).click()
            todo = until("it's kept", lambda: app.api("GET", "/api/todos")[1]["todos"], len, 10)[0]
            check(f"/chats/{door['id']})" in (todo.get("written") or ""), f"@ links a to-do to a chat ({todo.get('written')})")

            # deleted
            page.goto(f"{site}/chats", wait_until="networkidle")
            page.get_by_role("button", name="More for A speech for Tom's wedding").first.click()
            page.get_by_role("menuitem", name="Delete").click()
            page.get_by_role("alertdialog").get_by_role("button", name="Delete").click()
            until("it's gone", lambda: named(app, "A speech for Tom's wedding"), lambda c: c is None, 10)
            check(named(app, "A speech for Tom's wedding") is None, "deleted from its menu")

            phone = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=3, is_mobile=True, has_touch=True)
            m = phone.new_page()
            m.on("pageerror", lambda e: errors.append(str(e)))
            m.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            for i, at in enumerate(("/chats", f"/chats/{tomato}", "/chats?do=import-chats")):
                m.goto(site + at, wait_until="networkidle")
                m.wait_for_timeout(500)
                m.screenshot(path=str(work / f"9-phone-{i}.png"))
                wide = m.evaluate("document.documentElement.scrollWidth - document.documentElement.clientWidth")
                check(wide <= 0, f"nothing runs off the side of a phone at {at} ({wide})")
                if at == f"/chats/{tomato}":
                    said = m.get_by_role("grid", name="Conversation").bounding_box()
                    check(said and said["height"] > 200, f"an open chat has room on a phone ({said and round(said['height'])} px)")
            check(not errors, f"no page errors ({errors[:4]})")
            b.close()
    finally:
        web.terminate()
        web.wait(timeout=30)
    return tomato


def out_and_back(app, env, work):
    ids = ",".join(str(c["id"]) for c in chats(app)["chats"] if c["source"] != "fusion")
    n = len(ids.split(","))
    for fmt in ("chatgpt", "json", "jsonl", "sharegpt"):
        st, b = app.raw(f"/api/ask/export?chats={ids}&format={fmt}&combine=1")
        f = work / f"out-{fmt}.{'jsonl' if fmt == 'jsonl' else 'json'}"
        f.write_bytes(b)
        check(st == 200 and len(b) > 200, f"{n} chats out as {fmt}")
        st, r = bring(app, f)
        check(st == 200 and r["added"] == 0, f"and back in, nothing twice: {r['says']}")
    app.stop()
    con = sqlite3.connect(app.home / "pytts.db")
    before = con.execute("SELECT count(*) FROM chats").fetchone()[0]
    con.close()
    # (the same questions asked otherwise are other chats)
    other = json.loads((work / "out-sharegpt.json").read_text())
    for c in other:
        next(m for m in c["conversations"] if m["from"] == "human")["value"] += " Once more, please."
    (work / "other-sharegpt.json").write_text(json.dumps(other))
    p = subprocess.run([str(base.RUST), "chats", "import", str(work / "other-sharegpt.json")], env=env, capture_output=True, text=True, timeout=60)
    con = sqlite3.connect(app.home / "pytts.db")
    after = con.execute("SELECT count(*) FROM chats").fetchone()[0]
    con.close()
    check(p.returncode == 0 and after - before == n, f"fusion chats import, with the app closed: {p.stdout.strip()} {p.stderr.strip()[-200:]} ({after - before})")


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    con = sqlite3.connect(home / "pytts.db")
    with con:  # (the fixture's own questions: only what's invented here)
        con.execute("DELETE FROM chat_messages")
        con.execute("DELETE FROM chats")
    con.close()
    d = exports(base.WORK)
    app, llm = base.App(env, home), Plain()
    app.start()
    try:
        app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": llm.url, "ai_model": "fake-1", "ai_retries": 0})
        by_the_api(app, d)
        browser(app, env, base.WORK, d, llm)
        big(app, d)
        out_and_back(app, env, base.WORK)
    finally:
        app.stop()
        llm.close()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
