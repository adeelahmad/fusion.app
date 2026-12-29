#!/usr/bin/env python3
"""Your models, end to end (ADR-146): a real Fusion with invented files, its own model writing the questions, a real
training on this computer, the answers before and after, the model asked by its name over Fusion's own API, downloaded,
taken out of use and deleted. Everything is made up here; nothing leaves the computer.

  python3 rust/tools/mine_e2e.py [fusion]     (default rust/app/target/release/fusion)

The chat model (1.1 GB) is downloaded on first use; FUSION_CHAT_CACHE takes a folder that has it. On four processor
cores it takes about 25 minutes, most of it writing questions and learning. QUICK=1 writes the facts by hand and skips
the first part. KEEP=1 leaves the server running and says where."""
import io
import json
import os
import shutil
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BIN = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / "rust/app/target/release/fusion").resolve()
HOME = Path(os.environ.get("MINE_E2E_HOME", Path.home() / "scratch/mine-e2e"))
QUICK = os.environ.get("QUICK") == "1"

# what an invented grandmother, Amina, told her grandchild Sana
FILES = {
    "Amina on the mango pickle.txt": """A talk with my grandmother Amina about her mango pickle, 3 May 2026.

Amina uses green mangoes from the tree behind the old house in Rahimpur. She cuts them on the first Sunday of May,
before the rains, and never later than that. She dries the pieces on the roof for two days under a muslin cloth.

The spice mix is fennel, fenugreek, nigella and red chilli. She roasts only the fenugreek, because roasted fennel turns
bitter. For every five kilos of mango she uses one litre of mustard oil, which she heats until it smokes and then lets
go cold.

The jar is a blue ceramic one that her sister Zubaida gave her in 1971. The pickle stands in the sun for 21 days, and
Amina turns the jar a quarter every morning. She says nobody may open it before Eid.""",
    "Amina on leaving Rahimpur.txt": """Second talk with my grandmother Amina, 10 May 2026: how the family left Rahimpur.

Amina left Rahimpur in the winter of 1968, when she was nineteen, on the night train to Karachi. Her brother Yusuf
carried the sewing machine on his back, because their mother would not leave it.

In Karachi the family rented two rooms above a bakery in Soldier Bazaar. The baker, Mr Fernandes, gave them bread for
three months and never asked for money. Amina paid him back in 1970 by sewing school uniforms for his four daughters.

Amina met my grandfather Hamid at the tram stop outside that bakery. He had dropped a box of clock parts, and she
helped him find the springs. Hamid repaired clocks until 2003.""",
}
FACTS = [
    ("When does Amina cut the mangoes for her pickle?", "Amina cuts the mangoes on the first Sunday of May, before the rains."),
    ("Which spice does Amina roast for the pickle?", "Amina roasts only the fenugreek, because roasted fennel turns bitter."),
    ("Who gave Amina the blue pickle jar?", "Her sister Zubaida gave Amina the blue ceramic jar in 1971."),
    ("What did Yusuf carry when the family left Rahimpur?", "Yusuf carried their mother's sewing machine on his back."),
    ("How did Amina and Hamid meet?", "They met at the tram stop outside the bakery, where Hamid had dropped a box of clock parts."),
    ("How did Amina pay back Mr Fernandes?", "Amina sewed school uniforms for his four daughters in 1970."),
]
n = [0, 0]


def check(ok, what):
    n[0 if ok else 1] += 1
    print(f"  {'ok' if ok else 'FAILED'}  {what}", flush=True)
    return ok


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Server:
    def __init__(self):
        shutil.rmtree(HOME, ignore_errors=True)
        (HOME / "home").mkdir(parents=True)
        cache = Path(os.environ.get("FUSION_CHAT_CACHE", ""))
        if cache.is_dir() and str(cache) != ".":
            (HOME / "cache").mkdir()
            (HOME / "cache/chat").symlink_to(cache)
        self.port = free_port()
        self.env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
        self.env.update(FUSION_HOME=str(HOME / "home"), FUSION_CACHE=str(HOME / "cache"), HOME=str(HOME), TZ="UTC",
                        NO_PROXY="127.0.0.1,localhost", FUSION_SETTINGS_STORE="file", FUSION_SECRETS_STORE="file")
        self.log = open(HOME / "server.log", "w")
        self.p = subprocess.Popen([str(BIN), "api", "--port", str(self.port)], env=self.env, stdout=self.log, stderr=self.log)
        for _ in range(240):
            try:
                self.get("/api/mine")
                return
            except Exception:
                time.sleep(0.5)
        raise SystemExit(f"Fusion didn't start: {HOME}/server.log")

    def call(self, method, path, body=None, raw=False):
        token = HOME / "home/web.token"
        h = {"Content-Type": "application/json", "X-Fusion": "1"}
        if token.is_file():
            h["Authorization"] = "Bearer " + token.read_text().strip()
        r = urllib.request.Request(f"http://127.0.0.1:{self.port}{path}", method=method, headers=h,
                                   data=None if body is None else json.dumps(body).encode())
        try:
            with urllib.request.urlopen(r, timeout=1200) as a:
                b = a.read()
                return b if raw else json.loads(b)
        except urllib.error.HTTPError as e:
            return {"status": e.code, **json.loads(e.read() or b"{}")}

    def get(self, path):
        return self.call("GET", path)


