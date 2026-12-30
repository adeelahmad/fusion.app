#!/usr/bin/env python3
"""Passwords from the person's own password manager (ADR-217), end to end with the real app, real managers and invented
logins: a KeePass file made by KeePassXC itself, Bitwarden's own `bw` signed in to a small invented server
(fake_bitwarden.py), and 1Password played by a script (its program needs a real account). Connected, unlocked, searched,
locked and removed in a real browser; signed in with, as a routine does (rust/logins/examples/sign_in.rs); refused
through the tunnel, a phone and for the assistant; and afterwards no password is in any file of the home, a log or a
page.

    PARITY_FIXTURES=~/scratch/fixtures BW=<path to bw> python3 rust/tools/logins_e2e.py   # KEEP=1 keeps the screenshots

Needs the release binary (with the web app built), Playwright and cryptography for Python, keepassxc-cli (apt-get install keepassxc), and for the
Bitwarden part `npm install @bitwarden/cli` in a folder of its own. Takes about a minute."""
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
import fake_bitwarden  # noqa: E402

base.WORK = Path(os.environ.get("LOGINS_E2E_WORK") or base.FIXTURES / "logins-e2e")
check, until = base.check, base.until
MASTER, WORD, SEED = "correct-horse-battery-4417", "s3cret-of-the-bakery-9920", "JBSWY3DPEHPK3PXP"
BANK = "the-banks-own-word-3105"
SECRETS = [MASTER, WORD, SEED, BANK]
BW = os.environ.get("BW") or shutil.which("bw")

XML = """<?xml version="1.0" encoding="UTF-8"?><KeePassFile><Meta><Generator>e2e</Generator><DatabaseName>Home</DatabaseName>
<MemoryProtection><ProtectPassword>True</ProtectPassword></MemoryProtection></Meta><Root><Group><UUID>AAAAAAAAAAAAAAAAAAAAAQ==</UUID>
<Name>Home</Name>{}</Group></Root></KeePassFile>"""


def entry(n, title, user, word, url, otp=""):
    more = f"<String><Key>otp</Key><Value>otpauth://totp/{title}:{user}?secret={otp}&amp;period=30&amp;digits=6</Value></String>" if otp else ""
    fields = "".join(f"<String><Key>{k}</Key><Value>{v}</Value></String>"
                     for k, v in (("Title", title), ("UserName", user), ("Password", word), ("URL", url)))
    return f"<Entry><UUID>AAAAAAAAAAAAAAAAAAAAA{n}==</UUID>{fields}{more}</Entry>"


def keepass(work):
    """A file as KeePassXC writes it (KDBX 4, Argon2)."""
    xml, at = work / "home.xml", work / "Home.kdbx"
    xml.write_text(XML.format(entry("g", "Bakery", "nadia", WORD, "https://www.bakery.example/login", SEED)
                              + entry("w", "Bank", "nadia@post.example", BANK, "bank.example")))
    subprocess.run(["keepassxc-cli", "import", "-p", str(xml), str(at)], input=f"{MASTER}\n{MASTER}\n", text=True,
                   check=True, capture_output=True, env={**os.environ, "QT_QPA_PLATFORM": "offscreen"})
    xml.unlink()
    return at


def bitwarden(work, env):
    """`bw`, signed in once as its owner would, to a server that isn't Bitwarden's."""
    server = fake_bitwarden.Server("nadia@post.example", MASTER, [
        {"id": "11111111-2222-4333-8444-555555555555", "name": "Bakery", "user": "nadia", "password": WORD, "totp": SEED,
         "sites": [("https://bakery.example", None), (".*", 4)]},
        {"id": "11111111-2222-4333-8444-555555555556", "name": "Vault", "user": "nadia", "password": BANK, "asks": True}])
    address, trusted = server.start(work)
    env.update(BITWARDENCLI_APPDATA_DIR=str(work / "bw"), NODE_EXTRA_CA_CERTS=str(trusted))
    (work / "bw").mkdir()
    own = {k: v for k, v in env.items() if k.lower() not in ("https_proxy", "http_proxy")}
    subprocess.run([BW, "config", "server", address], env=own, check=True, capture_output=True)
    subprocess.run([BW, "login", "nadia@post.example", "--passwordenv", "PW", "--raw"], env={**own, "PW": MASTER}, check=True, capture_output=True)
    subprocess.run([BW, "lock"], env=own, check=True, capture_output=True)


