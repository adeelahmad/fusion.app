"""Builds rust/fixture: the catalogue the HTTP recording runs against.

    python3.11 rust/tools/make_fixture.py

It is the tests' demo catalogue (tests/demo_catalog.py) plus what makes every start of the API the same:
a fixed token ("tok"), a node key made once, the knowledge graph built offline, and settings that keep the
background quiet (no graph keeper, no DBpedia, no watching on start, the SQLite search engine, no automatic
retries) and turn the read-only SQL console on.
`rust-anything app record --fresh rust/fixture/home` snapshots the catalogue; every start runs on a fresh
copy of it. The recordings live at MEDIA (the catalogue says so): rust/tools/original.sh copies them there
from rust/fixture/media before every start, so what one run writes beside them never reaches the next.
"""

import asyncio
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
DEST = REPO / "rust" / "fixture"
MEDIA = "/tmp/pytts-rust-fixture/media"

CONFIG = """\
# The settings of the recording's API (rust/tools/make_fixture.py).
graph_auto: false
graph_dbpedia: "off"
watch_on_start: false
search_engine: sqlite
retry_failed: false
sql_console: true
"""


def main() -> None:
    home = DEST / "home"
    key = (home / "node.key").read_bytes() if (home / "node.key").is_file() else None
    if DEST.exists():
        shutil.rmtree(DEST)
    os.environ["PYTTS_HOME"] = str(home)
    for var in ("PYTTS_AI_API_KEY", "OPENAI_API_KEY", "PYTTS_CONFIG", "WFT_CONFIG"):
        os.environ.pop(var, None)
    sys.path.insert(0, str(REPO / "tests"))
    sys.path.insert(0, str(REPO))
    import demo_catalog
    asyncio.run(demo_catalog.build(DEST))
    (home / "web.token").write_text("tok\n")
    (home / "config.yml").write_text(CONFIG)
    # notifications: no "space is low" from the machine the cases run on (its free space differs run to run)
    (home / "notify.json").write_text('{\n  "low_disk_gb": 0\n}')
    from pytts.peer import Identity
    if key is not None:  # the node keeps its id when the fixture is made again
        (home / "node.key").write_bytes(key)
    Identity.load(home)  # made once, so the node's id is the same in every run
    asyncio.run(add_music(home, DEST / "media", DEST / "media"))
    db = sqlite3.connect(home / "pytts.db")
    with db:
        media = str(DEST / "media")
        db.execute("UPDATE media SET path = ? || substr(path, ?), dir = ? WHERE dir = ?",
                   (MEDIA, len(media) + 1, MEDIA, media))
    db.close()
    # The knowledge graph, built offline (DBpedia is off): who talks with whom, what they mention, groups.
    env = {**os.environ, "PYTTS_HOME": str(home), "PYTHONPATH": str(REPO)}
    for action in (["build", "--all"], ["groups"]):
        subprocess.run([sys.executable, "-P", "-m", "pytts", "graph", *action], env=env, check=True,
                       stdout=subprocess.DEVNULL)
    print(f"fixture: {DEST} (recordings at {MEDIA})")


SONG = "2024-07-01 Launch jingle.mp3"


async def add_music(home: Path, media_dir: Path, catalogued_dir: Path) -> None:
    """A song the speech check skipped as music (an MP3 with its cover in it and ID3 tags), and the call from
    Lahore found to be speech and music mixed: the classes, the music page and the covers have something to
    show. `--music` adds them to the fixture there is (nothing else in it changes)."""
    os.environ["PYTTS_HOME"] = str(home)
    from pytts import audio as A
    from pytts.store import Store
    song = media_dir / SONG
    if not song.exists():
        art = media_dir / "art.tmp.jpg"
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "color=c=0x6a3d9a:s=32x32", "-frames:v", "1",
                        str(art)], check=True)
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=3",
                        "-i", str(art), "-map", "0:a", "-map", "1:v", "-c:a", "libmp3lame", "-b:a", "64k", "-c:v",
                        "copy", "-id3v2_version", "3", "-disposition:v", "attached_pic", "-metadata",
                        "title=Opening Night", "-metadata", "artist=The Studio Band", "-metadata", "album=Launch 2024",
                        "-metadata", "genre=Folk", "-bitexact", str(song)], check=True)
        art.unlink()
        ts = time.mktime(time.strptime("2024-07-01T21:15:00", "%Y-%m-%dT%H:%M:%S"))
        os.utime(song, (ts, ts))
    probe = json.loads(subprocess.run(["ffprobe", "-v", "error", "-print_format", "json", "-show_format",
                                       "-show_streams", str(song)], capture_output=True, check=True).stdout)
    info = A.media_info(probe)
    store = await Store(str(home / "pytts.db")).open()
    try:
        st = song.stat()
        if not await store._one("SELECT 1 FROM media WHERE name = ?", (SONG,)):
            mid = await store.upsert_media(catalogued_dir / SONG, {"size": st.st_size, "mtime_ns": st.st_mtime_ns,
                                                                    "birthtime": None}, info, "key-song", probe=probe)
            await store.save_result(mid, None, kind="no speech", status="no speech: music only (inaVAMOS)",
                                    speech={"category": "music_likely", "inavamos_speech_s": 0.0, "use_vad": True})
        # the song came in with the rest (the fixture is built at once: shift_fixture_dates.py moves every time by
        # how long ago its newest was, so one added later would move the others across midnight)
        song_id = (await store._one("SELECT id FROM media WHERE name = ?", (SONG,)))["id"]
        built = (await store._one("SELECT MAX(first_seen) AS t FROM media WHERE id != ?", (song_id,)))["t"]
        await store.db.execute("UPDATE media SET first_seen = ?, updated = ? WHERE id = ?", (built, built, song_id))
        await store.db.execute("UPDATE results SET updated = ? WHERE media_id = ?", (built, song_id))
        lahore = await store._one("SELECT id FROM media WHERE name = ?", ("2024-05-20 Call from Lahore.wav",))
        await store.db.execute("UPDATE results SET speech = ? WHERE media_id = ?",
                               (json.dumps({"category": "mixed", "inavamos_speech_s": 61.5, "use_vad": True}),
                                lahore["id"]))
        await store.db.commit()
    finally:
        await store.close()


if __name__ == "__main__":
    if sys.argv[1:] == ["--music"]:
        asyncio.run(add_music(DEST / "home", DEST / "media", Path(MEDIA)))
    else:
        main()
