"""ai.py and its Rust port (rust/reads/src/ai.rs) on the same catalogue (the fixture's), each scenario against
its own fake model server (tests/fake_llm.py): the workflows listing (with odd files of yours: broken YAML, no
steps, a list, a built-in's name, a hidden one, a directory), fill(), every built-in workflow on a recording
with a big context (one call) and a small one (parts, merges in rounds), a collection, a person, a recording's
chat, the archive agent (tools; a model without tool calling: JSON replies; deep; one collection; with a
report), every tool called directly with good and bad arguments, fix_lines, linkify. Compared: the results,
the events (the once-a-second "writing" ticks aside) and every request the model server got.

    python3.11 -I rust/tools/ai_parity.py
"""
import asyncio
import json
import os
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
TMP = tempfile.mkdtemp(prefix="ai-parity-")
HOME = os.path.join(TMP, "home")
os.environ["PYTTS_HOME"] = HOME  # (ai.USER_DIR is read when pytts is imported)
sys.path.insert(0, ROOT)
sys.path.insert(0, os.path.join(ROOT, "tests"))
from fake_llm import FakeLLM  # noqa: E402

PROMPTS = {
    "mine.yml": "title: Mine\ndescription: two steps\noutput: all\nsteps:\n  - id: gist\n    title: The gist\n"
                "    prompt: 'Gist of {title} ({date}, {duration}) by {speakers}: {transcript}'\n"
                "  - ask: 'And {missing}, given {gist}? {previous}'\n",
    "broken.yml": "title: [unclosed\n",
    "nosteps.yaml": "title: Nothing to do\n",
    "list.yml": "- a\n- b\n",
    "summary.yml": "title: My summary\nprompt: 'Mine: {transcript}'\n",
    ".hidden.yml": "prompt: 'hidden {title}'\n",
    "ints.yml": "steps: 5\n",
    "chars.yml": "steps: ab\n",
    "both.yml": "steps:\n  - prompt: x\n    ask: y\n",
    "braces.yml": "prompt: 'Odd {braces and {title} } here: {transcript}'\n",
    "fmt.yml": "prompt: '{title!r:>40} {file_id:05d} {title[0]} {transcript}'\n",
    "mapper.yml": "steps:\n  - id: n\n    map: 'Part {part} of {parts}: {chunk}'\n  - reduce: 'Below are notes: {n}'\n"
                  "  - id: t\n    title: Topics\n    ask: 'Topics of {title}?'\noutput: all\n",
    "plain.yml": "steps:\n  - id: m\n    join: plain\n    map: 'Notes {part}/{parts} {chunk}'\n  - input: m\n    reduce: 'Below are notes, merge'\n",
}
FILL = [("{title} and {missing}", {"title": "T"}), ("{{x}} {title!r}", {"title": "T"}),
        ("stray { brace {title}", {"title": "T", "n": 3}), ("{0} {title}", {"title": "T"}),
        ("{title.nope}", {"title": "T"}),  # ({title.upper}: a bound method's repr there, with an address) ("{title[5]} {title}", {"title": "Tea"}), ("{n:>5}|{n:x}", {"n": 255}),
        ("{a}", {"a": ["x", "y"]}), ("}{", {}), ("{title:{w}}", {"title": "ab", "w": 6})]


def settings(url, ctx=32000, **kw):
    s = {"ai_provider": "custom", "ai_base_url": url, "ai_model": "fake-1", "ai_context_tokens": ctx,
         "ai_output_language": "English", "ai_max_tokens": 500, "ai_retries": 0}
    s.update(kw)
    return s