OP = """#!/bin/sh
case "$*" in
"account list --format json") echo '[{"email":"nadia@post.example","account_uuid":"ACC1"},{"email":"work@post.example","account_uuid":"ACC2"}]';;
"item list --categories Login --format json --account ACC2") echo '[{"id":"abc123","title":"Office","additional_information":"nadia","urls":[{"href":"https://office.example"}]}]';;
*) exit 1;;
esac
"""


def sign_in(env, home, manager, words, what, site):
    """What would be typed, or why nothing was."""
    p = subprocess.run([str(base.ROOT / "rust/app/target/release/examples/sign_in"), str(home), manager, words, what, site],
                       input=MASTER, env=env, text=True, capture_output=True, timeout=60)
    return p.stdout if p.returncode == 0 else f"refused: {p.stderr.strip()}"


def refusals(app):
    url = f"http://127.0.0.1:{app.port}/api/logins"
    for what, more in (("through the tunnel", {"x-fusion-via": "tunnel"}), ("from another device", {"x-forwarded-host": "192.168.1.7:8766"})):
        for path in ("", "/state", "/asks"):
            st = base.http("GET", url + path, None, {**app.headers(), **more})[0]
            check(st == 403, f"GET /api/logins{path} {what} is refused ({st})")
    check(base.http("GET", url, None, {})[0] == 401, "and without signing in")


def an_ai(app, manager):
    """The assistant points to a login and locks; it gets no password and no user name, and opens nothing."""
    url = f"http://127.0.0.1:{app.port}/api/logins"
    ai = {**app.headers(), "X-Fusion-Agent": "assistant"}

    def ask(method, path, body=None):
        return base.http(method, url + path, body, ai)
    check(ask("POST", f"/managers/{manager}/unlock", {"master": MASTER})[0] == 403, "the assistant can't unlock")
    st, said = ask("GET", "/point?q=bakery")
    check(st == 200 and "Home.kdbx" in said and "login:" not in said, "locked, it's told to ask the person")
    check(app.api("POST", f"/api/logins/managers/{manager}/unlock", {"master": MASTER})[0] == 200, "the person unlocks")
    st, said = ask("GET", "/point?site=https://bakery.example/login")
    check(st == 200 and f"login:{manager}/" in said, "the assistant gets a pointer for a site")
    check("nadia" not in said and not [s for s in SECRETS if s in said], "with no user name and no password")
    check(ask("GET", "/point?q=nadia")[1].count("login:") == 0, "and can't find one by its user name")
    check(ask("GET", "?q=bakery")[0] == 403 and ask("GET", "/state")[0] == 403, "nor read the person's own lists")
    check(ask("POST", "/lock", {})[0] == 200 and not any(m["open"] for m in app.api("GET", "/api/logins/state")[1]["managers"]), "it can lock")


