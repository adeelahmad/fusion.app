"""Builds rust/demo/pack.tar.gz: the demo Fusion loads from its first-run screen (`fusion demo load`).

    python3 -I rust/tools/make_demo.py

It is rust/fixture (invented meetings: transcripts, speakers, the knowledge graph) told in the demo's own words
(`WORDS`: people called John, Foo and Bar; the fixture itself stays as the original app recorded it), with the
recordings made small (mono 16 kHz MP3, 32 kbit/s) and their place in the catalogue written as @DEMO_MEDIA@, which
the loader replaces with where it unpacks them. No token, no node key, no logs: the demo home makes its own.
Needs ffmpeg. The pack is committed; the binary embeds it (rust/app/src/demo.rs).
"""

import io
import json
import re
import shutil
import sqlite3
import subprocess
import tarfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
FIX = REPO / "rust/fixture"
OUT = REPO / "rust/demo/pack.tar.gz"
WORK = Path.home() / "scratch/make-demo"
OLD = "/tmp/pytts-rust-fixture/media"
MARK = "@DEMO_MEDIA@"

CONFIG = """\
# The demo (rust/tools/make_demo.py): invented meetings, nothing of yours. Delete the Demo namespace to remove it.
graph_auto: false
graph_dbpedia: "off"
watch_on_start: false
"""


# What each line of the fixture says in the demo. Names and dates the graph knows keep their order in a line.
WORDS = {
    "Tariq sahab aaj shaam ko khana jaldi khayenge, Rashid sahab aa rahe hain":
        "Smith wants dinner early today, Jones is coming over",
    "theek hai hina, main dukaan se doodh aur anday le aaunga": "all right Foo, I will bring milk and eggs from the shop",
    "aur Sara ko bhi bata dena ke launch party ka card aa gaya hai":
        "and let Bar know that the launch party card has arrived",
    "mujhe pata hai, card bohat khoobsurat hai, Lahore wale ghar ka pata likha hai":
        "I know, the card is beautiful, and the address of the London house is on it",
    "party agle mahine pandrah tareekh ko hai na": "the party is next month on the fifteenth, isn't it",
    "haan, aur humein tickets bhi book karni hain Lahore ke liye": "yes, and we still have to book tickets to London",
    "the contractor quoted twelve lakh for the kitchen and bathroom":
        "the contractor quoted twelve thousand for the kitchen and bathroom",
    "yes, I will call Khan sahab tomorrow and send you the numbers": "yes, I will call Baker tomorrow and send you the numbers",
    "hello Ali, Lahore pohanch gayi hoon, flight theek thi": "hello John, I have arrived in London, the flight was fine",
    "shukar hai, ghar ka kya haal hai, renovation shuru hui": "good to hear, how is the house, has the renovation started",
    "haan kitchen ka kaam chal raha hai, Khan sahab ne kaha do hafte lagenge":
        "yes, work on the kitchen is under way, Baker says two weeks",
    "acha, budget ka khayal rakhna, twelve lakh se zyada nahi":
        "all right, keep an eye on the budget, no more than twelve thousand",
    "bilkul, aur party ki tayyari bhi ho rahi hai": "of course, and we are getting ready for the party too",
}
NAMES = {"Hina": "Foo", "Ali": "John", "Sara": "Bar", "Tariq": "Smith", "Rashid": "Jones", "Khan": "Baker",
         "Lahore": "London", "roman-urdu": "english", "aaj": "today", "agle mahine": "next month",
         "pandrah tareekh": "the fifteenth"}
NAME = re.compile(r"\b(" + "|".join(NAMES) + r")\b", re.I)


def told(text):
    """A text of the fixture in the demo's words."""
    for old, new in WORDS.items():
        text = text.replace(old, new)

    def name(m):
        new = next(v for k, v in NAMES.items() if k.lower() == m[0].lower())
        return new.lower() if m[0].islower() else new
    return NAME.sub(name, text)


