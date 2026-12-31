"""Search over every kind of file (ADR-141) end to end, with the real app on a copy of the fixture's home: the operators,
the tabs and tools over recordings and documents, suggestions and Advanced search; the AI answer, streamed with its
sources; and web results from a SearXNG address, with only the words typed sent. The model and the web server are
stand-ins on this computer.

Run after `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/search_e2e.py
The same is then done in the app's pages, on a computer and a phone (Playwright; UI=0 leaves it out, SHOTS=<folder> keeps
pictures).
OWN_MODEL=1 also has Fusion's own model write one answer (it downloads about 1 GB unless FUSION_CACHE_FROM is a folder
with the app's cache). Its work is SEARCH_E2E_WORK, else PARITY_FIXTURES/search-e2e, removed at the end unless KEEP=1."""
import base64
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402
import sources_e2e as sources  # noqa: E402

base.WORK = Path(os.environ.get("SEARCH_E2E_WORK") or base.FIXTURES / "search-e2e")
check, until = base.check, base.until
LEASE = ("Lease for the flat at 12 Garden Street\n\nThe rent is 900 pounds a month, paid on the first day of the month. "
         "The deposit is 1,200 pounds. The lease runs from 1 March 2024 for two years. Pets are not allowed.\n")
INVOICE = "Invoice 77 from Garden Catering\n\nLunch for thirty people: 450 pounds. Due by 15 June 2024.\n"
SEEN = {"model": [], "web": []}
SAYS = {"answer": "The rent is 900 pounds a month [1]. Nothing else says so [9].", "slow": 0.0, "web": (200, None)}


class Fake(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("content-length") or 0)) or b"{}")
        SEEN["model"].append(body)
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.end_headers()
        try:
            for w in SAYS["answer"].split(" "):
                self.wfile.write(f"data: {json.dumps({'choices': [{'delta': {'content': w + ' '}}]})}\n\n".encode())
                self.wfile.flush()
                time.sleep(SAYS["slow"])
            self.wfile.write(b'data: {"choices":[{"delta":{},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n')
        except OSError:
            SEEN["left"] = True

    def do_GET(self):
        u = urllib.parse.urlsplit(self.path)
        SEEN["web"].append({"q": dict(urllib.parse.parse_qsl(u.query)), "auth": self.headers.get("authorization")})
        status, body = SAYS["web"]
        out = body if body is not None else json.dumps({"results": [
            {"title": "Lease law explained", "url": "https://www.example.org/lease", "content": "What a lease is."}]})
        self.send_response(status)
        self.end_headers()
        self.wfile.write(out.encode())


def get(app, path, **q):
    return app.api("GET", f"{path}?{urllib.parse.urlencode(q)}")


def names(found):
    return [r["name"] for r in (found or {}).get("results", [])]


def counts(found):
    return {t["id"]: t["count"] for t in (found or {}).get("tabs", [])}


def stream(app, q, stop_after=None, **more):
    """The answer's events as the page reads them."""
    url = f"http://127.0.0.1:{app.port}/api/search/answer?{urllib.parse.urlencode({'q': q, **more})}"
    req = urllib.request.Request(url, headers={**app.headers(), "accept": "text/event-stream"})
    out = []
    with base.OPEN.open(req, timeout=600) as r:
        for line in r:
            if line.startswith(b"data:"):
                out.append((time.time(), json.loads(line[5:])))
                if stop_after and len(out) >= stop_after:
                    break
    return out


