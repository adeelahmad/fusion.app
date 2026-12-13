"""The bugs reported with the first build: a PDF line's time and name left at the foot of a page with its words on
the next, `pytts config --init` failing on the template's own braces, and the template kept the same in the Rust
build."""

import re
import shutil
import subprocess
from pathlib import Path

import pytest
import yaml

from pytts import commands
from pytts import export as E
from pytts import settings as S

ROOT = Path(__file__).resolve().parent.parent
TIME_AND_NAME_ONLY = re.compile(r"^\s*\d+:\d\d(?::\d\d)?\s+\S+\s*$")


def _record(lines: int) -> dict:
    words = ("we went to the market and then to see Nani because the shop by the station was closed again "
             "and nobody knew when it would open")
    segs = [{"t0": 30.0 * i, "who": "Hina" if i % 2 else "Omar", "text": f"{i}: " + words * (1 + i % 3),
             "translation": ""} for i in range(lines)]
    return {"media": {"name": "A long call", "dated": None, "duration": 30.0 * lines, "language": "en"},
            "speakers": [{"name": "Hina"}, {"name": "Omar"}], "segments": segs, "notes": []}


@pytest.mark.skipif(not shutil.which("pdftotext"), reason="needs pdftotext (poppler)")
def test_pdf_keeps_a_lines_time_name_and_words_together(tmp_path):
    pdf = tmp_path / "call.pdf"
    pdf.write_bytes(E.render_pdf(_record(160)))
    text = subprocess.run(["pdftotext", "-layout", str(pdf), "-"], capture_output=True, text=True,
                          check=True).stdout
    pages = [p for p in text.split("\f") if p.strip()]
    assert len(pages) > 5
    for n, page in enumerate(pages, 1):
        rows = [r for r in page.splitlines() if r.strip()]
        # (it made pages holding only a line's time, then only its name, then its words)
        assert len(rows) > 3, f"page {n} holds only {rows!r}"
        for r in rows:
            assert not re.match(r"^\s*(\d+:\d\d(?::\d\d)?|Hina|Omar)\s*$", r), f"page {n}: {r!r} alone"
        assert not TIME_AND_NAME_ONLY.match(rows[-1]), f"page {n} ends with a time and name alone: {rows[-1]!r}"
        # every line starts on a page with its time and name beside its first words
        for r in rows:
            m = re.match(r"^\s*(\d+:\d\d(?::\d\d)?)\s+(Hina|Omar)\s+(\S.*)$", r)
            if m:
                assert re.match(r"\d+: ", m.group(3)), f"page {n}: {r!r}"


def test_config_init_writes_the_template(tmp_path, monkeypatch, capsys):
    target = tmp_path / "conf" / "config.yml"
    monkeypatch.setattr(S, "CONFIG_FILE", target)
    assert commands.config(["--init"]) == 0
    text = target.read_text()
    assert f"wrote {target}" in capsys.readouterr().out
    assert str(target) in text and str(S.ROOT) in text and str(S.DEFAULT_DB) in text
    assert not re.search(r"\{(path|root|db)\}", text)
    # the examples keep their own braces
    assert "{" in S.CONFIG_TEMPLATE and text.count("{") == S.CONFIG_TEMPLATE.count("{") - sum(
        S.CONFIG_TEMPLATE.count("{" + k + "}") for k in ("path", "root", "db"))
    loaded = yaml.safe_load(text)
    assert loaded is None or isinstance(loaded, dict)
    # a second time: left as it is
    assert commands.config(["--init"]) == 0
    assert "exists" in capsys.readouterr().out and target.read_text() == text


def test_rust_build_writes_the_same_template():
    rust = ROOT / "rust" / "cli" / "src" / "config_template.txt"
    if not rust.is_file():
        pytest.skip("no Rust sources here")
    assert rust.read_text() == S.CONFIG_TEMPLATE