def retell(con):
    """The demo's words in every text of the catalogue, and the graph's quotes where they are in the new lines."""
    before = dict(((m, i), t) for m, i, t in con.execute("SELECT media_id, idx, text FROM segments"))
    quotes = con.execute("SELECT id, media_id, idx, a, b, quote FROM kg_evidence WHERE a IS NOT NULL").fetchall()
    tables = [t for (t,) in con.execute("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '%_fts%' "
                                        "AND name NOT LIKE 'sqlite_%'")]
    for t in tables:
        for col in [c[1] for c in con.execute(f'PRAGMA table_info("{t}")')]:
            rows = con.execute(f'SELECT DISTINCT "{col}" FROM "{t}" WHERE typeof("{col}") = \'text\'').fetchall()
            for (old,) in rows:
                if (new := told(old)) != old:
                    con.execute(f'UPDATE "{t}" SET "{col}" = ? WHERE "{col}" = ?', (new, old))
    after = dict(((m, i), t) for m, i, t in con.execute("SELECT media_id, idx, text FROM segments"))
    for eid, mid, idx, a, b, quote in quotes:
        said, new = before.get((mid, idx)), after.get((mid, idx))
        if said is None or said == new:
            continue
        nth = len(re.findall(re.escape(quote), said[:a], re.I))
        found = [m.span() for m in re.finditer(r"\b" + re.escape(told(quote)) + r"\b", new, re.I)]
        assert len(found) > nth, (quote, new)
        con.execute("UPDATE kg_evidence SET a = ?, b = ? WHERE id = ?", (*found[nth], eid))
    con.execute("INSERT INTO segments_fts(segments_fts) VALUES ('rebuild')")
    for rowid, text, label in con.execute("SELECT rowid, text, label FROM extra_fts").fetchall():
        con.execute("UPDATE extra_fts SET text = ?, label = ? WHERE rowid = ?",
                    (told(text or ""), told(label) if label else label, rowid))


def probe(p):
    out = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration,bit_rate,format_name:stream=codec_name",
                          "-of", "json", str(p)], check=True, capture_output=True, text=True).stdout
    j = json.loads(out)
    return j["format"], j["streams"][0]


def main():
    shutil.rmtree(WORK, ignore_errors=True)
    (WORK / "home").mkdir(parents=True)
    (WORK / "media").mkdir()
    src = sqlite3.connect(FIX / "home/pytts.db")
    db = WORK / "home/pytts.db"
    with sqlite3.connect(db) as dst:
        src.backup(dst)
    src.close()
    shutil.copy(FIX / "home/pytts.dbpedia.db", WORK / "home/pytts.dbpedia.db")
    (WORK / "home/config.yml").write_text(CONFIG)
    con = sqlite3.connect(db)
    for mid, path in con.execute("SELECT id, path FROM media").fetchall():
        name = Path(path).name
        f = FIX / "media" / name
        if f.suffix == ".wav":
            new = told(f.with_suffix(".mp3").name)
            subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", str(f), "-ac", "1", "-ar", "16000", "-b:a", "32k",
                            str(WORK / "media" / new)], check=True)
        else:
            new = name
            shutil.copy(f, WORK / "media" / new)
        for side in FIX.joinpath("media").glob(name + ".transcription.*"):
            (WORK / "media" / (new + side.name[len(name):])).write_text(told(side.read_text()))
        fmt, st = probe(WORK / "media" / new)
        con.execute("UPDATE media SET path = ?, dir = ?, name = ?, ext = ?, size = ?, format_name = ?, codec = ?, "
                    "bit_rate = ? WHERE id = ?",
                    (f"{MARK}/{new}", MARK, new, Path(new).suffix, (WORK / "media" / new).stat().st_size,
                     fmt["format_name"], st["codec_name"], int(fmt.get("bit_rate") or 0), mid))
    retell(con)
    con.commit()
    con.execute("VACUUM")
    con.execute("PRAGMA journal_mode=DELETE")
    con.close()
    left = sqlite3.connect(db).execute("SELECT COUNT(*) FROM media WHERE path LIKE ?", (f"%{OLD}%",)).fetchone()[0]
    assert left == 0, left
    OUT.parent.mkdir(parents=True, exist_ok=True)
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz", compresslevel=9) as tar:
        for p in sorted(WORK.rglob("*")):
            if p.is_file():
                info = tar.gettarinfo(str(p), arcname=str(p.relative_to(WORK)))
                info.mtime, info.uid, info.gid, info.uname, info.gname = 1700000000, 0, 0, "", ""
                with open(p, "rb") as fh:
                    tar.addfile(info, fh)
    OUT.write_bytes(buf.getvalue())
    print(f"{OUT}: {OUT.stat().st_size // 1024} KB")


if __name__ == "__main__":
    main()
