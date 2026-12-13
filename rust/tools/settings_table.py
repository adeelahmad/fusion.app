"""Writes rust/config/table.json: every setting with what the settings page and the loaders need, taken from
pytts/settings.py itself (its defaults, types, labels, help from its comments, sections, choices, limits).

    python3.11 rust/tools/settings_table.py

The Rust settings read this table, so the two hold the same data by construction; the recording checks
the logic. Run it again whenever settings.py changes (rust-anything map marks the unit changed).
"""

import dataclasses
import json
import os
import sys
from pathlib import Path
from typing import List

REPO = Path(__file__).resolve().parents[2]
OUT = REPO / "rust" / "config" / "table.json"
os.environ.setdefault("PYTTS_HOME", "/nonexistent/pytts-home")
sys.path.insert(0, str(REPO))

from pytts import settings as S  # noqa: E402
from pytts.select import DATE_FIELDS  # noqa: E402
from pytts.watchfilter import PRESETS  # noqa: E402


def kind(name: str) -> str:
    hint = S.TYPES[name]
    return ("bool" if hint is bool else "int" if hint is int else "float" if hint is float else
            "list" if hint == List[str] else "items" if hint is list else "text")


def main() -> None:
    described = {d["key"]: d for d in S.describe()}
    fields = []
    for name in S.FIELDS:
        d = dict(described[name])
        d.pop("key")
        default = d.pop("default")
        if name == "db":  # str(HOME / "pytts.db"): HOME comes from PYTTS_HOME at run time
            assert default == str(S.HOME / "pytts.db")
            default = None
        fields.append({"name": name, "kind": kind(name), "default": default, **d})
    table = {
        "fields": fields,
        "group_order": S.GROUP_ORDER,
        "labels": S.LABELS,
        "model_aliases": S.MODEL_ALIASES,
        "existing": list(S.EXISTING),
        "same_recording": list(S.SAME_RECORDING),
        "diarize": list(S.DIARIZE),
        "devices": list(S.DEVICES),
        "denoisers": list(S.DENOISERS),
        "output_kinds": list(S.OUTPUT_KINDS),
        "secret_fields": list(S.SECRET_FIELDS),
        "whisper_built": list(S.WHISPER_BUILT),
        "watch_presets": list(PRESETS),
        "date_fields": list(DATE_FIELDS),
        "config_template": S.CONFIG_TEMPLATE,
    }
    OUT.write_text(json.dumps(table, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    print(f"{len(fields)} settings -> {OUT.relative_to(REPO)}")


if __name__ == "__main__":
    main()