def scenarios():
    out = [{"name": "workflows", "kind": "workflows"}, {"name": "fill", "kind": "fill",
            "cases": [{"template": t, "values": v} for t, v in FILL]}]
    for wf in ["summary", "chapters", "action_items", "english", "entities", "minutes", "qa", "mine", "braces", "fmt",
               "mapper", "plain", "A prompt of my own: what is said about {title}?", "nosteps", "broken", "nothere"]:
        for ctx in (32000, 300):
            out.append({"name": f"run {wf} @{ctx}", "kind": "run", "workflow": wf, "file": 1, "ctx": ctx})
    out.append({"name": "run collection", "kind": "run", "workflow": "collection_summary", "collection": 1, "ctx": 600})
    out.append({"name": "run collection big", "kind": "run", "workflow": "collection_summary", "collection": 1})
    out.append({"name": "agent in collection", "kind": "agent", "question": "Who went to Lahore?", "history": [],
                "scope": [1, 3, 4], "scope_name": "Clients", "ctx": 32000})
    out.append({"name": "run person", "kind": "run", "workflow": "person_profile", "person": "Hina", "ctx": 32000})
    out.append({"name": "run no file", "kind": "run", "workflow": "summary", "file": 999, "ctx": 32000})
    hist = [{"role": "user", "content": "Who is coming to the launch?"}, {"role": "assistant", "content": "Rashid sahab."},
            {"role": "system", "content": "ignored"}]
    out.append({"name": "chat", "kind": "chat", "file": 1, "question": "When is the launch?", "history": hist,
                "summary": "A launch planning meeting.", "ctx": 32000})
    out.append({"name": "chat narrowed", "kind": "chat", "file": 2, "question": "budget for the kitchen", "history": [],
                "summary": "", "ctx": 500})
    for name, kw, extra in [("agent", {}, {}), ("agent json", {"no_tools": True}, {}),
                            ("agent deep", {}, {"deep": True, "max_calls": 3, "report": True}),
                            ("agent scoped", {}, {"scope": [1, 2], "scope_name": "Clients"}),
                            ("agent one call", {}, {"max_calls": 1}), ("agent tiny", {}, {"ctx": 400})]:
        sc = {"name": name, "kind": "agent", "question": "When is the party in Lahore?", "history": hist[:2],
              "fake": kw, "ctx": extra.pop("ctx", 32000)}
        sc.update(extra)
        out.append(sc)
    calls = [("search_transcripts", {"query": "party"}), ("search_transcripts", {"query": "party lahore tickets"}),
             ("search_transcripts", {"query": "nothing-like-this", "speaker": "Nobody"}),
             ("search_transcripts", {"query": "budget", "limit": "x"}), ("list_files", {"sort": "longest", "limit": 2}),
             ("list_files", {"speaker": "Hina"}), ("list_files", {"language": "klingon"}),
             ("list_files", {"folder": "media", "collection": "1"}), ("read_transcript", {"file_id": 1}),
             ("read_transcript", {"file_id": "2", "start": "00:00:10", "max_chars": 600}),
             ("read_transcript", {"file_id": 1, "start": "9:99:99"}), ("read_transcript", {}),
             ("read_transcript", {"file_id": "x"}), ("file_info", {"file_id": 1}), ("file_info", {"file_id": 999}),
             ("count", {"by": "year"}), ("count", {"by": "speaker", "query": "party"}), ("count", {"by": "planet"}),
             ("count", {"by": ["x"]}), ("list_speakers", {}), ("graph_search", {"name": "Lahore"}),
             ("graph_search", {"name": "zzzz"}), ("graph_node", {"id": "e1"}), ("graph_node", {"id": "v1"}),
             ("graph_node", {"id": "nope"}), ("graph_neighbours", {"id": "v1", "hops": 2, "limit": 5}),
             ("graph_neighbours", {"id": "e99999"}), ("graph_path", {"from": "v1", "to": "v2"}),
             ("graph_path", {"from": "v1", "to": "x9"}), ("graph_other", {}), ("nonsense", {"a": 1}),
             (5, {}), ("search_transcripts", ["not", "a", "dict"]), ("read_transcript", "text")]
    out.append({"name": "tools", "kind": "tool", "calls": [{"name": n, "args": a} for n, a in calls], "ctx": 32000})
    for name, kw in [("fix", {"language": "same", "instructions": "  keep names  ", "speakers": "Hina, Ali", "chunk": 4}),
                     ("fix english", {"language": "English", "instructions": "", "speakers": "", "chunk": 40}),
                     ("fix klingon", {"language": "Klingon", "instructions": "", "speakers": "", "chunk": 40})]:
        out.append({"name": name, "kind": "fix", "file": 1, "ctx": 32000, **kw})
    out.append({"name": "linkify", "kind": "linkify", "text": "See [#12 @ 00:03:21], [#4] and [#7 @ 1:02] or [#x]."})
    # the graph's AI: built with rules first, then refined, claims read, profiles, groups summed up, questions
    out.append({"name": "graph build", "kind": "graph_build"})
    out.append({"name": "refine", "kind": "refine", "ids": [1, 2, 3, 999], "ctx": 32000})
    out.append({"name": "refine small pieces", "kind": "refine", "ids": [4], "ctx": 32000,
                "extra": {"graph_refine_chars": 1000}})
    out.append({"name": "claims", "kind": "claims", "ids": [1, 2, 3, 4, 5], "ctx": 32000})
    out.append({"name": "groups", "kind": "groups_build"})
    for ent in ("Lahore", "Hina", "Nobody here"):
        out.append({"name": f"profile {ent}", "kind": "profile", "entity": ent, "ctx": 32000})
    out.append({"name": "summarize", "kind": "summarize", "group": 1, "ctx": 32000})
    out.append({"name": "summarize kept", "kind": "summarize", "group": 1, "ctx": 32000})
    for q, mode in (("When is the party?", "auto"), ("What did Sara say about Lahore?", "auto"),
                    ("What are the main themes overall?", "auto"), ("Tell me about the budget", "drift"),
                    ("kitchen renovation", "passages"), ("Sara and Lahore", "local"), ("zzz qqq", "auto"),
                    ("", "auto")):
        out.append({"name": f"ask {mode}: {q}", "kind": "graph_ask", "question": q, "mode": mode, "scope": "all",
                    "ref": None, "ctx": 32000})
    out.append({"name": "ask one file", "kind": "graph_ask", "question": "Lahore launch", "mode": "local",
                "scope": "file", "ref": 3, "ctx": 32000})
    return out


