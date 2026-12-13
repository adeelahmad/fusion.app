"""What a recording is (conversation, mixed, music: music kept out of everything but its own page), its cover
(uploaded, in the file, beside it) and tag changes kept in the catalogue (the file never written): through the
web API on the demo catalogue."""

import base64
import json
import shutil
import subprocess
import time
from pathlib import Path

import pytest

from test_web import demo, run_web, settings, with_store  # noqa: F401  (fixtures)

# a 1x1 PNG and a tiny JPEG (SOI ... EOI)
PNG = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==")
JPEG = bytes.fromhex("ffd8ffe000104a46494600010100000100010000ffd9")


def _skipped_as_music(path: Path) -> int:
    """A recording the speech check skipped as music, catalogued as a run leaves it."""
    import asyncio

    async def go(store):
        st = path.stat()
        mid = await store.upsert_media(path, {"size": st.st_size, "mtime_ns": st.st_mtime_ns, "birthtime": None},
                                       {"duration": 3.0, "codec": "mp3", "format_name": "mp3",
                                        "tags": {"title": "Song", "artist": "Band", "audio0.encoder": "x"}},
                                       "key-song")
        await store.save_result(mid, None, kind="no speech", status="no speech: music only (inaVAMOS)",
                                speech={"category": "music_likely", "inavamos_speech_s": 0.0})
        return mid
    return asyncio.run(with_store(go))


def test_music_is_kept_apart(demo, monkeypatch):
    song = demo / "media" / "song.mp3"
    song.write_bytes(b"ID3" + b"\0" * 64)
    sid = _skipped_as_music(song)
    from pytts.web import library_api
    started = []
    monkeypatch.setattr(library_api.LibraryAPI, "_transcribe", lambda self, mid: started.append(mid) or "job-1")

    async def go(c, H):
        async def total(qs=""):
            return (await (await c.get(f"/api/search{qs}", headers=H)).json())["total"]
        assert await total() == 5  # the song isn't in the library
        assert await total("?f.class=music") == 1
        m = await (await c.get("/api/music", headers=H)).json()
        assert m["total"] == 1 and m["results"][0]["id"] == sid and m["results"][0]["tags"] == {"title": "Song", "artist": "Band"}
        k = await (await c.get(f"/api/files/{sid}/class", headers=H)).json()
        assert k["class"] == "music" and k["auto"] == "music" and k["chosen"] is None and k["skipped_as_music"]
        assert (await (await c.get("/api/classes", headers=H)).json()) == {"conversation": 5, "mixed": 0, "music": 1}
        d = await (await c.get("/api/dashboard", headers=H)).json()
        assert d["totals"]["files"] == 5 and d["totals"]["music"] == 1
        f = await (await c.get("/api/find?q=song", headers=H)).json()
        assert not f["recordings"]
        # a conversation marked music: out of the library, people and the dashboard; then back
        r = await (await c.put("/api/files/2/class", headers=H, json={"class": "music"})).json()
        assert r["class"] == "music" and r["chosen"] == "music" and not r["transcribe"] and "job" not in r
        assert await total() == 4
        assert (await (await c.get("/api/music", headers=H)).json())["total"] == 2
        hits = (await (await c.get("/api/search?per=50", headers=H)).json())["results"]
        assert 2 not in [h["id"] for h in hits] and all(h["class"] in (None, "conversation", "mixed") for h in hits)
        sp = await (await c.get("/api/speakers", headers=H)).json()
        assert 2 not in {s["media_id"] for s in sp}
        r = await (await c.put("/api/files/2/class", headers=H, json={"class": "mixed"})).json()
        assert r["class"] == "mixed" and await total() == 5
        facet = (await (await c.get("/api/search", headers=H)).json())["facets"]["class"]["values"]
        assert {v["value"]: v["count"] for v in facet} == {"conversation": 4, "mixed": 1}
        assert (await (await c.get("/api/search?f.class=mixed", headers=H)).json())["results"][0]["class"] == "mixed"
        r = await (await c.put("/api/files/2/class", headers=H, json={"class": "auto"})).json()
        assert r["class"] == "conversation" and r["chosen"] is None
        # the song back to the conversations: transcribed (without the music check)
        r = await (await c.put(f"/api/files/{sid}/class", headers=H, json={"class": "conversation"})).json()
        assert r["class"] == "conversation" and r["transcribe"] and r["job"] == "job-1" and started == [sid]
        assert await total() == 6 and (await (await c.get("/api/music", headers=H)).json())["total"] == 0
        assert (await c.put("/api/files/2/class", headers=H, json={"class": "jazz"})).status == 400
        assert (await c.get("/api/files/999/class", headers=H)).status == 404
    run_web(settings(), go)


