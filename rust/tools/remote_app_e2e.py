"""Fusion itself through a Cloudflare tunnel, behind its sign-in (ADR-140), with the real app and a real browser: the
settings page opens it (username, Make one for me, Save, Get an address), a browser elsewhere signs in and uses the
app, event streams arrive as they happen, nothing answers without a session, and a sign-out from the settings page
ends it at once. The tunnel is the stand-in cloudflared (rust/mcp/examples/fake_cloudflared.rs); in front of it, this
script is Cloudflare's edge: https with a certificate of its own, and the headers the edge adds.

A new, empty home: no recordings, nothing real.

    cargo test --release        (in rust/mcp: it builds the stand-in)
    cargo build --release       (in rust/app)
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/remote_app_e2e.py     (needs Playwright and /usr/bin/google-chrome)

Its work (home, logs, screenshots) is rust/app/target/remote-app-e2e, removed at the end unless KEEP=1."""
import json
import os
import shutil
import socket
import ssl
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CHROME = os.environ.get("CHROME") or ("/usr/bin/google-chrome" if sys.platform != "darwin" else
                                       "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
RELEASE = ROOT / "rust/app/target/release"
RUST, FAKE = RELEASE / "fusion", RELEASE / "examples/fake_cloudflared"
WORK = ROOT / "rust/app/target/remote-app-e2e"
API, MCP, UI, EDGE = 18970, 18971, 18972, 18973
OPEN = urllib.request.build_opener(urllib.request.ProxyHandler({}))
FAILS = []


def check(ok, what):
    print(("PASS " if ok else "FAIL ") + what, flush=True)
    if not ok:
        FAILS.append(what)


def wait(what, ok, seconds=30):
    end = time.time() + seconds
    while time.time() < end:
        v = ok()
        if v:
            return v
        time.sleep(0.2)
    check(False, f"{what} (waited {seconds}s)")
    return None


def http(method, url, headers=None, body=None):
    req = urllib.request.Request(url, method=method, headers=headers or {},
                                 data=None if body is None else json.dumps(body).encode())
    try:
        with OPEN.open(req, timeout=30) as r:
            return r.status, r.read().decode(), dict(r.headers)
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode(), dict(e.headers)
    except OSError as e:
        return 0, str(e), {}


class Edge:
    """https on this machine, sent on to the stand-in cloudflared as Cloudflare's edge would."""

    def __init__(self):
        cert, key = WORK / "cert.pem", WORK / "key.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=edge",
                        "-keyout", str(key), "-out", str(cert)], check=True, capture_output=True)
        self.tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        self.tls.load_cert_chain(cert, key)
        self.listener = socket.create_server(("127.0.0.1", EDGE))
        self.to = None  # the running tunnel's port
        threading.Thread(target=self.run, daemon=True).start()

    def run(self):
        while True:
            c, _ = self.listener.accept()
            threading.Thread(target=self.one, args=(c,), daemon=True).start()

    def one(self, c):
        try:
            c = self.tls.wrap_socket(c, server_side=True)
            head = b""
            while b"\r\n\r\n" not in head:
                more = c.recv(65536)
                if not more:
                    return
                head += more
            head, rest = head.split(b"\r\n\r\n", 1)
            lines = [x for x in head.split(b"\r\n") if not x.lower().startswith(b"connection:")]
            lines += [b"X-Forwarded-Proto: https", b"CF-Connecting-IP: 203.0.113.9", b"Connection: close"]
            up = socket.create_connection(("127.0.0.1", self.to))
            up.sendall(b"\r\n".join(lines) + b"\r\n\r\n" + rest)
            # (one request a connection, so what's left of the body and the answer go their own ways)
            c.settimeout(0.05)
            up.settimeout(0.05)
            quiet = time.time()
            while time.time() - quiet < 60:
                for a, b in ((c, up), (up, c)):
                    try:
                        data = a.recv(65536)
                    except (TimeoutError, ssl.SSLWantReadError):
                        continue
                    if not data:
                        return
                    b.sendall(data)
                    quiet = time.time()
        except OSError:
            pass
        finally:
            c.close()


def tunnel_port():
    path = WORK / "bin/record"
    lines = path.read_text().splitlines() if path.is_file() else []
    return int(lines[-1].split("edge=")[1].split()[0]) if lines else None


