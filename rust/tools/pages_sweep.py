"""Every page of the web app, opened in headless Chromium against the real app (rust/app/target/release/fusion) on a
copy of the fixture's home, with nothing made first: a fresh install's view of each page.

It opens each top-level page, every tab on it (role=tab), and every in-app link it finds on the way (one address per
shape, e.g. one /people/<name>), and fails a page that shows "That didn't work", throws, logs a console error, or gets
an error answer (4xx/5xx) from /api that the page didn't ask to be told about. A dataset that isn't made yet (e.g.
prefer-sft before the first pick on Better answer?) must show as empty, not as an error.

Run after `npm --prefix web run build` and `cargo build --release` in rust/app:
    python3 rust/tools/pages_sweep.py
TELL=1 prints each page as it opens. Its work is rust/app/target/pages-sweep (or PAGES_SWEEP_WORK); KEEP=1 keeps it. SHOTS=1 saves a screenshot of every
page that failed. CHROME names the browser (default: Playwright's Chromium)."""
import os
import re
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import flows_e2e as fe  # noqa: E402  (its App, setup, http and checks)

fe.WORK = Path(os.environ.get("PAGES_SWEEP_WORK") or fe.ROOT / "rust/app/target/pages-sweep")
CHROME = os.environ.get("CHROME") or next(
    (str(p) for p in Path("/opt/pw-browsers").glob("chromium-*/chrome-linux*/chrome")), "/usr/bin/google-chrome" if sys.platform != "darwin" else
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")

# every fixed address App.tsx routes (the ones with a part in them are found as links, or named in MORE)
PAGES = [
    "/", "/find", "/find?q=budget", "/find?tab=pictures", "/find/advanced", "/find/folders", "/find/folders?q=tide", "/more", "/dashboard", "/search", "/resources", "/resources?tab=all", "/files", "/files?view=starred", "/files?view=shared", "/files?view=trash", "/collections", "/notes", "/notes/all", "/notes/all?sort=title&starred=1", "/notes/templates", "/notes/trash", "/people", "/faces", "/same", "/benchmarks", "/prefer", "/rank", "/make-data",
    "/playground", "/tags", "/approvals", "/graph", "/ask", "/chats", "/chats?do=import-chats", "/watch", "/nodes", "/workflows", "/workflows/runs",
    "/workflows/hooks", "/workflows/dashboard", "/workflows/compare", "/workflows/events", "/datasets",
    "/datasets/topics", "/datasets/refine", "/datasets/tune", "/storage", "/storage/email", "/storage/ocr", "/storage/meaning", "/storage/home", "/storage/places", "/sandboxes", "/functions", "/system", "/system/backups",
    "/duplicates", "/scenes", "/make", "/share", "/settings", "/settings/music", "/settings/apps", "/settings/notifications", "/settings/use", "/settings/passwords", "/settings/export", "/settings/plugins", "/plugin-pages",
    "/homes", "/homes/needs", "/homes/review", "/todos", "/agents", "/agents/new", "/briefing", "/feeds", "/feeds?show=all", "/briefing?when=morning", "/briefing?when=evening", "/calendar", "/calendar?day=2027-01-15", "/calendar?view=month", "/calendar?view=year", "/calendar?view=schedule", "/kinds", "/kinds/needs", "/kinds/relations", "/day", "/day/2024-03-02",
    "/review", "/games", "/capture", "/capture/record", "/capture/live", "/check", "/check?tab=compare", "/check?tab=photo", "/check?tab=tone", "/check?tab=draw", "/capture/new", "/send", "/send?url=https://example.org/kitchen&title=Kitchen", "/capture/screen", "/capture/email", "/capture/phone", "/capture/photos", "/capture/notes", "/data", "/data?source=library&table=recordings", "/data?source=library&sql=SELECT%201", "/teach", "/models", "/train-agent", "/learning", "/capture/google-photos", "/photos", "/photos?show=people",
    "/people?show=unnamed", "/people?show=voices", "/people?show=text", "/people?view=table", "/catch-up", "/family", "/contacts", "/contacts/same", "/contacts/deleted", "/contacts/books", "/papers", "/review?part=papers", "/make-data?tab=prompts", "/apps", "/capture/browser", "/capture/browser?ask=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef&name=Chrome", "/clips",
    "/resources?tab=all&kind=audio", "/resources?tab=all&kind=pdf", "/resources?tab=all&view=grid", "/resources?tab=all&view=table", "/resources?tab=all&view=timeline",
    "/settings/all", "/settings/account", "/settings/phones", "/settings/sync", "/settings/mesh", "/settings/looks", "/settings/speech", "/settings/models", "/settings/costs", "/settings/search",
    "/settings/assistant", "/settings/map", "/settings/computer", "/settings/files", "/settings/connected", "/settings/privacy",
    "/dictionary", "/dictionary/ideas", "/dictionary/writing", "/clipboard", "/noticed", "/try", "/inbox", "/inbox?show=all", "/inbox?view=important", "/inbox?view=starred", "/inbox?view=sent", "/inbox?view=drafts", "/inbox?view=trash", "/inbox?compose=1", "/search?type=email", "/search?type=documents",
]
# datasets other pages link to before they exist, and a made-up one: each must show as empty
MORE = ["/datasets/prefer-sft", "/datasets/prefer-dpo", "/datasets/same-faces", "/datasets/no-such-dataset"]
# an address's shape: digits, and the part after a known list page, become a placeholder
SHAPE = re.compile(r"^/(file|resource|collections|people|tags|notes|graph/node|workflows/runs|flows/runs|workflows|datasets/topic|datasets/make|datasets|flows)/[^/?#]+")
# answers a page asks for knowing they may fail (it shows something else then): (path pattern, status)
EXPECTED = [
    (r"^/api/same/pairs", 400),  # Same or not? with nothing to compare yet: it shows why, as "Nothing to judge yet"
    (r"^/api/datasets/[^/?]+$", 404),  # a dataset not made yet: the page says there's nothing in it yet
    (r"^/api/files/\d+/cover$", 404),  # a recording with no cover: the music list shows an empty square
]


def shape(path):
    m = SHAPE.match(path)
    base = path.split("?")[0].split("#")[0]
    return re.sub(r"/\d+", "/N", (f"/{m.group(1)}/X" + base[m.end():]) if m else base)


# a plugin with one node of each kind and a setting of each type, so Settings › Plugins has all it can draw
PLUGIN = """id: sweep-check
name: Sweep check
version: 0.1.0
description: One node of each kind, for pages_sweep.
permissions: {network: [api.example.org, mcp.example.org]}
settings:
  word: {type: string, default: Hello, label: Word}
  key: {type: secret, label: Key}
  many: {type: number, default: 3, label: How many}
  loud: {type: boolean, default: true, label: Loud}
  size: {type: choice, default: small, label: Size, choices: [small, large]}
nodes:
  - {id: runs, role: extract, title: Runs a program, exec: ["true"], inputs: {resource: Resource}, outputs: {text: Text}}
  - {id: tool, role: derive, title: Runs a tool, cli: {argv: ["true", "--all"]}, inputs: {word: Text}, outputs: {text: Text}}
  - {id: asks, role: derive, title: Asks a site, http: {method: GET, url: "https://api.example.org/a", outputs: {text: /a}}, inputs: {word: Text}, outputs: {text: Text}}
  - {id: server, role: derive, title: Asks a server, mcp: {url: "https://mcp.example.org/mcp", tool: fetch}, inputs: {word: Text}, outputs: {text: Text}}
hooks:
  - {events: [resource.added], run: runs}
"""


def add_plugin(home):
    d = home / "plugins" / "sweep-check"
    d.mkdir(parents=True)
    (d / "plugin.yml").write_text(PLUGIN)


def discovered(app):
    """The pages of what the fixture has: every workflow (its page and its canvas), a person, a collection, a
    resource."""
    out = []
    flows = (app.api("GET", "/api/flows")[1] or {}).get("flows", [])
    for f in flows:
        out += [f"/workflows/{f['id']}", f"/workflows/{f['id']}/edit"]
    # a run or two (they may fail here, with no models: a failed run's page is a page too)
    for f in [f for f in flows if f["id"] in ("transcription", "loop-example", "pictures")]:
        run = (app.api("POST", f"/api/flows/{f['id']}/runs", {"scope": {"by": "all"}})[1] or {}).get("run")
        if run:
            out.append(f"/workflows/runs/{run}")
    voices = (app.api("GET", "/api/voices")[1] or {}).get("voices", [])
    out += [f"/people/{v['name']}" for v in voices[:2] if v.get("name")]
    cols = app.api("GET", "/api/collections")[1]
    out += [f"/collections/{c['id']}" for c in (cols if isinstance(cols, list) else [])[:2]]
    # a topic's page, and a dataset made about it waiting at its first step (its grounded data to look over)
    topics = (app.api("GET", "/api/topic-data/topics?limit=1")[1] or {}).get("topics", [])
    if topics:
        out.append(f"/datasets/topic/{topics[0]['ref']}")
        run = ((app.api("POST", "/api/topic-data/runs", {"topics": [topics[0]["ref"]]})[1] or {}).get("run") or {})
        if run.get("id"):
            out.append(f"/datasets/make/{run['id']}")
    res = (app.api("GET", "/api/resources?limit=3")[1] or {}).get("resources", [])
    out += [f"/resource/{r['ref']}" for r in res if r.get("ref")]
    return out


def sweep(page, base, more=()):
    problems = {}
    seen_shapes, queue, done = set(), list(PAGES) + MORE + list(more), set()
    state = {"page": None, "errs": []}

    def note(what):
        if state["page"] is not None:
            state["errs"].append(what)

    page.on("pageerror", lambda e: note(f"throws: {e}"))
    page.on("console", lambda m: m.type == "error" and not m.text.startswith("Failed to load resource") and note(f"console: {m.text[:300]}"))

    def answered(r):
        u = r.url
        if "/api/" not in u or r.status < 400:
            return
        path = u.split(base, 1)[-1]
        if any(re.search(p, path) and r.status == s for p, s in EXPECTED):
            return
        try:
            body = r.text()[:200]
        except Exception:  # noqa: BLE001 (a body gone with the page)
            body = ""
        note(f"{r.request.method} {path} -> {r.status} {body}")

    page.on("response", answered)
    while queue:
        path = queue.pop(0)
        if path in done:
            continue
        done.add(path)
        state["page"], state["errs"] = path, []
        if os.environ.get("TELL"):
            print(f"{time.strftime('%H:%M:%S')} {path}", flush=True)
        try:
            page.goto(base + path, wait_until="networkidle", timeout=30000)
        except Exception as e:  # noqa: BLE001
            state["errs"].append(f"didn't load: {e}")
        page.wait_for_timeout(700)
        shown = page.get_by_text("That didn't work").count()
        if path in MORE and page.get_by_text(re.compile(r"^Nothing in .* yet$")).count() == 0:
            state["errs"].append("a dataset not made yet isn't shown as empty")
        if shown:
            texts = page.locator("[role=alert], .spectrum-InlineAlert, div").filter(has_text="That didn't work").last.inner_text()
            state["errs"].append("shows: " + " ".join(texts.split())[:300])
        tabs = page.locator("[role=tab]")
        for i in range(min(tabs.count(), 12)):
            try:
                if tabs.count() <= i:
                    # (the last tab led to another page: back to this one for the rest)
                    page.goto(base + path, wait_until="networkidle", timeout=30000)
                t = tabs.nth(i)
                name = " ".join((t.inner_text(timeout=3000) or "").split())
                t.click(timeout=3000)
                page.wait_for_load_state("networkidle", timeout=15000)
                page.wait_for_timeout(400)
                if page.get_by_text("That didn't work").count() > shown:
                    state["errs"].append(f"tab {name!r} shows That didn't work")
                    shown = page.get_by_text("That didn't work").count()
            except Exception:  # noqa: BLE001 (a tab gone after the last click)
                pass
        for href in page.eval_on_selector_all("a[href^='/']", "as => as.map(a => a.getAttribute('href'))"):
            if href.startswith(("/api/", "/embed/", "//")) or href in done or href in queue:
                continue
            sh = shape(href)
            if sh not in seen_shapes:
                seen_shapes.add(sh)
                queue.append(href)
        if state["errs"]:
            problems[path] = list(dict.fromkeys(state["errs"]))
            if os.environ.get("SHOTS"):
                (fe.WORK / "shots").mkdir(exist_ok=True)
                page.screenshot(path=str(fe.WORK / "shots" / (re.sub(r"[^a-z0-9]+", "-", path.lower()).strip("-") or "home")) + ".png")
        state["page"] = None
    return done, problems


def main():
    if not (fe.ROOT / "web/dist/index.html").is_file():
        raise SystemExit("build the web app first: npm --prefix web run build")
    env = fe.setup()
    add_plugin(Path(env["PYTTS_HOME"]))
    app = fe.App(env)
    app.start()
    from playwright.sync_api import sync_playwright
    port = fe.free_port()
    web = subprocess.Popen([str(fe.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(fe.WORK), stdout=open(fe.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    base = f"http://127.0.0.1:{port}"
    try:
        took = app.api("GET", "/api/plugins")[1] or {}
        mine = next((p for p in took.get("plugins", []) if p["id"] == "sweep-check"), {})
        fe.check(len(mine.get("nodes", [])) == 4, f"the plugin with every kind of node is taken ({took.get('refused')})")
        fe.until("the web app answers", lambda: fe.http("GET", base + "/")[0], lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1500, "height": 950})
            page.goto(f"{base}/?token={app.token}", wait_until="networkidle")
            done, problems = sweep(page, base, discovered(app))
            b.close()
    finally:
        web.send_signal(signal.SIGINT)
        web.wait(timeout=30)
        app.stop()
    for path in sorted(done):
        fe.check(path not in problems, f"{path}" + (": " + " | ".join(problems[path]) if path in problems else ""))
    print(f"\n{len(done)} pages, {len(problems)} with errors")
    if not os.environ.get("KEEP") and not problems:
        shutil.rmtree(fe.WORK, ignore_errors=True)
    sys.exit(1 if problems else 0)


if __name__ == "__main__":
    main()
