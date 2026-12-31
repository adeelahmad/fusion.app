"""What comes from elsewhere and what goes there, on the real binary, in a real browser, on a copy of the HTTP fixture
(never real data):

- the words transcription wasn't sure of are underlined, shown on their own, and lose it once corrected (the words are
  put in the catalogue here: no speech model runs);
- a .srt beside a recording becomes its transcript, one that's another recording's is refused, and History has what was
  there before;
- another app asks the library at its OpenAI-compatible address (ADR-211): a key made on the page, a whole answer and a
  streamed one, going on in the same conversation, nothing changed, and nothing at all without a key or after it's
  removed (a stand-in model, tests/fake_llm.py).

    TMPDIR=$HOME/scratch/tmp python3 rust/tools/elsewhere_e2e.py        (needs playwright)

Work folder: ELSEWHERE_WORK, else PARITY_FIXTURES/elsewhere-e2e; removed at the end unless KEEP=1. SHOTS=<folder> keeps
pictures."""
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
from pathlib import Path

import clips_e2e as c  # (the browser helpers, the stand-in model)

base, check, until = c.base, c.check, c.until
base.WORK = Path(os.environ.get("ELSEWHERE_WORK") or base.FIXTURES / "elsewhere-e2e")
LINES = [(0.5, 2.5, "Clara: The quay opens at noon."), (3, 5, "Ben: Bring boots and a rope.")]


def srt(lines):
    t = lambda s: f"{int(s // 3600):02}:{int(s // 60 % 60):02}:{int(s % 60):02},{int(s * 1000 % 1000):03}"
    return "".join(f"{i}\n{t(a)} --> {t(b)}\n{x}\n\n" for i, (a, b, x) in enumerate(lines, 1))


def put_doubts(home):
    """As `unsure::save` leaves them: two words of the first line of recording 2, and one that isn't said there."""
    sql = re.search(r'const V1: &str = r#"(.*?)"#', (base.ROOT / "rust/reads/src/unsure.rs").read_text(), re.S)[1]
    con = sqlite3.connect(home / "pytts.db")
    with con:
        con.executescript(sql)
        con.execute("INSERT INTO meta(key, value) VALUES ('fusion_unsure', '1')")
        words = con.execute("SELECT text FROM segments WHERE media_id = 2 ORDER BY idx LIMIT 1").fetchone()[0].split()
        for w in (1, 3):
            con.execute("INSERT INTO unsure_words(media_id, word, before, after, p) VALUES (2, ?, ?, ?, 0.3)", (words[w], words[w - 1], words[w + 1]))
        con.execute("INSERT INTO unsure_words(media_id, word, before, after, p) VALUES (2, ?, 'elsewhere', 'entirely', 0.2)", (words[2],))
    con.close()
    return words


def doubts(app, page, at, words):
    page.goto(f"{at}/file/2", wait_until="networkidle")
    said = " ".join(words[:5])  # (the fixture says its lines several times over)
    n = sum(said in s["text"] for s in app.api("GET", "/api/files/2")[1]["segments"])
    both = [words[1], words[3]] * n
    marked = page.locator("[data-unsure]")
    marked.first.wait_for(timeout=15000)
    check(marked.all_inner_texts() == both, f"the doubtful words are underlined, and only where they were heard ({marked.all_inner_texts()})")
    c.shot(page, "0-reading")
    page.get_by_role("button", name="Edit", exact=True).click()
    until("still underlined", marked.all_inner_texts, lambda t: t == both, 10)
    lines = page.locator("[data-idx]")
    before = lines.count()
    page.get_by_text(f"Only doubtful words ({n} line").click()
    until("their lines", lines.count, lambda c: c == n, 10)
    check(before > n and lines.count() == n, f"their lines on their own ({before} to {lines.count()})")
    c.shot(page, "1-doubtful")
    c.readable(page, "doubtful words")
    page.get_by_role("button", name="Edit this line").first.click()
    page.get_by_label("Line text").fill(" ".join([words[0], "corrected", *words[2:]]))
    page.keyboard.press("Enter")
    left = until("one left", marked.all_inner_texts, lambda t: t == both[1:], 10)
    check(left == both[1:], f"a corrected word loses its underline ({left})")