def run(play, token, edge):
    local = {"Authorization": f"Bearer {token}", "X-Fusion": "1", "Content-Type": "application/json"}
    api = lambda m, p, b=None: http(m, f"http://127.0.0.1:{API}{p}", local, b)
    b = play.chromium.launch(executable_path=CHROME,
                             args=["--no-sandbox", "--no-proxy-server", "--host-resolver-rules=MAP *.trycloudflare.com:443 127.0.0.1:%d" % EDGE])
    # cloudflared's stand-in, not the real edge
    st, v, _ = api("PUT", "/api/mcp/settings", {"settings": {"enabled": False, "port": MCP, "tunnel": "off", "connector": "cloudflared"}})
    check(st == 200, f"the tunnel is cloudflared's stand-in ({st})")

    # at home: the settings page opens it
    home = b.new_context(viewport={"width": 1280, "height": 900}, device_scale_factor=2)
    home.add_cookies([{"name": "fusion_token", "value": token, "url": f"http://127.0.0.1:{UI}"}])
    p = home.new_page()
    errors = []
    p.on("pageerror", lambda e: errors.append(str(e)))
    p.goto(f"http://127.0.0.1:{UI}/settings#mcp-settings")
    p.get_by_role("switch", name="Open Fusion to the internet, with a sign-in").wait_for(timeout=30000)
    st, _, _ = api("PUT", "/api/remote-app", {"settings": {"enabled": True}})
    check(st == 400, "it can't be opened without a way to sign in")
    p.get_by_text("Open Fusion to the internet, with a sign-in").click()
    p.get_by_role("textbox", name="Username", exact=True).fill("ali")
    p.get_by_role("button", name="Make one for me").click()
    password = p.get_by_role("textbox", name="Password", exact=True).input_value()
    check(len(password) == 23, "a password made for you")
    p.get_by_text("Open Fusion from anywhere").first.scroll_into_view_if_needed()
    p.screenshot(path=str(WORK / "settings-form.png"))
    p.get_by_role("button", name="Save the sign-in").click()
    p.get_by_role("button", name="Get an address").click(timeout=15000)
    v = wait("an address", lambda: (lambda x: x if x.get("address") else None)(json.loads(api("GET", "/api/remote-app")[1])))
    if not v:
        return
    at, name = v["address"], v["address"].removeprefix("https://")
    edge.to = tunnel_port()
    p.get_by_text(at, exact=True).first.wait_for(timeout=15000)
    check(True, "the settings page shows the address")
    check(password not in json.dumps(v) and "argon2" not in json.dumps(v), "the password isn't told again")

    # elsewhere
    away = b.new_context(ignore_https_errors=True, viewport={"width": 1280, "height": 900}, device_scale_factor=2)
    q = away.new_page()
    q.on("pageerror", lambda e: errors.append(str(e)))
    q.goto(f"{at}/people")
    check(q.url.startswith(f"{at}/signin?next=") and q.title() == "Sign in to Fusion", f"a stranger gets the sign-in page ({q.url})")
    q.screenshot(path=str(WORK / "signin.png"))
    q.get_by_label("Username").fill("ali")
    q.get_by_label("Password").fill("not this one")
    q.get_by_role("button", name="Sign in").click()
    q.get_by_text("don't match").wait_for()
    check(True, "a wrong password is told so")
    q.get_by_label("Username").fill("ali")
    q.get_by_label("Password").fill(password)
    q.get_by_role("button", name="Sign in").click()
    q.wait_for_url(f"{at}/people")
    q.get_by_role("button", name="Appearance and account").wait_for(timeout=30000)
    check(True, "signed in, on the page asked for, the app drawn")
    q.wait_for_timeout(1500)
    q.screenshot(path=str(WORK / "app-away.png"))
    names = {c["name"]: c for c in away.cookies(at)}
    s = names.get("__Host-fusion_session", {})
    check(set(names) == {"__Host-fusion_session"} and s.get("httpOnly") and s.get("secure"), f"only its own cookie ({sorted(names)})")
    got = q.evaluate("""async () => {
        let js = document.querySelector('script[src]').src;
        let one = async (u, o) => { let r = await fetch(u, o); return [r.status, r.headers.get('cache-control')]; };
        return {js: await one(js), info: await one('/api/info'), token: await one('/api/mcp/token'),
                change: await one('/api/remote-app', {method: 'PUT', headers: {'X-Fusion': '1'}, body: '{}'}),
                forged: await one('/api/pages', {method: 'POST', body: '{}'})};
    }""")
    check(got["js"][0] == 200 and got["js"][1].startswith("private"), f"the app's files, never for a shared cache ({got['js']})")
    check(got["info"][0] == 200 and got["token"][0] == 403 and got["change"][0] == 403 and got["forged"][0] == 403,
          f"the API answers; the door can't be changed from outside ({got})")
    ms = q.evaluate("""() => new Promise(ok => {
        let t = performance.now(), e = new EventSource('/api/events');
        e.onopen = () => { e.close(); ok(performance.now() - t); };
        setTimeout(() => ok(-1), 15000);
    })""")
    check(0 <= ms < 5000, f"event streams open through the tunnel ({ms:.0f} ms)")
    q.goto(f"{at}/settings#mcp-settings")
    q.get_by_text("You’re signed in from elsewhere").wait_for(timeout=30000)
    check(True, "its settings say where to change it")

    # without the session: nothing
    for path in ("/api/info", "/", "/assets/x.js", "/iiif/1/manifest"):
        st, text, _ = http("GET", f"http://127.0.0.1:{MCP}{path}", {"Host": name, "Authorization": f"Bearer {token}"})
        check(st == 401 and "signin" in text, f"no session, no {path} ({st})")
    st, _, _ = http("POST", f"http://127.0.0.1:{MCP}/mcp", {"Host": name}, {})
    check(st == 404, f"the MCP server is still off ({st})")
    st, _, _ = http("GET", f"http://127.0.0.1:{API}/api/info", {"Host": name, "Authorization": f"Bearer {token}"})
    check(st == 403, f"the API itself refuses a tunnel's name ({st})")

    # and signed out from home: at once
    p.reload()
    p.get_by_role("button", name="Sign out ali").click(timeout=30000)
    wait("the session ended", lambda: not json.loads(api("GET", "/api/remote-app")[1])["sessions"])
    q.goto(f"{at}/people")
    check("/signin" in q.url, "signed out from home, the other browser is out")
    q.get_by_label("Username").fill("ali")
    q.get_by_label("Password").fill(password)
    q.get_by_role("button", name="Sign in").click()
    q.wait_for_url(f"{at}/people")
    q.get_by_role("button", name="Appearance and account").click(timeout=30000)
    q.get_by_role("menuitem", name="Sign out").click()
    q.wait_for_url(f"{at}/signin**")
    check(True, "Sign out in the app ends at the sign-in page")
    phone = b.new_context(ignore_https_errors=True, viewport={"width": 390, "height": 844}, device_scale_factor=2, color_scheme="dark")
    r = phone.new_page()
    r.goto(f"{at}/")
    r.screenshot(path=str(WORK / "signin-phone.png"))
    wide = r.evaluate("document.documentElement.scrollWidth")
    check(wide <= 390, f"the sign-in page fits a phone ({wide})")
    check(not errors, f"no page errors {errors[:3]}")
    log = (WORK / "app.log").read_text()
    check(password not in log and s.get("value", "?") not in log, "no password or session in the log")
    b.close()


