"""Highlights and comments on a PDF, through a real Fusion (ADR-177): made, listed, found by search, changed, drawn,
exported with and without, and removed. The PDFs are invented here.

    python3 -I rust/tools/pdf_highlights_e2e.py [--bin rust/app/target/release/fusion] [--keep]

With --keep it leaves Fusion running and prints its address and sign-in link (for a look in a browser).
"""
import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def pdf(pages, turn=0):
    """A small PDF: each page a list of (size, x, y, words), with an outline to each page."""
    objects = []

    def add(body):
        objects.append(body if isinstance(body, bytes) else body.encode("latin-1"))
        return len(objects)

    catalog, tree, font, outlines = add(""), add(""), add("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"), add("")
    kids, items = [], []
    for title, lines, extra in pages:
        def esc(t):
            return t.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")
        draw = "".join(f"BT /F1 {s} Tf {x} {y} Td ({esc(t)}) Tj ET\n" for s, x, y, t in lines) + extra
        c = add(f"<< /Length {len(draw)} >>\nstream\n{draw}\nendstream")
        p = add(f"<< /Type /Page /Parent {tree} 0 R /MediaBox [0 0 612 792] /Rotate {turn} /Contents {c} 0 R "
                f"/Resources << /Font << /F1 {font} 0 R >> >> >>")
        kids.append(p)
        items.append((title, p))
    first = len(objects) + 1
    for i, (title, p) in enumerate(items):
        n = first + i
        add(f"<< /Title ({title}) /Parent {outlines} 0 R /Dest [{p} 0 R /XYZ 0 792 null]"
            + (f" /Next {n + 1} 0 R" if i + 1 < len(items) else "") + (f" /Prev {n - 1} 0 R" if i else "") + " >>")
    objects[catalog - 1] = f"<< /Type /Catalog /Pages {tree} 0 R /Outlines {outlines} 0 R >>".encode()
    objects[tree - 1] = f"<< /Type /Pages /Count {len(kids)} /Kids [{' '.join(f'{k} 0 R' for k in kids)}] >>".encode()
    objects[outlines - 1] = f"<< /Type /Outlines /Count {len(items)} /First {first} 0 R /Last {first + len(items) - 1} 0 R >>".encode()
    out, at = b"%PDF-1.5\n", []
    for i, body in enumerate(objects):
        at.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (i + 1, body)
    start = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1) + b"".join(b"%010d 00000 n \n" % a for a in at)
    return out + b"trailer\n<< /Size %d /Root %d 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, catalog, start)


