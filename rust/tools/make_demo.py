"""Builds rust/demo/pack.tar.gz: the demo Fusion loads from its first-run screen (`fusion demo load`).

    python3 -I rust/tools/make_demo.py

It is rust/fixture (invented meetings with neutral names: transcripts, speakers, the knowledge graph), with the
recordings made small (mono 16 kHz MP3, 32 kbit/s) and their place in the catalogue written as @DEMO_MEDIA@, which
the loader replaces with where it unpacks them. No token, no node key, no logs: the demo home makes its own.
Needs ffmpeg. The pack is committed; the binary embeds it (rust/app/src/demo.rs).
"""

import io
import json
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
            new = f.with_suffix(".mp3").name
            subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", str(f), "-ac", "1", "-ar", "16000", "-b:a", "32k",
                            str(WORK / "media" / new)], check=True)
        else:
            new = name
            shutil.copy(f, WORK / "media" / new)
        for side in FIX.joinpath("media").glob(name + ".transcription.*"):
            shutil.copy(side, WORK / "media" / (new + side.name[len(name):]))
        fmt, st = probe(WORK / "media" / new)
        con.execute("UPDATE media SET path = ?, dir = ?, name = ?, ext = ?, size = ?, format_name = ?, codec = ?, "
                    "bit_rate = ? WHERE id = ?",
                    (f"{MARK}/{new}", MARK, new, Path(new).suffix, (WORK / "media" / new).stat().st_size,
                     fmt["format_name"], st["codec_name"], int(fmt.get("bit_rate") or 0), mid))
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