def main():
    from playwright.sync_api import sync_playwright
    for f in (RUST, FAKE):
        if not f.is_file():
            raise SystemExit(f"build it first: {f}")
    shutil.rmtree(WORK, ignore_errors=True)
    (WORK / "bin").mkdir(parents=True)
    (WORK / "home").mkdir()
    os.symlink(FAKE, WORK / "bin/cloudflared")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("FUSION_", "PYTTS_")) and "proxy" not in k.lower()} | {"FUSION_EASE": "off"}
    env.update(HOME=str(WORK / "home"), FUSION_HOME=str(WORK / "home"), FUSION_CACHE=str(WORK / "cache"),
               PATH=f"{WORK / 'bin'}:{env.get('PATH', '')}")
    log = open(WORK / "app.log", "a")
    start = lambda *a: subprocess.Popen([str(RUST), *a], env=env, cwd=str(WORK), stdout=log, stderr=subprocess.STDOUT)
    procs = [start("api", "--port", str(API))]
    try:
        tok = WORK / "home/web.token"
        wait("the app", lambda: tok.is_file() and http("GET", f"http://127.0.0.1:{API}/api/info",
                                                       {"Authorization": f"Bearer {tok.read_text().strip()}"})[0] == 200, 60)
        procs.append(start("ui", "--port", str(UI), "--api", f"http://127.0.0.1:{API}"))
        wait("the web app", lambda: http("GET", f"http://127.0.0.1:{UI}/")[0] == 200, 30)
        with sync_playwright() as play:
            run(play, tok.read_text().strip(), Edge())
    finally:
        for p in procs:
            p.terminate()
        for p in procs:
            try:
                p.wait(30)
            except subprocess.TimeoutExpired:
                p.kill()
        if not os.environ.get("KEEP"):
            shutil.rmtree(WORK, ignore_errors=True)
    print(f"{len(FAILS)} failed" if FAILS else "all passed")
    sys.exit(1 if FAILS else 0)


main()