def the_page(app, env, work, file, op):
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
            page = b.new_page(viewport={"width": 1440, "height": 1100}, device_scale_factor=2)
            page.set_default_timeout(20000)
            errors, heard = [], []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.on("response", lambda r: "/api/logins" in r.url and heard.append(r))
            page.goto(f"{site}/?token={app.token}", wait_until="load")
            page.get_by_role("link", name="Settings").first.wait_for()
            page.goto(f"{site}/settings/passwords", wait_until="load")
            page.get_by_role("heading", name="Passwords", exact=True).wait_for()
            page.wait_for_timeout(500)
            page.screenshot(path=str(work / "1-nothing-connected.png"))

            # KeePass
            page.get_by_role("button", name="Connect a KeePass file").click()
            page.get_by_label("Where the file is").fill(str(file))
            page.keyboard.press("Enter")
            box = page.get_by_label("Master password of Home.kdbx")
            box.fill("not-this-one")
            page.keyboard.press("Enter")
            page.get_by_text("That isn't the right master password.").wait_for()
            check(box.input_value() == "", "the box is emptied each time")
            box.fill(MASTER)
            page.keyboard.press("Enter")
            page.get_by_text("Unlocked", exact=True).wait_for()
            page.get_by_text("nadia · www.bakery.example").wait_for()
            page.get_by_label("Find a login").fill("bank")
            page.get_by_text("nadia · www.bakery.example").wait_for(state="hidden")
            check(page.get_by_text("nadia@post.example · bank.example").is_visible(), "a login is found by its name")
            page.wait_for_timeout(400)
            page.screenshot(path=str(work / "2-unlocked.png"))

            # Bitwarden's own program
            if BW:
                page.get_by_role("button", name="Connect Bitwarden").click()
                page.get_by_label("The program Fusion runs (bw)").fill(BW)
                page.keyboard.press("Enter")
                box = page.get_by_label("Master password of Bitwarden (nadia@post.example)")
                box.fill("not-this-one")
                page.keyboard.press("Enter")
                page.get_by_text("That isn't the right master password.").last.wait_for()
                box.fill(MASTER)
                page.keyboard.press("Enter")
                until("Bitwarden is unlocked", lambda: page.get_by_text("Unlocked", exact=True).count(), lambda n: n == 2, 20)
                page.get_by_label("Find a login").fill("vault")
                page.get_by_text("Asks you each time").wait_for()

            # 1Password, with two accounts to pick from
            page.get_by_role("button", name="Connect 1Password").click()
            page.get_by_label("The program Fusion runs (op)").fill(str(op))
            page.keyboard.press("Enter")
            page.get_by_role("button", name="work@post.example").click()
            page.get_by_role("button", name="Unlock in 1Password").click()
            until("1Password is unlocked", lambda: page.get_by_text("Unlocked", exact=True).count(), lambda n: n == 2 + bool(BW), 20)
            page.screenshot(path=str(work / "3-all.png"), full_page=True)

            page.get_by_role("button", name="Lock now").click()
            until("all are locked", lambda: page.get_by_text("Unlocked", exact=True).count(), lambda n: n == 0, 20)
            check(app.api("GET", "/api/logins?q=bakery")[1]["logins"] == [], "locked, nothing is found")

            # what waits, with an invented question (a routine asks it for real)
            manager = app.api("GET", "/api/logins/state")[1]["managers"][0]
            ask = {"id": 7, "needs": "allow", "asker_name": "Order bread", "manager": manager["id"], "manager_name": manager["name"],
                   "login_name": "Bakery", "user": "nadia", "place": "bakery.example", "is_app": False, "since": 0}
            asks = [ask, {**ask, "id": 8, "needs": "unlock", "login_name": "", "user": ""}, {**ask, "id": 9, "place": "com.example.Bread", "is_app": True}]
            state = {**app.api("GET", "/api/logins/state")[1], "asks": asks,
                     "allowed": [{"id": 1, "asker_name": "Order bread", "login_name": "Bakery", "user": "nadia", "place": "https://bakery.example", "since": 0, "last": None}]}
            said = []
            page.route("**/api/logins/state", lambda r: r.fulfill(json=state))
            page.route("**/api/logins/asks", lambda r: r.fulfill(json={"asks": asks}))
            page.route("**/api/logins/asks/*", lambda r: (said.append((r.request.url.split("/")[-1], r.request.post_data_json)), r.fulfill(json={**state, "asks": asks[1:]})))
            page.reload(wait_until="load")
            page.get_by_text("Let Order bread sign in at bakery.example?").wait_for()
            page.wait_for_timeout(500)
            page.screenshot(path=str(work / "4-waiting.png"), full_page=True)
            page.get_by_role("button", name="This time").first.click()
            until("the answer is sent", lambda: said, bool, 10)
            check(said == [("7", {"answer": "once"})], f"This time says once ({said})")
            page.unroute_all()

            phone = b.new_context(viewport={"width": 390, "height": 844}, device_scale_factor=3, is_mobile=True, has_touch=True)
            q = phone.new_page()
            q.goto(f"{site}/?token={app.token}", wait_until="load")
            q.wait_for_timeout(2000)
            q.goto(f"{site}/settings/passwords", wait_until="load")
            q.get_by_role("heading", name="Passwords", exact=True).wait_for()
            q.wait_for_timeout(800)
            q.screenshot(path=str(work / "5-narrow.png"), full_page=True)
            wide = q.evaluate("document.documentElement.scrollWidth - document.documentElement.clientWidth")
            check(wide <= 0, f"nothing runs off the side of a narrow window ({wide})")

            bodies = ""
            for r in heard:
                try:
                    bodies += r.text()
                except Exception:  # noqa: BLE001  (an answer of a page that's gone)
                    pass
            check(len(bodies) > 1000 and not [s for s in SECRETS if s in bodies], "no answer the page got has a secret in it")
            check(not errors, f"no page errors ({errors})")
            b.close()
    finally:
        web.terminate()
        web.wait(timeout=30)