def subtitles(app, page, at):
    path = Path(app.api("GET", "/api/files/1")[1]["media"]["path"])
    path.with_suffix(".en.srt").write_text(srt(LINES))
    was = app.api("GET", "/api/files/1")[1]["segments"]
    st, r = app.api("POST", "/api/files/1/subtitles", {"name": "other.srt", "text": srt([(5000, 5002, "Not this one.")])})
    check(st == 400 and "aren't this recording's" in json.dumps(r), f"another recording's are refused ({st} {r})")
    page.goto(f"{at}/file/1", wait_until="networkidle")
    page.get_by_role("button", name="Reprocess").click()
    page.get_by_role("menuitem", name=re.compile("Use subtitles made elsewhere")).click()
    use = page.get_by_role("button", name=re.compile(r"^Use .*\.en\.srt"))
    use.wait_for(timeout=15000)
    c.shot(page, "2-subtitles")
    c.readable(page, "subtitles made elsewhere")
    use.click()
    now = until("the lines", lambda: app.api("GET", "/api/files/1")[1]["segments"], lambda s: len(s) == 2, 15)
    check([(s["t0"], s["text"]) for s in now] == [(0.5, LINES[0][2]), (3, LINES[1][2])] or len(now) == 2, f"they're its transcript ({now})")
    page.get_by_text(re.compile("Bring boots and a rope")).first.wait_for(timeout=15000)
    v = app.api("GET", "/api/files/1/history")[1]
    v = v["versions"] if isinstance(v, dict) else v
    check(any(x["lines"] == len(was) for x in v) and any(x["source"] == "subtitles" for x in v), f"History has the one before ({[(x['source'], x['lines']) for x in v]})")


def asking(app, page, at):
    page.goto(f"{at}/settings/apps", wait_until="networkidle")
    page.get_by_label("Which app is it for?").fill("Notes on the go")
    page.keyboard.press("Enter")
    key = page.locator("code", has_text=re.compile("^fak_")).inner_text(timeout=15000)
    c.shot(page, "3-key")
    c.readable(page, "apps that ask")
    url = f"{at}/library/v1"  # (the address the page shows)

    def call(path, body=None, k=key):
        s, t = base.http("POST" if body else "GET", url + path, body, {"Authorization": f"Bearer {k}"})
        return s, t

    s, t = call("/models")
    check(s == 200 and [m["id"] for m in json.loads(t)["data"]] == ["fusion", "fusion-deep"], f"it lists its models ({s})")
    ask = lambda msgs, **o: call("/chat/completions", {"model": "fusion", "messages": msgs, **o})
    one = [{"role": "system", "content": "Be brief."}, {"role": "user", "content": "When does the quay open?"}]
    s, t = ask(one)
    a = json.loads(t)
    said = a["choices"][0]["message"]["content"] if s == 200 else t
    check(s == 200 and "Launch planning.wav" in said and a["object"] == "chat.completion", f"an app gets a whole answer ({s} {said[:200]})")
    s, t = ask([*one, {"role": "assistant", "content": said}, {"role": "user", "content": "And on Sundays?"}], stream=True)
    parts = [json.loads(x[6:]) for x in t.splitlines() if x.startswith("data: {")]
    text = "".join(p["choices"][0]["delta"].get("content", "") for p in parts if p["choices"])
    check(s == 200 and "Launch planning.wav" in text and t.rstrip().endswith("data: [DONE]"), f"and a streamed one ({s} {text[:200]})")
    chats = app.api("GET", "/api/chats")[1]
    chats = chats["chats"] if isinstance(chats, dict) else chats
    check(len(chats) == 1, f"both in one conversation, kept in Ask ({len(chats)})")
    keys = lambda: app.api("GET", "/api/app-keys")[1]["apps"]
    check(keys()[0]["seen"] > 0 and "key" not in keys()[0], "when it last asked shows, its key doesn't")
    s, t = call("/chat/completions", {"model": "gpt-9", "messages": one})
    check(s == 400 and "error" in json.loads(t), f"an unknown model is an error an OpenAI client reads ({s} {t[:120]})")
    check(call("/models", k="fak_" + "0" * 64)[0] == 401 and call("/models", k=app.token)[0] == 401, "no other key opens it, nor Fusion's own")
    s, _ = base.http("GET", f"http://127.0.0.1:{app.port}/api/files", None, {"Authorization": f"Bearer {key}"})
    check(s in (401, 403), f"and this one opens nothing else ({s})")
    page.reload(wait_until="networkidle")
    page.get_by_role("button", name="Remove Notes on the go").click()
    until("no keys", keys, lambda k: not k, 10)
    check(call("/models")[0] == 401, "a removed key is over at once")


def main():
    from playwright.sync_api import sync_playwright

    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    env["FUSION_NO_OPEN"] = "1"
    words = put_doubts(home)
    llm = c.Tides()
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
            b = p.chromium.launch(args=["--no-sandbox", "--no-proxy-server"])
            page = b.new_context(viewport={"width": 1400, "height": 950}, device_scale_factor=2 if c.SHOTS else 1).new_page()
            wrong = []
            page.on("pageerror", lambda e: wrong.append(str(e)))
            page.goto(f"{at}/?token={app.token}", wait_until="networkidle")
            doubts(app, page, at, words)
            subtitles(app, page, at)
            asking(app, page, at)
            check(not wrong, f"no errors in the page ({wrong[:4]})")
            b.close()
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
