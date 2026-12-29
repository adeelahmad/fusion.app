"""Search a folder where it is (ADR-191), in the real app and on the command line, on invented notes and code.

    python3 rust/tools/folders_e2e.py          the app must be built; the page needs Playwright (UI=0 leaves it out)

FUSION_CACHE_FROM=<a home with models/> copies the embedding model instead of downloading it. MEANING=0 leaves meaning out."""
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402
from search_e2e import until, up  # noqa: E402

base.WORK = Path(os.environ.get("FOLDERS_E2E_WORK") or base.FIXTURES / "folders-e2e")
check = base.check
FILES = {
    "src/tide.py": '''import math


def next_low_water(hour, period=12.4):
    """Hours until the sea stops going out."""
    phase = (hour % period) / period
    return (0.75 - phase) % 1 * period


def clearance(depth, draught, swell):
    return depth - draught - swell / 2
''',
    "src/mail.py": '''import time


def send(server, letter, tries=5):
    """Hand a letter over, waiting longer after each refusal."""
    for n in range(tries):
        if server.take(letter):
            return True
        time.sleep(2 ** n)
    return False
''',
    "notes/mooring.md": """# Mooring

Tie up on the north side of the quay, bow to the wind.

# Costs

The harbour asks 14 pounds a night, and the deposit for the key is 20 pounds.
""",
    "notes/bread.md": """# Sourdough

Flour, water and a spoon of starter. Fold four times and leave it overnight.
""",
    ".env": "HARBOUR_KEY=nothing\n",
    "server.pem": "harbour\n",
    "build/out.txt": "harbour\n",
    ".gitignore": "build/\n",
}


def ends(hits, *names):
    return [h["path"].split("/", 1)[1] for h in hits][:len(names)] == list(names)


