"""DBpedia through a node (ADR-101), end to end: two Fusions on this machine linked as nodes, B with a stand-in
DBpedia Spotlight on its own network, A sending its name lookups to B. Checks that:

- A's lookup is answered by B's Spotlight over the node link (nothing goes to DBpedia's public servers);
- the answer is kept in A's cache (a second lookup sends nothing);
- B refuses to answer from a public address (its Spotlight set back to DBpedia's own);
- A can ask B's Spotlight VM how it is (`/service` with `on`), and says why it can't run one here (no sandbox).

Run from the repository root: `python3 -I rust/tools/dbpedia_node_e2e.py` (the release `fusion` built).
"""

import http.server
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RUST = ROOT / "rust/app/target/release/fusion"
WORK = Path(os.environ.get("DBPEDIA_NODE_E2E_WORK", Path.home() / "scratch/dbpedia-node-e2e"))


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


SPOTTED = []


class Spotlight(http.server.BaseHTTPRequestHandler):
    """A stand-in DBpedia Spotlight: links "Lahore" wherever it's in the text."""

    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        form = urllib.parse.parse_qs(self.rfile.read(n).decode())
        text = (form.get("text") or [""])[0]
        SPOTTED.append(text)
        res = []
        at = text.find("Lahore")
        if at >= 0:
            res.append({"@URI": "http://dbpedia.org/resource/Lahore", "@surfaceForm": "Lahore", "@offset": str(at),
                        "@types": "DBpedia:City,DBpedia:Place", "@similarityScore": "0.99", "@support": "1234"})
        body = json.dumps({"@text": text, "Resources": res}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass


class Node:
    def __init__(self, name, extra):
        self.name, self.port, self.node_port = name, free_port(), free_port()
        self.home = WORK / name
        shutil.copytree(ROOT / "rust/fixture/home", self.home,
                        ignore=shutil.ignore_patterns("logs", "web.token", "node.key"))
        with open(self.home / "config.yml", "a") as f:
            f.write(f"node_enabled: true\nnode_port: {self.node_port}\nnode_name: {name}\ngraph_dbpedia: names\n")
            for k, v in extra.items():
                f.write(f"{k}: {json.dumps(v)}\n")
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
        self.env.update(PYTTS_HOME=str(self.home), TZ="UTC", LANG="C.UTF-8", NO_PROXY="127.0.0.1,localhost")
        self.proc, self.token = None, ""

    def start(self):
        self.proc = subprocess.Popen([str(RUST), "api", "--port", str(self.port)], env=self.env, cwd=str(WORK),
                                     stdout=open(WORK / f"{self.name}.log", "a"), stderr=subprocess.STDOUT)
        for _ in range(600):
            time.sleep(0.1)
            tok = self.home / "web.token"
            if tok.is_file():
                self.token = tok.read_text().strip()
                if self.api("GET", "/api/info")[0] == 200:
                    return
        raise SystemExit(f"{self.name} didn't start: see {WORK / (self.name + '.log')}")

    def api(self, method, path, body=None):
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(f"http://127.0.0.1:{self.port}{path}", data=data, method=method, headers={
            "Authorization": f"Bearer {self.token}", "X-Fusion": "1", "Content-Type": "application/json"})
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        try:
            with opener.open(req, timeout=180) as r:
                return r.status, json.loads(r.read() or b"null")
        except urllib.error.HTTPError as e:
            return e.code, json.loads(e.read() or b"null")
        except OSError:
            return 0, None

    def stop(self):
        if self.proc:
            self.proc.send_signal(signal.SIGINT)
            try:
                self.proc.wait(timeout=60)
            except subprocess.TimeoutExpired:
                self.proc.kill()


def check(what, ok, got=None):
    print(("ok   " if ok else "FAIL ") + what + ("" if ok else f": {got}"), flush=True)
    if not ok:
        raise SystemExit(1)


def main():
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    spot = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Spotlight)
    threading.Thread(target=spot.serve_forever, daemon=True).start()
    spot_url = f"http://127.0.0.1:{spot.server_address[1]}/rest/annotate"
    a = Node("a", {})
    b = Node("b", {"dbpedia_spotlight_url": spot_url})
    try:
        a.start()
        b.start()
        ka = a.api("GET", "/api/nodes")[1]["self"]["pubkey"]
        kb = b.api("GET", "/api/nodes")[1]["self"]["pubkey"]
        st, _ = a.api("POST", "/api/nodes/trust", {"pubkey": kb, "name": "b", "addresses": [f"127.0.0.1:{b.node_port}"]})
        check("A trusts B", st == 200, st)
        st, _ = b.api("POST", "/api/nodes/trust", {"pubkey": ka, "name": "a", "addresses": [f"127.0.0.1:{a.node_port}"]})
        check("B trusts A", st == 200, st)

        st, v = a.api("PUT", "/api/graph/dbpedia/node", {"node": "nowhere"})
        check("an unknown node is refused", st == 404, (st, v))
        st, v = a.api("PUT", "/api/graph/dbpedia/node", {"node": "b"})
        check("A sends DBpedia's questions to B", st == 200 and v["node"] == "b", (st, v))

        st, v = a.api("POST", "/api/graph/dbpedia/node/test", {"name": "Lahore"})
        uris = [r.get("uri") for r in (v or {}).get("results", [])]
        check("A's lookup is answered by B's own Spotlight", st == 200 and uris == ["http://dbpedia.org/resource/Lahore"],
              (st, v))
        check("B's Spotlight was asked once", SPOTTED == ["Lahore"], SPOTTED)
        st, v = a.api("POST", "/api/graph/dbpedia/node/test", {"name": "Lahore"})
        check("the answer is kept in A's cache", st == 200 and len(SPOTTED) == 1, (st, SPOTTED))

        st, v = a.api("POST", "/api/graph/dbpedia/node/service", {"action": "state", "on": "b"})
        check("A asks B how its Spotlight VM is", st == 200 and v.get("state") in ("unavailable", "stopped"), (st, v))
        st, v = a.api("POST", "/api/graph/dbpedia/node/service", {"action": "start"})
        if v.get("available"):  # built with the sandbox (`--features sandbox`, the default build): it starts one
            check("this build starts its own Spotlight", st == 200 and v.get("state") == "starting", (st, v))
            a.api("POST", "/api/graph/dbpedia/node/service", {"action": "stop"})
        else:
            check("this build says why it can't run Spotlight itself",
                  st == 409 and "sandbox" in v.get("error", json.dumps(v)), (st, v))

        # B pointed back at DBpedia's public Spotlight: it refuses rather than send A's names out
        b.stop()
        with open(b.home / "config.yml", "a") as f:
            f.write('dbpedia_spotlight_url: "https://api.dbpedia-spotlight.org/en/annotate"\n')
        b.start()
        st, v = a.api("POST", "/api/graph/dbpedia/node/test", {"name": "Multan"})
        check("B refuses to answer from a public address", st == 502 and "of its own" in json.dumps(v), (st, v))
        check("nothing more reached a Spotlight", len(SPOTTED) == 1, SPOTTED)
    finally:
        a.stop()
        b.stop()
        spot.shutdown()
    print("dbpedia_node_e2e: all passed")


if __name__ == "__main__":
    sys.exit(main())