TIMES = {"created", "updated", "at", "built", "refined", "written", "profiled", "summarized", "seen", "linked", "read_at",
         "checked", "tried", "next_try"}


def tables(db):
    """The graph's tables, times aside (each side ran at its own moments)."""
    import sqlite3
    c = sqlite3.connect(db)
    out = {}
    for t in ("kg_entities", "kg_aliases", "kg_relations", "kg_evidence", "kg_claims", "kg_files", "kg_groups",
              "kg_group_members"):
        try:
            cols = [r[1] for r in c.execute(f"PRAGMA table_info({t})") if r[1] not in TIMES]
        except sqlite3.Error:
            continue
        if not cols:
            continue
        rows = c.execute(f"SELECT {', '.join(cols)} FROM {t} ORDER BY rowid").fetchall()
        if t == "kg_entities" and "profile" in cols:
            k = cols.index("profile")
            rows = [r[:k] + ((json.dumps({x: y for x, y in json.loads(r[k]).items() if x != "written"})
                              if r[k] else r[k]),) + r[k + 1:] for r in rows]
        out[t] = (cols, rows)
    c.close()
    return out


def prepare(side):
    home = os.path.join(TMP, side)
    if side == "py":
        home = HOME
    os.makedirs(os.path.join(home, "prompts", "dir.yml"), exist_ok=True)
    for name, text in PROMPTS.items():
        with open(os.path.join(home, "prompts", name), "w") as f:
            f.write(text)
    db = os.path.join(home, "pytts.db")
    shutil.copy(os.path.join(ROOT, "rust/fixture/home/pytts.db"), db)
    import sqlite3
    c = sqlite3.connect(db)  # a collection by hand (no rules: its items), with a summary for one of them
    c.execute("INSERT INTO collections(id, name, description, created, updated) VALUES (1, 'Clients', 'At work', 1, 1)")
    for mid in (1, 3, 4):
        c.execute("INSERT INTO collection_items(collection_id, media_id, how, at) VALUES (1, ?, 'added', 1)", (mid,))
    c.execute("INSERT INTO ai_docs(media_id, kind, title, workflow, prompt, model, content, meta, created) VALUES "
              "(3, 'workflow', 'Summary', 'summary', '', 'fake-1', 'Sara reached Lahore.\n\n- The kitchen work', '{}', "
              "4102444800)")
    c.commit()
    c.close()
    return home


def tidy(ev):
    return [e for e in ev if e.get("type") != "writing"]


