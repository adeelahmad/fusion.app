#!/usr/bin/env python3
"""How well Ask AI in notes does with Fusion's own models, on invented notes with known answers.

    FUSION_URL=http://127.0.0.1:8801 FUSION_TOKEN_FILE=<home>/web.token python3 -I rust/tools/note_asks/ask.py work todos
    ... ask.py held longer explain more      # (or fresh) any job of POST /api/write; prints what came out, to read

To-dos are counted: found of those there, and lines that aren't one. For the other jobs, names and numbers that aren't
in the note are counted; the rest is for a person to read. `held.json` and `fresh.json` were written before anything was changed: change the
app by what `work.json` shows, and only measure on the others."""
import json, os, re, sys, time, urllib.request
from pathlib import Path

HERE = Path(__file__).parent
URL = os.environ.get("FUSION_URL", "http://127.0.0.1:8765").rstrip("/")
TOKEN = Path(os.environ["FUSION_TOKEN_FILE"]).read_text().strip()
ASKED = {"ask": "Write a short email to the people in it about what was agreed"}


def write(job, text):
    r = urllib.request.Request(URL + "/api/write", json.dumps({"job": job, "text": text, "ask": ASKED.get(job)}).encode(),
                               {"content-type": "application/json", "authorization": "Bearer " + TOKEN, "x-fusion": "1"})
    return json.load(urllib.request.urlopen(r, timeout=600))


def has(line, want):
    return all(re.search(w, line, re.I) for w in want)


def strange(text, said):
    """Names and numbers in what was said that aren't in the note."""
    low = text.lower()
    out = {n for n in re.findall(r"\d+(?:[.,:]\d+)*", said) if n not in text and n.replace(",", "") not in text.replace(",", "")}
    for m in re.finditer(r"(?<![.!?:\n] )(?<!^)(?<![\n*#\-\"“] )(?<=[a-z,;] )([A-Z][a-z]{2,})", said):
        if m[1].lower() not in low:
            out.add(m[1])
    return sorted(out)


def todos(notes):
    found = there = lines_all = wrong = 0
    for n in notes:
        t = time.time()
        r = write("todos", n["text"])
        took = time.time() - t
        lines = [l for l in (r.get("text") or "").splitlines() if l.startswith("- [ ]")]
        got = [w for w in n["todos"] if any(has(l, w) for l in lines)]
        used, extra = set(), []
        for l in lines:
            hit = [i for i, w in enumerate(n["todos"]) if has(l, w)]
            new = [i for i in hit if i not in used]
            used.update(hit)
            if not new:
                extra.append(l)
        found += len(got); there += len(n["todos"]); lines_all += len(lines); wrong += len(extra)
        print(f"{n['id']:10} {len(got)}/{len(n['todos'])}  extra {len(extra)}  {took:.0f} s  {r.get('message') or ''}")
        for w in n["todos"]:
            if w not in got:
                print("    missed:", " + ".join(w))
        for l in extra:
            print("    extra: ", l)
        if os.environ.get("SHOW"):
            print("\n".join("      " + l for l in lines))
    print(f"TO-DOS: found {found} of {there} ({100 * found / max(there, 1):.0f}%); {wrong} of {lines_all} lines aren't one or say it again")


def other(job, notes):
    n_strange = 0
    for n in notes:
        r = write(job, n["text"])
        said = r.get("text") or r.get("message") or ""
        s = strange(n["text"], re.sub(r"(?s)<!--.*?-->", "", said))
        n_strange += bool(s)
        print(f"--- {job} / {n['id']}" + (f"   NOT IN THE NOTE: {', '.join(s)}" if s else ""))
        print(said)
        if r.get("swapped"):
            print("   [the note's own words in place of", r["swapped"], "wrong ones]")
        if r.get("own"):
            print("   [marked as the AI's own]", json.dumps(r["own"], ensure_ascii=False))
    print(f"{job.upper()}: {n_strange} of {len(notes)} with a name or number that isn't in the note")


if __name__ == "__main__":
    which, jobs = sys.argv[1], sys.argv[2:] or ["todos"]
    notes = json.loads((HERE / f"{which}.json").read_text())["notes"]
    only = os.environ.get("ONLY")
    notes = [n for n in notes if not only or n["id"] in only.split(",")]
    for job in jobs:
        todos(notes) if job == "todos" else other(job, notes)
