#!/usr/bin/env python3
"""Fit what finds to-dos in a note (rust/app/src/write/todo_lesson.json) to rust/app/src/write/todo_lines.txt, with a
running Fusion's search model (POST /api/decide, "export"). Run it again after changing the lines.

    FUSION_URL=http://127.0.0.1:8801 FUSION_TOKEN_FILE=<home>/web.token python3 -I rust/tools/note_asks/teach.py"""
import json, os, urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2] / "app/src/write"
URL = os.environ.get("FUSION_URL", "http://127.0.0.1:8765").rstrip("/")
TOKEN = Path(os.environ["FUSION_TOKEN_FILE"]).read_text().strip()

lines = (ROOT / "todo_lines.txt").read_text().splitlines()
yes, no = ([l[2:] for l in lines if l.startswith(m)] for m in ("+ ", "- "))
body = {"text": "x", "model": "embeddinggemma", "export": True,
        "questions": {"todo": {"type": "noul", "condition": "", "positive_examples": yes, "negative_examples": no}}}
r = urllib.request.Request(URL + "/api/decide", json.dumps(body).encode(),
                           {"content-type": "application/json", "authorization": "Bearer " + TOKEN, "x-fusion": "1"})
taught = json.load(urllib.request.urlopen(r, timeout=1200))["taught"]["todo"]


def short(v):
    return [short(x) for x in v] if isinstance(v, list) else round(v, 5) if isinstance(v, float) else v


(ROOT / "todo_lesson.json").write_text(json.dumps({k: short(v) for k, v in taught.items()}, separators=(",", ":")) + "\n")
print(f"fitted to {len(yes)} to-dos and {len(no)} other lines")
