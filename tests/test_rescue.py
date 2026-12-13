"""Files ffmpeg won't open ("Invalid data found when processing input"): what they are by their bytes (an MP4
cut off before its index was written, all zeros, an MPEG stream behind a header), read another way when there
is one (untrunc for a cut-off MP4, with a good recording from the same device), and otherwise a failure that
says what it is and what would help."""

import shutil
import struct
import subprocess
import tempfile
from pathlib import Path

import pytest

from conftest import Pytts  # noqa: F401  (sys.path)

pytestmark = pytest.mark.skipif(not shutil.which("ffmpeg"), reason="needs ffmpeg")


def _without_moov(src: Path, dst: Path) -> None:
    data, out, pos = src.read_bytes(), b"", 0
    while pos < len(data):
        size, kind = struct.unpack(">I4s", data[pos:pos + 8])
        out += b"" if kind == b"moov" else data[pos:pos + size]
        pos += size
    dst.write_bytes(out)


def _recordings(d: Path) -> None:
    """good.mp4 (bursts the fake whisper reads), cut.mp4 (the same, its index never written), zeros.mp4."""
    from media import burst_plan, write
    write(d / "src.wav", burst_plan(20, 440), 20, d.parent / "truth")
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", str(d / "src.wav"), "-c:a", "aac", str(d / "good.mp4")],
                   check=True)
    (d / "src.wav").unlink()
    _without_moov(d / "good.mp4", d / "cut.mp4")
    (d / "zeros.mp4").write_bytes(bytes(200_000))


def test_what_a_file_is(tmp_path):
    from pytts import audio as A
    d = tmp_path / "rec"
    d.mkdir()
    _recordings(d)
    ps = tmp_path / "ps.mpg"
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=3", "-c:a", "mp2",
                    "-f", "mpeg", str(ps)], check=True)
    (tmp_path / "hik.mp4").write_bytes(b"IMKH" + bytes(36) + ps.read_bytes())
    assert [A.sniff(d / n) for n in ("good.mp4", "cut.mp4", "zeros.mp4")] == ["mp4", "mp4-unfinished", "empty"]
    assert A.sniff(ps) == "ps" and A.sniff(tmp_path / "hik.mp4") == "imkh"
    assert A.mp4_boxes(d / "cut.mp4")[:1] == ["ftyp"] and "moov" not in A.mp4_boxes(d / "cut.mp4")
    with tempfile.TemporaryDirectory() as t:
        args, path, what = A.rescue(tmp_path / "hik.mp4", Path(t))
        assert args == ["-skip_initial_bytes", "40", "-f", "mpeg"] and path == tmp_path / "hik.mp4"
        args, _, what = A.rescue(d / "zeros.mp4", Path(t))
        assert args is None and "zeros" in what


def test_runs_rescue_or_say_why(pt, tmp_path):
    media = pt.work / "media"
    media.mkdir()
    _recordings(media)
    pt.run(media, "--no-translate", "-o", "txt")
    assert (media / "good.mp4.transcription.txt").is_file()
    assert "never finished" in pt.err and "untrunc" in pt.err and "all zeros" in pt.err, pt.err
    assert not (media / "cut.mp4.transcription.txt").exists()
    fake = tmp_path / "untrunc"  # rebuilds the way untrunc does: <broken>_fixed.<ext> next to the broken one
    fake.write_text("#!/bin/sh\nb=\"$2\"; cp \"$1\" \"${b%.*}_fixed.${b##*.}\"\n")
    fake.chmod(0o755)
    pt.run(media, "--no-translate", "-o", "txt", env={"PYTTS_UNTRUNC": str(fake)})
    assert (media / "cut.mp4.transcription.txt").is_file(), pt.err
    assert "rebuilt with untrunc" in pt.err
    assert (media / "cut.mp4").read_bytes()[4:8] == b"ftyp" and not (media / "cut_fixed.mp4").exists()  # original untouched
