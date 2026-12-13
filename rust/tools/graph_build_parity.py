"""The graph's build, the Python's and the Rust's, on the same catalogue: the fixture's recordings with a few
hundred made-up lines more (names, dates said every way, places, titles, numbers, possessives, accents) and
metadata (a description's people and subjects, person / date / tags / place fields). Both build from nothing;
the tables are compared row for row (times aside).

    python3.11 -I rust/tools/graph_build_parity.py
"""
import json
import os
import random
import shutil
import sqlite3
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)

NAMES = ["Sara", "Ali", "Hina", "Khan", "Bilal", "Zoë Mirza", "José Álvarez", "Ümit", "Dr. Ahmed", "Mr Khan",
         "Khan bin Qasim", "Bank of America", "New York", "Lahore", "Karachi", "Party", "Rashid", "tariq",
         "Nadia's", "Imran Khan sahab", "the Prime Minister", "UNICEF", "Microsoft Teams", "St. John"]
DATES = ["15th of June 2024", "12/04/24", "agle mahine", "pandrah tareekh", "Friday", "July 2024", "June 15",
         "tomorrow", "aaj", "2024-02-30", "2024-03-03", "next month", "pichle saal", "das tareekh", "may", "March"]
WORDS = ["aur", "phir", "kal", "hum", "gaye", "the", "and", "then", "we", "met", "in", "at", "for", "with",
         "ko", "se", "ne", "bohat", "acha", "laga", "meeting", "budget", "Rs 5000", "03001234567", "a@b.com",
         "5 baje", "10:30", "https://x.y", "!", "?", ".", ",", "-", "'s"]


def lines(rng, n):
    out = []
    for _ in range(n):
        bits = []
        for _ in range(rng.randint(3, 14)):
            r = rng.random()
            bits.append(rng.choice(NAMES) if r < 0.25 else rng.choice(DATES) if r < 0.4 else rng.choice(WORDS))
        text = " ".join(bits)
        if rng.random() < 0.3:
            text = text[0].upper() + text[1:]
        out.append(text)
    return out


def main():
    tmp = tempfile.mkdtemp(prefix="graph-parity-")
    src = os.path.join(tmp, "src.db")
    shutil.copy(os.path.join(ROOT, "rust/fixture/home/pytts.db"), src)
    c = sqlite3.connect(src)
    rng = random.Random(int(os.environ.get("GRAPH_SEED", "11")))
    for mid in range(1, 6):
        top = c.execute("SELECT COALESCE(MAX(idx), -1) FROM segments WHERE media_id = ?", (mid,)).fetchone()[0]
        for k, text in enumerate(lines(rng, 80)):
            t0 = 100.0 + k * 3.5
            c.execute("INSERT INTO segments(media_id, idx, t0, t1, speaker, text) VALUES (?, ?, ?, ?, ?, ?)",
                      (mid, top + 1 + k, t0, t0 + 3.0, rng.choice(["S1", "S2", "S3", None]), text))
    c.execute("UPDATE media SET descriptive = ? WHERE id = 2", (json.dumps(
        {"people": [{"name": "Farah Naz", "role": "creator"}, {"name": "Bilal"}, "x"],
         "subjects": ["Team budget", " ", 5],
         "dcterms": [{"term": "spatial", "value": "Islamabad"}, {"term": "created", "value": "2024-04-16"},
                     {"term": "subject", "value": "Savings"}, {"term": "date", "value": "nonsense"}]}),))
    c.execute("INSERT INTO fields(id, name, label, type) VALUES (901, 'guest', 'Guest', 'person'), "
              "(902, 'when', 'When', 'date'), (903, 'topics', 'Topics', 'tags'), (904, 'venue', 'Venue', 'text'), "
              "(905, 'note', 'Note', 'text')")
    for mid, fid, v in [(1, 901, json.dumps(["Uncle Javed", "Sara"])), (1, 902, "2024-03-02T19:00"), (1, 903,
                        json.dumps(["food", "clients", 1, True, ""])), (3, 904, "Mall Road"), (3, 905, "not a place"),
                        (4, 903, "plain tag")]:
        c.execute("INSERT INTO field_values(media_id, field_id, value) VALUES (?, ?, ?)", (mid, fid, v))
    for t in ("kg_evidence", "kg_relations", "kg_aliases", "kg_entities", "kg_files", "kg_meta", "kg_pairs",
              "kg_group_members", "kg_groups", "kg_merges", "kg_bans", "kg_claims"):
        c.execute(f"DELETE FROM {t}")
    c.commit()
    c.close()
    a, b = os.path.join(tmp, "a.db"), os.path.join(tmp, "b.db")
    shutil.copy(src, a)
    shutil.copy(src, b)
    import asyncio
    from pytts.store import Store
    from pytts import graph as G

    async def py_build():
        st = Store(a)
        await st.open()
        try:
            return await G.catch_up(st, None, None, ids=[1, 2, 3, 4, 5], force=True)
        finally:
            await st.close()
    print("python:", asyncio.run(py_build()))
    env = dict(os.environ, GRAPH_DB=b)
    p = subprocess.run(["cargo", "test", "--release", "--lib", "build_a_catalogue", "--", "--ignored", "--nocapture"],
                       cwd=os.path.join(ROOT, "rust/reads"), env=env, capture_output=True, text=True)
    print("rust:", [l for l in p.stdout.splitlines() if l.startswith("{")] or p.stdout[-2000:] + p.stderr[-2000:])
    cols = {"kg_entities": "id, name, type, key, value, uri, voice_id, origin, hidden, kept",
            "kg_aliases": "entity_id, alias, key, origin",
            "kg_relations": "id, src, dst, type, description, origin, hidden",
            "kg_evidence": "id, media_id, entity_id, relation_id, idx, a, b, t, quote, speaker, origin, how",
            "kg_files": "media_id, digest, entities, relations, linked, error, dirty"}
    bad = 0
    for t, cs in cols.items():
        ra = sqlite3.connect(a).execute(f"SELECT {cs} FROM {t} ORDER BY 1, 2").fetchall()
        rb = sqlite3.connect(b).execute(f"SELECT {cs} FROM {t} ORDER BY 1, 2").fetchall()
        same = ra == rb
        print(f"{t}: {len(ra)} rows python, {len(rb)} rust, {'same' if same else 'DIFFERENT'}")
        if not same:
            bad += 1
            sa, sb = set(ra), set(rb)
            for r in sorted(sa - sb, key=str)[:8]:
                print("  only python:", r)
            for r in sorted(sb - sa, key=str)[:8]:
                print("  only rust:  ", r)
    shutil.rmtree(tmp)
    sys.exit(1 if bad else 0)


main()