def nothing_kept(home, work):
    n = 0
    for f in [*home.rglob("*"), *work.glob("*.log")]:
        if f.is_file() and not f.is_symlink():
            data = f.read_bytes()
            n += 1
            for s in SECRETS:
                if s.encode() in data:
                    check(False, f"{f} has a secret in it")
    check(n > 5, f"no password, master password or code's seed is in any of the home's {n} files and logs")


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    work = base.WORK
    subprocess.run(["cargo", "build", "--release", "--quiet", "--example", "sign_in"], cwd=base.ROOT / "rust/logins", check=True,
                   env={**os.environ, "CARGO_TARGET_DIR": str(base.ROOT / "rust/app/target")})
    home, env = base.make_home()
    file = keepass(work)
    op = work / "op"
    op.write_text(OP)
    op.chmod(0o755)
    if BW:
        bitwarden(work, env)
    else:
        print("     (no bw: the Bitwarden part is left out)")
    app = base.App(env, home)
    app.start()
    try:
        check(not (home / "logins.db").exists() and app.api("GET", "/api/logins/state")[0] == 200, "nothing is made before one is connected")
        refusals(app)
        the_page(app, env, work, file, op)
        # as a routine signs in, with each real manager
        managers = {m["kind"]: m["id"] for m in app.api("GET", "/api/logins/state")[1]["managers"]}
        for kind in ("keepass", *(["bitwarden"] if BW else [])):
            m = managers[kind]
            got = sign_in(env, home, m, "bakery", "password", "https://bakery.example/login")
            check(got == WORD, f"{kind}: the password is typed at its own site")
            code = sign_in(env, home, m, "bakery", "code", "https://bakery.example/login")
            check(len(code) == 6 and code.isdigit(), f"{kind}: and a one-time code")
            got = sign_in(env, home, m, "bakery", "password", "https://bakery.example.evil.test/")
            check(got.startswith("refused: Bakery is for") and WORD not in got, f"{kind}: and never at one that looks like it")
        an_ai(app, managers["keepass"])
        used = app.api("GET", "/api/logins/state")[1]["used"]
        check(len(used) == 3 * (1 + bool(BW)) and used[0]["ok"] is False and used[2]["ok"] is True, f"each use is on the list ({len(used)})")
        app.api("DELETE", f"/api/logins/managers/{managers['keepass']}")
        check(file.is_file() and len(app.api("GET", "/api/logins/state")[1]["managers"]) == len(managers) - 1, "removing one leaves its file")
    finally:
        app.stop()
    nothing_kept(home, work)
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