def pages(app):
    """The same, in the app's pages: Home, the results with an answer and one file's details, the Tools, Advanced search."""
    from playwright.sync_api import sync_playwright

    SAYS["answer"] = "The rent is 900 pounds a month [1]."
    shots = os.environ.get("SHOTS")
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=app.env,
                           cwd=str(base.WORK), stdout=open(base.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    until("the web app", lambda: up(port), bool, 30)
    try:
        in_pages(app, f"http://127.0.0.1:{port}", sync_playwright, shots)
    finally:
        web.terminate()
        web.wait()


def up(port):
    try:
        return base.http("GET", f"http://127.0.0.1:{port}/")[0] == 200
    except OSError:
        return False


def in_pages(app, at, sync_playwright, shots):
    with sync_playwright() as p:
        chrome = os.environ.get("CHROME") or next(
            (str(x) for x in Path("/opt/pw-browsers").glob("chromium-*/chrome-linux*/chrome")), "/usr/bin/google-chrome" if sys.platform != "darwin" else
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
        b = p.chromium.launch(executable_path=chrome, args=["--no-proxy-server"])
        for name, size in (("computer", (1440, 900)), ("phone", (390, 844))):
            phone = name == "phone"
            page = b.new_context(viewport={"width": size[0], "height": size[1]}, has_touch=phone, is_mobile=phone,
                                 device_scale_factor=2).new_page()
            errs = []
            page.on("pageerror", lambda e: errs.append(str(e)))  # noqa: B023
            page.set_default_timeout(20000)

            def shot(what):
                if shots:
                    page.wait_for_timeout(600)
                    page.screenshot(path=f"{shots}/{what}-{name}.png")  # noqa: B023

            page.goto(f"{at}/?token={app.token}")
            box = page.get_by_role("combobox", name="Search your files")
            box.wait_for()
            shot("home")
            check(page.locator(".fu-search").count() == 1, f"{name}: Home has one search box")
            box.fill("how much is the rent?")
            box.press("Enter")
            answer = page.get_by_role("region", name="AI answer")
            answer.get_by_text("900 pounds a month").wait_for()
            shot("answer")
            cite = answer.get_by_role("link", name="Source 1: lease").first
            check("/resource/x" in (cite.get_attribute("href") or ""), f"{name}: the answer names the file it's from")
            row = page.locator(".fu-result").filter(has_text="Garden Street")
            row.get_by_role("link", name="flat").wait_for()
            check(row.locator("mark").count() > 0, f"{name}: the words found are marked")
            if phone:
                row.get_by_role("button", name="More for lease").click()
                page.get_by_role("menuitem", name="Show everything about it").click()
                about = page.get_by_role("dialog", name="About this file")
            else:
                about = page.get_by_role("complementary", name="About lease")
            about.get_by_role("button", name="File and details").wait_for()
            shot("results")
            about.get_by_role("button", name="File and details").click()
            about.get_by_text(re.compile("papers/lease.txt")).wait_for()
            check(True, f"{name}: a file's details open from the results")
            if phone:
                page.get_by_role("button", name="Close").click()
                page.get_by_role("button", name="Tools").click()
            page.get_by_role("button", name="Kind: Any kind").click()
            page.get_by_role("menuitemradio", name=re.compile("^Email")).click()
            page.get_by_text("Nothing found").wait_for()
            check("type=email" in page.url, f"{name}: a tool narrows the results: {page.url.split('?')[-1]}")
            page.get_by_role("button", name=re.compile("^Take off")).first.click()
            row.wait_for()
            page.goto(f"{at}/find?q=documents+about+rent")
            page.get_by_role("button", name="Take off Documents").wait_for()
            row.wait_for()
            shot("plain-words")
            page.get_by_role("button", name="Take off Documents").click()
            page.get_by_role("button", name="Take off Documents").wait_for(state="detached")
            check("type" not in page.url, f"{name}: what plain words were read as comes off with a press: {page.url.split('?')[-1]}")
            if phone:
                page.get_by_role("button", name="Tools").click()
            page.get_by_role("link", name="Advanced search").first.click()
            page.get_by_label("None of these words").fill("pets")
            page.get_by_label("All these words").fill("pounds")
            page.get_by_text("pounds -pets", exact=True).wait_for()
            shot("advanced")
            page.get_by_role("button", name="Search", exact=True).last.click()
            page.wait_for_url("**/find?q=*")
            page.locator(".fu-result").filter(has_text="Garden Catering").wait_for()
            check(row.count() == 0, f"{name}: Advanced search writes and runs the search")
            wide = page.evaluate("document.documentElement.scrollWidth - innerWidth")
            check(wide <= 0 and not errs, f"{name}: nothing scrolls sideways or throws ({wide}, {errs[:2]})")
        b.close()


def main():
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    if os.environ.get("FUSION_CACHE_FROM"):
        shutil.copytree(os.environ["FUSION_CACHE_FROM"], base.WORK / "cache", dirs_exist_ok=True)
    fake = ThreadingHTTPServer(("127.0.0.1", 0), Fake)
    threading.Thread(target=fake.serve_forever, daemon=True).start()
    at = f"http://127.0.0.1:{fake.server_port}"
    docs = base.WORK / "papers"
    docs.mkdir()
    (docs / "lease.txt").write_text(LEASE)
    (docs / "invoice.md").write_text(INVOICE)
    for f in docs.iterdir():
        sources.old(f)
    app = base.App(env, home)
    app.start()
    try:
        st, _ = app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": f"{at}/v1", "ai_model": "stand-in",
                                                  "ai_api_key": "", "embed_provider": "fastembed"})
        check(st == 200, f"a model on this computer is set ({st})")
        st, r = app.api("POST", "/api/watch", {"path": str(docs), "options": {"kinds": ["document"]}})
        check(st == 200, f"a folder of documents is watched ({st} {str(r)[:200]})")
        found = until("the documents' text", lambda: get(app, "/api/search/all", q="pounds", quiet=1)[1],
                      lambda v: len(names(v)) >= 2, 240)
        check(sorted(names(found)) == ["invoice.md", "lease.txt"], f"words in documents are found: {names(found)}")

        # one list, tabs, operators and tools
        st, v = get(app, "/api/search/all", q="budget")
        check(st == 200 and counts(v)["recordings"] >= 1 and v["results"][0]["snippets"], f"words said in recordings: {counts(v)}")
        check(any(p["hit"] for p in v["results"][0]["snippets"][0]["parts"]), "the words are marked where they were found")
        for q, want in (('"rent is 900"', ["lease.txt"]), ("pounds -rent", ["invoice.md"]), ("filetype:md pounds", ["invoice.md"]),
                        ("lease OR invoice type:document", ["invoice.md", "lease.txt"]), ("intitle:invoice", ["invoice.md"])):
            st, v = get(app, "/api/search/all", q=q, quiet=1)
            check(st == 200 and sorted(names(v)) == want, f"{q}: {names(v)}")
        st, v = get(app, "/api/search/all", q="pounds", filetype="txt", quiet=1)
        check(names(v) == ["lease.txt"] and v["chips"], f"a tool narrows, and is shown: {v['chips']}")
        st, v = get(app, "/api/search/all", q="pounds", tab="nonsense")
        check(st == 400 and "tab" in v["error"], f"a tab that isn't there is said: {v}")
        st, v = get(app, "/api/search/all", q="how much is the rent?", quiet=1)
        check(names(v) == ["lease.txt"] and v.get("any") is True, f"a question with no file that has every word finds files with some: {names(v)}")
        # the file with every word may only be near the answer: those with some of them are there too
        st, v = get(app, "/api/search/all", q="how much is the lease rent each month?", quiet=1)
        check(names(v)[:1] == ["lease.txt"], f"the file that says most of it is first: {names(v)}")
        # said in plain words: read as operators, and never at the cost of finding nothing
        st, v = get(app, "/api/search/all", q="documents about rent", quiet=1)
        check(names(v) == ["lease.txt"] and v.get("read") == "rent type:document" and v["q"] == "documents about rent", f"documents about rent: {v.get('read')} {names(v)}")
        chip = v["chips"][0]
        check(chip["label"] == "Documents" and "type:" not in chip["without"], f"what was read is a chip that comes off: {chip}")
        st, w = get(app, "/api/search/all", q=chip["without"], quiet=1)
        check("read" not in w, "and stays off")
        st, v = get(app, "/api/search/all", q="biggest documents about pounds", quiet=1)
        sizes = [f.stat().st_size for n in names(v) for f in [docs / n]]
        check(len(sizes) == 2 and sizes == sorted(sizes, reverse=True) and v["sort"] == "largest", f"biggest first: {names(v)} {sizes}")
        st, v = get(app, "/api/search/all", q="big videos about rent", quiet=1)
        check("read" not in v, f"read that way it finds nothing, so it's the words as typed: {names(v)}")
        ref = next(r["ref"] for r in found["results"] if r["name"] == "lease.txt")
        st, v = app.api("POST", f"/api/resources/{ref}/tags", {"add": ["flat"]})
        check(st == 200, f"the lease is tagged ({st} {str(v)[:120]})")
        v = get(app, "/api/search/all", q="rent", quiet=1)[1]
        lease = next(r for r in v["results"] if r["ref"] == ref)
        check(lease["labels"] == [{"kind": "tag", "name": "flat", "href": "/tags/flat"}], f"its tag is on it: {lease['labels']}")
        st, v = get(app, "/api/search/compose", all="rent", none="pets", filetype="pdf", person="Ali")
        check(v["q"] == "rent -pets person:Ali filetype:pdf", f"Advanced search writes the search: {v['q']}")
        st, v = get(app, "/api/search/language")
        check(len(v["operators"]) > 10 and v["tabs"], "the operators are listed for the page")
        st, v = get(app, "/api/search/complete", q="bud")
        check(st == 200 and "budget" in json.dumps(v), f"suggestions: {json.dumps(v)[:160]}")

        # the AI answer
        n = len(SEEN["model"])
        st, v = get(app, "/api/search/answer", q="lease")
        check(v["status"] == "not_a_question" and len(SEEN["model"]) == n, "a word to find isn't sent to the model")
        SAYS["slow"] = 0.05
        ev = stream(app, "how much is the rent?")
        kinds = [e["type"] for _, e in ev]
        end = ev[-1][1]
        check(kinds[:2] == ["reading", "sources"] and kinds.count("text") > 3 and kinds[-1] == "end", f"it's streamed: {kinds}")
        check(ev[-1][0] - ev[2][0] > 0.2, "the words come as they're written, not at the end")
        check(end["status"] == "done" and end["cited"] == [1] and "[9]" not in end["answer"], f"only real sources are cited: {end}")
        first = ev[1][1]["sources"][0]
        check(first["name"] == "lease.txt" and first["href"].startswith("/resource/x"), f"source 1 is the lease: {first['name']}")
        check(end["model"]["local"] is True, "it says the model is on this computer")
        sent = SEEN["model"][-1]["messages"][1]["content"]
        check("900 pounds a month" in sent, "the model was given the passage")
        st, v = get(app, "/api/search/answer", q="lease", ask=1)
        check(v["status"] == "done" and v["sources"], "Answer this works on any search, as plain JSON too")
        SAYS["slow"], SEEN["left"] = 0.3, False
        SAYS["answer"] = " ".join(["word"] * 60)
        stream(app, "how long is the lease?", stop_after=4)
        until("the model to be left alone", lambda: SEEN.get("left"), bool, 30)
        check(SEEN["left"], "closing the page stops the model")
        SAYS["slow"], SAYS["answer"] = 0.0, "NO ANSWER"
        st, v = get(app, "/api/search/answer", q="who won the lease match?")
        check(v["status"] == "cant_say" and v["message"], f"no answer in the files is said: {v.get('message')}")

        if os.environ.get("UI", "1") != "0":
            pages(app)

        # the web
        st, v = get(app, "/api/search/web", q="lease law")
        check(v["state"] == "off" and not SEEN["web"], "the web is off until turned on")
        st, s = app.api("GET", "/api/ask/settings")
        s = s["settings"]
        s["search"]["web"] = True
        s["web"]["searxng"] = {"enabled": True, "url": at, "user": "ali"}
        st, v = app.api("PUT", "/api/ask/settings", {"settings": s, "secrets": {"searxng_password": "invented"}})
        check(st == 200 and v["secrets"]["searxng_password"] is True and "invented" not in json.dumps(v), "the password isn't shown again")
        st, v = get(app, "/api/search/web", q='"lease law" person:Ali tag:home folder:Work in:Taxes site:example.org -pets', when="year")
        got = SEEN["web"][-1]
        check(v["state"] == "found" and v["results"][0]["site"] == "example.org", f"web results: {v['state']} {v['message']}")
        check(got["q"]["q"] == '"lease law" site:example.org -pets' and got["q"]["time_range"] == "year",
              f"only the words and the web's operators are sent: {got['q']}")
        check(base64.b64decode(got["auth"].split()[1]) == b"ali:invented", "it signs in")
        n = len(SEEN["web"])
        st, v = get(app, "/api/search/web", q="person:Ali")
        check(v["state"] == "nothing_to_ask" and len(SEEN["web"]) == n, "a search of the archive alone isn't sent")
        SAYS["web"] = (403, "Forbidden")
        st, v = get(app, "/api/search/web", q="lease law")
        check(v["state"] == "not_for_apps" and len(v["links"]) == 2, f"a server that refuses apps is said, with links to open: {v['message']}")
        st, _ = base.http("GET", f"http://127.0.0.1:{app.port}/api/search/answer?q=what+is+the+rent")
        check(st in (401, 403), f"no answers without signing in ({st})")

        if os.environ.get("OWN_MODEL") == "1":
            app.stop()
            app.env["FUSION_MODEL_DOWNLOAD"] = "1"
            app.start()
            app.api("POST", "/api/settings", {"ai_provider": "fusion", "ai_base_url": "", "ai_model": ""})
            until("the model to download and start", lambda: get(app, "/api/search/answer", q="how much is the rent?")[1],
                  lambda v: v["status"] != "getting_ready", 400, 5)
            for q in ("how much is the rent a month?", "when does the lease start?", "who is the caterer?", "kitna kiraya hai lease mein?",
                      "what is the wifi password?"):
                t = time.time()
                ev = stream(app, q)
                first = next((x for x, e in ev if e["type"] == "text"), None)
                end = ev[-1][1]
                print(f"     {q}\n       {end.get('status')} {end.get('answer') or end.get('message')} cited {end.get('cited')}"
                      f" (first words after {first - t if first else 0:.1f} s, done {time.time() - t:.1f} s) {end.get('model')}")
                if q.startswith("how much"):
                    check(end["status"] == "done" and "900" in end["answer"], "Fusion's own model answers from the lease")
    finally:
        app.stop()
        fake.shutdown()
        if os.environ.get("KEEP") != "1":
            shutil.rmtree(base.WORK, ignore_errors=True)
    print(f"{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    for f in base.FAILS:
        print("FAIL", f)
    return 1 if base.FAILS else 0


if __name__ == "__main__":
    sys.exit(main())