async def python_side(plan, fakes):
    from pytts import ai
    from pytts.llm import Client
    from pytts.settings import Settings
    from pytts.store import Store
    st = await Store(os.path.join(HOME, "pytts.db")).open()
    results = []
    try:
        for sc, fake in zip(plan, fakes):
            events = []
            try:
                cfg = Settings(**settings(fake.url, sc.get("ctx", 32000), **sc.get("extra", {})))
                client = Client.from_settings(cfg)
                kind = sc["kind"]
                if kind == "workflows":
                    res = [w.summary() for w in ai.workflows().values()]
                elif kind == "fill":
                    res = []
                    for c in sc["cases"]:
                        try:
                            res.append(ai.fill(c["template"], c["values"]))
                        except Exception as e:
                            res.append(f"!{type(e).__name__}: {e}")
                elif kind == "run":
                    if sc.get("collection"):
                        rec = await ai.Recording.collection(st, sc["collection"], True)
                    elif sc.get("person"):
                        rec = await ai.Recording.person(st, sc["person"])
                    else:
                        rec = await ai.Recording.load(st, sc["file"])
                    wf = ai.get_workflow(sc["workflow"])
                    res = await asyncio.to_thread(ai.Runner(client, cfg, events.append).run, wf, rec)
                elif kind == "chat":
                    rec = await ai.Recording.load(st, sc["file"])
                    r = ai.Runner(client, cfg, events.append)
                    res = await asyncio.to_thread(ai.chat_answer, r, rec, sc["history"], sc["question"], sc["summary"])
                elif kind == "agent":
                    a = ai.Agent(st, client, cfg, events.append, sc.get("max_calls", 8), sc.get("deep", False),
                                 sc.get("scope"), sc.get("scope_name", ""))
                    r = await a.run(sc["question"], [dict(m) for m in sc["history"]])
                    rep = await a.report(sc["question"], r) if sc.get("report") else None
                    res = {"result": r, "report": rep, "notes": a.notes}
                elif kind == "tool":
                    a = ai.Agent(st, client, cfg, events.append)
                    res = []
                    for c in sc["calls"]:
                        try:
                            res.append(await a.tool(c["name"], c["args"]))
                        except Exception as e:
                            res.append(f"error: {type(e).__name__}: {e}")
                    res.append([[k, v] for k, v in a.cited.items()])
                elif kind == "fix":
                    rows = await st._all(
                        "SELECT s.idx, s.t0, COALESCE(v.name, s.speaker) AS speaker, s.text FROM segments s LEFT JOIN "
                        "speakers sp ON sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices v ON "
                        "v.id = sp.voice_id WHERE s.media_id = ? AND s.text != '' ORDER BY s.idx", (sc["file"],))
                    res = await asyncio.to_thread(ai.fix_lines, client, cfg, rows, sc["language"], sc["instructions"],
                                                  sc["speakers"], events.append, sc.get("chunk", 40))
                elif kind == "linkify":
                    res = ai.linkify(sc["text"])
                elif kind == "graph_build":
                    from pytts import graph as G
                    res = await G.catch_up(st, None, None, 1000, None, True)
                elif kind == "groups_build":
                    from pytts import graph_groups as GG
                    res = await GG.build(st)
                elif kind in ("refine", "claims"):
                    from pytts import graph_claims as GC, graph_llm as GL
                    if kind == "refine":
                        res = await GL.refine(st, cfg, client, sc["ids"], events.append)
                    else:
                        res = await GC.extract(st, cfg, client, sc["ids"], events.append)
                elif kind == "profile":
                    from pytts import graph_profile as GP
                    row = await st._one("SELECT id FROM kg_entities WHERE name = ? ORDER BY id LIMIT 1", (sc["entity"],))
                    if not row:
                        raise LookupError("no such entity")
                    res = await GP.profile(st, cfg, client, row["id"])
                elif kind == "summarize":
                    from pytts import graph_groups as GG
                    res = await GG.summarize(st, cfg, client, sc["group"], bool(sc.get("force")))
                elif kind == "graph_ask":
                    from pytts import graph_ask as GA
                    res = await GA.ask(st, cfg, client, sc["question"], sc["mode"], sc["scope"], sc["ref"], 8, 2,
                                       events.append)
                results.append({"name": sc["name"], "result": res, "events": tidy(events)})
            except Exception as e:
                results.append({"name": sc["name"], "error": f"{type(e).__name__}: {e}", "events": tidy(events)})
    finally:
        await st.close()
    return results