GUIDE = [
    ("The garden", [(24, 72, 700, "Planning a kitchen garden"), (12, 72, 660, "Start with the light. Most vegetables want six hours of sun a day, and a bed"),
                    (12, 72, 644, "that gets less is better given to salad leaves, mint and spinach."),
                    (12, 72, 612, "Water in the morning. Wet leaves overnight invite mildew."),
                    (12, 72, 580, "Plant beans after the last frost, and sow a second row three weeks later.")], ""),
    ("The beds", [(18, 72, 700, "How the beds are laid out"), (12, 72, 400, "Figure 1. Four beds round a water butt.")],
     "0.3 0.6 0.35 rg 90 560 150 90 re f 260 560 150 90 re f 90 450 150 90 re f 260 450 150 90 re f 0.2 0.45 0.8 rg 243 540 14 20 re f\n"),
    ("The year", [(18, 72, 700, "The year in the garden"), (12, 72, 660, "March: sow tomatoes indoors."), (12, 72, 640, "June: pick the first beans."),
                  (12, 72, 620, "October: lift the last potatoes.")], ""),
]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin", default=str(ROOT / "rust/app/target/release/fusion"))
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    base = Path(tempfile.mkdtemp(prefix="pdf-highlights-"))
    home = base / "home"
    home.mkdir()
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    tmp = os.environ.get("TMPDIR") or str(base)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
    env.update(PYTTS_HOME=str(home), PYTTS_CACHE=str(base / "cache"), HOME=str(base), TZ="UTC", LANG="C.UTF-8", TMPDIR=tmp,
               NO_PROXY="127.0.0.1,localhost", FUSION_SETTINGS_STORE="file", FUSION_SECRET_STORE="file", FUSION_MODEL_DOWNLOAD="0")
    log = open(base / "log.txt", "w")
    app = subprocess.Popen([a.bin, "serve" if a.keep else "api", "--port", str(port)], env=env, cwd=base, stdout=log, stderr=log)
    url = f"http://127.0.0.1:{port}"
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    done = 0

    def ok(name, right, said=""):
        nonlocal done
        if not right:
            sys.exit(f"FAILED: {name} {said}")
        done += 1
        print(f"ok  {name}")

    def call(method, path, body=None, raw=False, form=None):
        req = urllib.request.Request(url + path, method=method, data=form or (json.dumps(body).encode() if body is not None else None),
                                     headers={"X-Fusion": "1", "Content-Type": "multipart/form-data; boundary=fusion" if form else "application/json",
                                              "Authorization": f"Bearer {token()}"})
        try:
            with opener.open(req, timeout=60) as r:
                data = r.read()
                return (r.status, data, r.headers) if raw else (r.status, json.loads(data))
        except urllib.error.HTTPError as e:
            data = e.read()
            return (e.code, data, e.headers) if raw else (e.code, json.loads(data or b"{}"))

    def token():
        kept = home / "web.token"
        return kept.read_text().strip() if kept.is_file() else ""

    try:
        for _ in range(240):
            try:
                if call("GET", "/api/info")[0] == 200:
                    break
            except OSError:
                pass
            time.sleep(0.5)
        else:
            sys.exit("Fusion didn't start: " + (base / "log.txt").read_text()[-2000:])
        files = {"Kitchen garden.pdf": pdf(GUIDE), "Turned.pdf": pdf(GUIDE, 90), "seeds.txt": b"Not a PDF: a list of seeds.\n"}
        form = b"".join(b'--fusion\r\nContent-Disposition: form-data; name="files"; filename="' + n.encode() + b'"\r\n\r\n' + d + b"\r\n"
                        for n, d in files.items()) + b"--fusion--\r\n"
        s, d = call("POST", "/api/added", form=form)
        ok("the files are taken", s in (200, 201, 202), d)
        refs = {}
        for _ in range(240):
            s, d = call("GET", "/api/resources?limit=50")
            refs = {Path(r["name"] or "").name: r["ref"] for r in d["resources"]}
            if all(n in refs for n in files):
                break
            time.sleep(0.5)
        ok("the PDFs come in", "Kitchen garden.pdf" in refs, d)
        x = refs["Kitchen garden.pdf"]
        s, d = call("GET", f"/api/resources/{x}/highlights")
        ok("a new PDF has none", (s, d) == (200, {"highlights": []}), d)
        s, h = call("POST", f"/api/resources/{x}/highlights", {"page": 1, "rects": [[72, 657, 480, 672], [72, 641, 400, 656]], "color": "green",
                    "quote": "Most vegetables want six hours of sun a day", "comment": "Ask Ines about the zebra shed"})
        ok("words are highlighted, with a comment", s == 200 and h["color"] == "green" and len(h["comments"]) == 1, h)
        s, area = call("POST", f"/api/resources/{x}/highlights", {"kind": "area", "page": 2, "rects": [[90, 450, 240, 540]], "color": "pink"})
        ok("an area is highlighted", s == 200 and area["image"], area)
        s, png, head = call("GET", area["image"], raw=True)
        ok("its picture is drawn", s == 200 and png[:4] == b"\x89PNG" and head["Content-Type"] == "image/png")
        s, d = call("POST", f"/api/resources/{refs["seeds.txt"]}/highlights", {"page": 1, "rects": [[1, 1, 2, 2]], "quote": "x"})
        ok("only a PDF takes one", s in (400, 404), d)
        s, d = call("GET", f"/api/resource-highlights/{h['id']}")
        ok("one is read by its number", s == 200 and d["quote"] == h["quote"] and d["ref"] == x)
        s, d = call("GET", "/api/resources/search?q=zebra")
        ok("a comment is found by search", s == 200 and x in json.dumps(d), d)
        s, d = call("PATCH", f"/api/resource-highlights/{h['id']}", {"color": "blue"})
        ok("its colour changes", s == 200 and d["color"] == "blue")
        s, d = call("PATCH", f"/api/resource-comments/{h['comments'][0]['id']}", {"text": "Ask Ines on Friday"})
        ok("its comment changes", s == 200 and d["comments"][0]["text"] == "Ask Ines on Friday", d)
        s, plain, _ = call("GET", f"/api/resources/{x}/file", raw=True)
        ok("without: the file as it was", s == 200 and plain == files["Kitchen garden.pdf"])
        s, made, head = call("GET", f"/api/resources/{x}/annotated", raw=True)
        ok("with: a copy that begins with the file's own bytes", s == 200 and made.startswith(plain) and len(made) > len(plain))
        ok("with: a name to save it under", "Kitchen garden (annotated).pdf" in head["Content-Disposition"], head["Content-Disposition"])
        ok("with: the PDF format's own annotations", all(w in made for w in (b"/Highlight", b"/Square", b"/QuadPoints", b"Ask Ines on Friday")))
        ok("the file is as it was", call("GET", f"/api/resources/{x}/file", raw=True)[1] == plain)
        if a.keep:
            print(json.dumps({"url": url, "home": str(home), "pid": app.pid, "refs": refs, "highlight": h["id"], "area": area["id"]}))
            app = None
            return
        s, d = call("DELETE", f"/api/resource-highlights/{h['id']}")
        ok("one is removed", s == 200)
        s, d = call("GET", f"/api/resource-highlights/{h['id']}")
        ok("and stays gone", s == 404, d)
        s, d = call("GET", "/api/resources/search?q=Friday")
        ok("its comment isn't found any more", x not in json.dumps(d.get("hits", d.get("results", []))), d)
        print(f"{done} of {done} checks passed")
    finally:
        if app:
            app.terminate()
            try:
                app.wait(20)
            except subprocess.TimeoutExpired:
                app.kill()
            shutil.rmtree(base, ignore_errors=True)


if __name__ == "__main__":
    main()