def test_tag_changes_stay_in_the_catalogue(demo):
    song = demo / "media" / "song.mp3"
    song.write_bytes(b"ID3" + b"\0" * 64)
    before = song.read_bytes()
    sid = _skipped_as_music(song)

    async def go(c, H):
        t = await (await c.get(f"/api/files/{sid}/tags", headers=H)).json()
        assert t["original"] == {"title": "Song", "artist": "Band"} and t["edited"] == {} and t["tags"] == t["original"]
        t = await (await c.patch(f"/api/files/{sid}/tags", headers=H,
                                 json={"set": {"title": "The Song", "album": "Live"}, "remove": ["artist"]})).json()
        assert t["tags"] == {"title": "The Song", "album": "Live"} and t["original"]["artist"] == "Band"
        assert t["edited"] == {"album": "Live", "artist": None, "title": "The Song"} and t["changed_at"]
        m = await (await c.get("/api/music", headers=H)).json()
        assert m["results"][0]["tags"] == {"title": "The Song", "album": "Live"}
        assert (await (await c.get("/api/music?q=Live", headers=H)).json())["total"] == 1
        t = await (await c.patch(f"/api/files/{sid}/tags", headers=H, json={"reset": ["artist"]})).json()
        assert t["tags"] == {"title": "The Song", "artist": "Band", "album": "Live"}
        t = await (await c.patch(f"/api/files/{sid}/tags", headers=H, json={"reset": True})).json()
        assert t["edited"] == {} and t["tags"] == {"title": "Song", "artist": "Band"}
        assert (await c.patch(f"/api/files/{sid}/tags", headers=H, json={"set": {"a.b": "x"}})).status == 400
        assert (await c.patch(f"/api/files/{sid}/tags", headers=H, json={"set": ["x"]})).status == 400
    run_web(settings(), go)
    assert song.read_bytes() == before  # the file itself is never written


def test_covers(demo):
    async def go(c, H):
        r = await c.get("/api/files/1/cover", headers=H)
        assert r.status == 404
        i = await (await c.get("/api/files/1/cover/info", headers=H)).json()
        assert i["source"] is None and i["sources"] == []
        # beside it in its folder
        (demo / "media" / "Folder.JPG").write_bytes(JPEG)
        r = await c.get("/api/files/1/cover", headers=H)
        assert r.status == 200 and r.headers["X-Cover-Source"] == "folder" and r.content_type == "image/jpeg"
        assert await r.read() == JPEG
        # uploaded: wins
        url = "data:image/png;base64," + base64.b64encode(PNG).decode()
        i = await (await c.put("/api/files/1/cover", headers=H, json={"data": url})).json()
        assert i["source"] == "uploaded" and i["sources"] == ["uploaded", "folder"] and i["uploaded"]["type"] == "image/png"
        r = await c.get("/api/files/1/cover", headers=H)
        assert r.headers["X-Cover-Source"] == "uploaded" and await r.read() == PNG
        # the picture itself as the body
        i = await (await c.put("/api/files/1/cover", headers={**H, "Content-Type": "image/jpeg"}, data=JPEG)).json()
        assert i["uploaded"]["type"] == "image/jpeg" and i["uploaded"]["size"] == len(JPEG)
        assert (await c.put("/api/files/1/cover", headers=H, json={"data": base64.b64encode(b"not a picture").decode()})).status == 400
        assert (await c.put("/api/files/1/cover", headers=H, json={"data": "%%%"})).status == 400
        big = "data:image/png;base64," + base64.b64encode(PNG + b"\0" * (10 * 1024 * 1024)).decode()
        assert (await c.put("/api/files/1/cover", headers=H, json={"data": big})).status == 400
        i = await (await c.delete("/api/files/1/cover", headers=H)).json()
        assert i["source"] == "folder" and i["folder_file"] == "Folder.JPG"
        assert (await c.get("/api/files/99/cover", headers=H)).status == 404
    run_web(settings(), go)


@pytest.mark.skipif(not shutil.which("ffmpeg") or not shutil.which("ffprobe"), reason="needs ffmpeg and ffprobe")
def test_embedded_cover(demo, tmp_path):
    jpg = tmp_path / "art.jpg"
    subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "color=c=red:s=16x16", "-frames:v", "1", str(jpg)],
                   check=True)
    song = demo / "media" / "tagged.mp3"
    subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=1", "-i", str(jpg),
                    "-map", "0:a", "-map", "1:v", "-c:a", "libmp3lame", "-c:v", "copy", "-id3v2_version", "3",
                    "-disposition:v", "attached_pic", "-metadata", "title=Tagged", str(song)], check=True)
    probe = json.loads(subprocess.run(["ffprobe", "-v", "error", "-print_format", "json", "-show_format", "-show_streams",
                                       str(song)], capture_output=True, check=True).stdout)

    async def add(store):
        st = song.stat()
        return await store.upsert_media(song, {"size": st.st_size, "mtime_ns": st.st_mtime_ns, "birthtime": None},
                                        {"duration": 1.0, "codec": "mp3", "format_name": "mp3", "tags": {"title": "Tagged"}},
                                        "key-tagged", probe=probe)
    import asyncio
    mid = asyncio.run(with_store(add))

    async def go(c, H):
        i = await (await c.get(f"/api/files/{mid}/cover/info", headers=H)).json()
        assert i["source"] == "embedded" and i["embedded_stream"] == 1
        r = await c.get(f"/api/files/{mid}/cover", headers=H)
        assert r.status == 200 and r.headers["X-Cover-Source"] == "embedded" and await r.read() == jpg.read_bytes()
    run_web(settings(), go)