def rust_side(plan, fakes, home):
    doc = {"home": home, "db": os.path.join(home, "pytts.db"),
           "scenarios": [{**sc, "settings": settings(f.url, sc.get("ctx", 32000), **sc.get("extra", {}))}
                         for sc, f in zip(plan, fakes)]}
    path = os.path.join(TMP, "plan.json")
    with open(path, "w") as f:
        json.dump(doc, f)
    r = subprocess.run(["cargo", "test", "--release", "--lib", "ai::scenarios::the_plan", "--", "--ignored",
                        "--nocapture"], cwd=os.path.join(ROOT, "rust/reads"), env=dict(os.environ, AI_PARITY=path),
                       capture_output=True, text=True)
    got = [json.loads(line) for line in r.stdout.splitlines() if line.startswith("{\"name\"")]
    if len(got) != len(plan):
        print(r.stdout[-3000:], r.stderr[-3000:])
        sys.exit(1)
    return got


def requests_of(f):
    return [{"path": r["path"], "body": r.get("body")} for r in f.requests]


def norm(v):
    """The same value either side gives in its own words (JSON round trips), times aside."""
    v = json.loads(json.dumps(v, sort_keys=False, ensure_ascii=False, default=str))

    def drop(x):
        if isinstance(x, dict):
            return {k: drop(y) for k, y in x.items() if k not in ("written",)}
        if isinstance(x, list):
            return [drop(y) for y in x]
        return x
    return drop(v)


def main():
    plan = scenarios()
    prepare("py")
    rs_home = prepare("rs")
    py_fakes = [FakeLLM(**sc.get("fake", {})) for sc in plan]
    py = asyncio.run(python_side(plan, py_fakes))
    rs_fakes = [FakeLLM(**sc.get("fake", {})) for sc in plan]
    rs = rust_side(plan, rs_fakes, rs_home)
    bad = 0
    for sc, a, b, fa, fb in zip(plan, py, rs, py_fakes, rs_fakes):
        ra, rb = requests_of(fa), requests_of(fb)
        # (each side has a home of its own: a path in it is the same path)
        a, b = norm(a), norm(json.loads(json.dumps(b, ensure_ascii=False).replace(rs_home, HOME)))
        same = a == b and ra == rb
        if not same:
            bad += 1
            print("DIFFERS", sc["name"])
            for key in ("result", "error", "events"):
                x, y = a.get(key), b.get(key)
                if x != y:
                    if isinstance(x, list) and isinstance(y, list) and len(x) == len(y):
                        i = next(i for i, (p, q) in enumerate(zip(x, y)) if p != q)
                        print(f"  {key}[{i}] of {len(x)}")
                        x, y = x[i], y[i]
                    print(f"  {key} python:", json.dumps(x, ensure_ascii=False)[:1600])
                    print(f"  {key} rust:  ", json.dumps(y, ensure_ascii=False)[:1600])
            if ra != rb:
                print(f"  requests: {len(ra)} vs {len(rb)}")
                for x, y in zip(ra, rb):
                    if x != y:
                        print("   python:", json.dumps(x, ensure_ascii=False)[:1600])
                        print("   rust:  ", json.dumps(y, ensure_ascii=False)[:1600])
                        break
        else:
            print("same    ", sc["name"], f"({len(ra)} requests)")
    for f in py_fakes + rs_fakes:
        f.close()
    ta, tb = tables(os.path.join(HOME, "pytts.db")), tables(os.path.join(rs_home, "pytts.db"))
    for t in sorted(set(ta) | set(tb)):
        if ta.get(t) == tb.get(t):
            print("same    ", t, f"({len(ta.get(t, ([], []))[1])} rows)")
            continue
        bad += 1
        print("DIFFERS table", t)
        ca, ra = ta.get(t, ([], []))
        cb, rb = tb.get(t, ([], []))
        print("  columns", ca == cb, "rows", len(ra), len(rb))
        for x, y in zip(ra, rb):
            if x != y:
                print("   python:", x)
                print("   rust:  ", y)
                break
    print(f"{len(plan) + len(set(ta) | set(tb)) - bad}/{len(plan) + len(set(ta) | set(tb))} the same")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