def main():
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    if os.environ.get("FUSION_CACHE_FROM"):
        shutil.copytree(Path(os.environ["FUSION_CACHE_FROM"]) / "models", home / "models", dirs_exist_ok=True)
    boat = base.WORK / "boat"
    for n, t in FILES.items():
        (boat / n).parent.mkdir(parents=True, exist_ok=True)
        (boat / n).write_text(t)
    (boat / ".git").mkdir()
    before = sorted(str(p) for p in boat.rglob("*"))
    meaning = os.environ.get("MEANING", "1") != "0"
    app = base.App(env, home)
    app.start()
    try:
        find = lambda q, **more: app.api("POST", "/api/folders/search", {"q": q, **more})
        s, r = find("harbour", by="words")
        check(s == 400 and "Settings" in r["error"], f"with no folder picked it says where to add one: {r}")
        s, v = app.api("GET", "/api/ask/settings")
        v["settings"]["folders"] = [{"id": "", "path": str(boat), "label": "boat"}]
        s, r = app.api("PUT", "/api/ask/settings", {"settings": v["settings"]})
        s2, r2 = app.api("GET", "/api/folders")
        check(s == 200 and [f["label"] for f in r2["folders"]] == ["boat"], f"a folder is allowed: {r2}")
        s, r = find("harbour", by="words")
        check(s == 200 and ends(r["hits"], "notes/mooring.md") and len(r["hits"]) == 1, f"words, and never a key, a hidden file or what git ignores: {[h['path'] for h in r['hits']]}")
        h = r["hits"][0]
        check(h["heading"] == "Costs" and h["line"] == 5, f"the text under its heading, at its line: {h}")
        s, r = find(r"def \w+\(depth", pattern=True)
        check(ends(r["hits"], "src/tide.py"), "a pattern")
        s, r = find("(", pattern=True)
        check(s == 400, f"a pattern that can't be read is said: {r}")
        s, r = find("pounds", by="words", glob="*.py")
        check(r["hits"] == [], "only files like the ending")
        for bad in ("../", "/etc", "boat/../../"):
            s, r = find("harbour", by="words", folder=bad)
            check(s == 400, f"nothing outside the folder: {bad}: {r.get('error')}")
        s, _ = base.http("POST", f"http://127.0.0.1:{app.port}/api/folders/search", {"q": "harbour"})
        check(s in (401, 403), f"not without signing in ({s})")
        if meaning:
            app.api("POST", "/api/settings", {"embed_provider": "fastembed"})
            end = time.time() + 400
            while True:
                s, r = find("when does the tide turn", by="meaning")
                if s != 200 or time.time() > end or (r["left"] == 0 and not (r["reading"] or {}).get("going")):
                    break
                time.sleep(2)
            check(s == 200 and ends(r["hits"], "src/tide.py") and "next_low_water" in r["hits"][0]["text"], f"by meaning, a function by what it does: {json.dumps(r)[:300]}")
            for q, want in (("retry when the other side is busy", "src/mail.py"), ("what does a night cost", "notes/mooring.md"), ("baking", "notes/bread.md")):
                s, r = find(q, by="meaning")
                check(ends(r["hits"], want), f"{q}: {[(h['path'], h['line']) for h in r['hits']]}")
            s, r = find("history of the violin", by="meaning")
            print("     nothing about it:", [h["path"] for h in r["hits"]], r["closest"])
            check(not r["hits"] or r["closest"], "what has nothing to do with it isn't passed off as an answer")
            s, r = find("deposit for the key")
            check(ends(r["hits"], "notes/mooring.md") and r["hits"][0]["by"] == ["words", "meaning"], f"both at once: {r['hits'][0]['by'] if r['hits'] else r}")
            kept = b"".join(p.read_bytes() for p in (home / "lancedb").glob("folders.db*"))
            check(kept and b"bow to the wind" not in kept and b"next_low_water" not in kept, "no text of theirs is kept")
        check(sorted(str(p) for p in boat.rglob("*")) == before, "nothing was written in the folder")

        def grep(*a, cwd=boat):
            return subprocess.run([str(base.RUST), "grep", *a], env=app.env, cwd=cwd, capture_output=True, text=True, timeout=300)
        g = grep("--words", "harbour")
        check(g.returncode == 0 and g.stdout.startswith("notes/mooring.md:5-7"), f"fusion grep: {g.stdout[:80]!r} {g.stderr[:200]}")
        check(grep("--words", "zeppelin").returncode == 1 and grep("--pattern", "(").returncode == 2, "its exit codes are grep's")
        g = grep("--words", "--json", "--glob", "*.py", "letter", "src")
        check(g.returncode == 0 and json.loads(g.stdout)["hits"][0]["path"] == "src/mail.py", f"as JSON, in a folder inside: {g.stdout[:120]}")
        if meaning:
            g = grep("--meaning", "is there enough water under the keel")
            check(g.returncode == 0 and "src/tide.py:" in g.stdout and "(meaning)" in g.stdout, f"by meaning too: {g.stdout[:100]!r} {g.stderr[-200:]}")
        if os.environ.get("UI", "1") != "0":
            from playwright.sync_api import sync_playwright
            page_checks(app, env, sync_playwright)
    finally:
        app.stop()
    print(f"{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if not os.environ.get("KEEP") and not base.FAILS:
        shutil.rmtree(base.WORK)
    sys.exit(1 if base.FAILS else 0)


def page_checks(app, env, sync_playwright):
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=app.env,
                           cwd=str(base.WORK), stdout=open(base.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    try:
        until("the web app", lambda: up(port), bool, 30)
        in_pages(app, f"http://127.0.0.1:{port}", sync_playwright)
    finally:
        web.terminate()
        web.wait()


def in_pages(app, at, sync_playwright):
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=os.environ.get("CHROME") or next((c for c in ("/opt/pw-browsers/chromium", "/usr/bin/chromium") if os.path.exists(c)), None), args=["--no-proxy-server"])
        for name, w in (("computer", 1280), ("phone", 390)):
            page = b.new_context(viewport={"width": w, "height": 844}, device_scale_factor=2).new_page()
            errs = []
            page.on("pageerror", lambda e: errs.append(str(e)))  # noqa: B023
            page.goto(f"{at}/?token={app.token}")
            page.wait_for_url(lambda u: "token" not in u)
            page.goto(f"{at}/find/folders")
            page.get_by_label("What to look for").fill("deposit pounds")
            page.get_by_role("button", name="Search", exact=True).last.click()
            page.get_by_role("heading", name="boat/notes/mooring.md").wait_for()
            page.screenshot(path=base.WORK / f"{name}.png")
            check(page.evaluate("document.documentElement.scrollWidth - innerWidth") <= 0 and not errs, f"the page finds it on a {name} {errs}")
        b.close()


if __name__ == "__main__":
    main()