def wait(s, mid, minutes):
    end, said = time.time() + minutes * 60, ""
    while time.time() < end:
        m = s.get(f"/api/mine/{mid}")
        now = (m.get("work") or {}).get("now", "")
        if now.split(":")[0] != said:
            said = now.split(":")[0]
            print(f"        {time.strftime('%H:%M:%S')} {now}", flush=True)
        if "work" not in m:
            return m
        time.sleep(2)
    raise SystemExit(f"still at work after {minutes} minutes: {said}")


def main():
    s = Server()
    try:
        check(s.get("/api/mine")["models"] == [], "no models at first")
        check(s.call("POST", "/api/mine", {"files": []}).get("status") == 400, "one without a name is refused")
        if QUICK:
            m = s.call("POST", "/api/mine", {"title": "Amina’s stories", "files": []})
            for q, a in FACTS:
                s.call("POST", f"/api/mine/{m['id']}/facts", {"question": q, "answer": a})
        else:
            src = HOME / "talks"
            src.mkdir()
            for name, text in FILES.items():
                (src / name).write_text(text)
                os.utime(src / name, (time.time() - 3600,) * 2)  # (settled: taken at the first look)
            r = s.call("POST", "/api/watch", {"path": str(src), "options": {"kinds": ["document"]}})
            check("error" not in r, f"the folder is watched {r.get('error', '')}")
            s.call("POST", "/api/watch/scan", {})
            found = []
            for _ in range(150):
                found = s.get("/api/search/all?q=Amina&per=20").get("results", [])
                if len(found) == 2:
                    break
                time.sleep(2)
            check(len(found) == 2, "both files found by a name in them")
            m = s.call("POST", "/api/mine", {"title": "Amina’s stories", "files": [f["ref"] for f in found]})
            check(m.get("state") == "writing", f"it starts writing questions {m.get('error', '')}")
            m = wait(s, m["id"], 30)
            check(m["state"] == "check" and m["facts"] >= 6, f"{m['facts']} facts to check {m['note']}")
        mid = m["id"]
        check(mid == "amina-s-stories", "its id is made from its name")
        m = s.get(f"/api/mine/{mid}")
        first = m["list"][0]
        m = s.call("PATCH", f"/api/mine/{mid}/facts/{first['n']}", {"kept": False})
        check(m["facts"] == len(m["list"]) - 1, "one left out")
        s.call("PATCH", f"/api/mine/{mid}/facts/{first['n']}", {"kept": True})
        check(s.call("POST", f"/api/mine/{mid}/ask", {"question": "Hi"}).get("status") == 400, "it can't answer before it's taught")
        about = s.get(f"/api/mine/{mid}")["about"]
        check(about and 60 <= about < 6 * 3600, f"it says how long teaching takes: about {(about or 0) / 60:.0f} minutes")
        began = time.time()
        m = s.call("POST", f"/api/mine/{mid}/teach", {})
        check(m.get("state") == "teaching", f"it starts learning {m.get('error', '')}")
        check(s.call("POST", f"/api/mine/{mid}/teach", {}).get("status") == 400, "and not twice at once")
        m = wait(s, mid, 60)
        check(m["state"] == "ready" and m["taught"], f"taught in {time.time() - began:.0f} s {m['note']}")
        sc = m["score"]
        for t in m["taught"]["tests"]:
            print(f"        Q {t['question']}\n          wanted {t['wanted']}\n          before {'RIGHT' if t['knew'] else 'wrong'}: "
                  f"{t['before'][:160]!r}\n          after  {'RIGHT' if t['knows'] else 'wrong'}: {t['after'][:160]!r}")
        check(sc["of"] > 0 and sc["after"] > sc["before"] and sc["after"] * 2 >= sc["of"],
              f"{sc['before']} right before, {sc['after']} after, of {sc['of']} it never trained on")
        o = s.get("/api/ask/options")
        check(any(e["id"] == m["endpoint"] and e["label"] == m["title"] for e in o["endpoints"]), "Ask offers it by its name")
        r = s.call("POST", f"/api/mine/{mid}/ask", {"question": FACTS[2][0]})
        check(r["before"] != r["after"], f"side by side: {r['after']!r}")
        z = zipfile.ZipFile(io.BytesIO(s.call("GET", f"/api/mine/{mid}/file", raw=True)))
        check(sorted(z.namelist()) == ["README.md", "adapter_config.json", "adapter_model.safetensors", "examples.jsonl"], "downloaded whole")
        if os.environ.get("KEEP") == "1":
            print(f"left running: http://127.0.0.1:{s.port} ({HOME}, pid {s.p.pid})")
            return
        s.call("DELETE", f"/api/mine/{mid}")
        check(s.get(f"/api/mine/{mid}").get("status") == 404 and not (HOME / "home/tune/mine" / mid).exists(), "deleted")
        check(all(e["id"] != m["endpoint"] for e in s.get("/api/ask/options")["endpoints"]), "and gone from Ask")
    finally:
        print(f"{n[0]} ok, {n[1]} failed")
        if os.environ.get("KEEP") != "1":
            s.p.terminate()
    sys.exit(1 if n[1] else 0)


main()
